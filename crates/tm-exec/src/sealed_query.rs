//! Constant equality on sealed values (OpenSpec change `add-crypto-shredding`,
//! task 4.1, option 2).
//!
//! A sealed object is ciphertext in the `term` table, so SQL cannot compare it
//! with a constant. Before planning, a triple pattern whose predicate is
//! `sys:sensitive` and whose object is a constant is rewritten into the same
//! pattern with a fresh object variable, joined with a `Values` list of the
//! sealed ids whose plaintext equals the constant. The ids are found by decrypting
//! the sealed objects of that predicate in Rust (restricted to the subject when it
//! is constant). Anything else that would compare or compute on a sealed value is
//! refused, so a query never silently matches nothing.

use std::collections::HashSet;

use tm_core::seal::SealKeys;
use tm_core::term::TermReader;
use tm_core::{vocab, Error, Executor, ObjectId, Result, SqlValue, Tag, Value};
use tm_ir::expr::Expr;
use tm_ir::op::{Join, Op, TriplePattern, Values};
use tm_ir::{TermOrVar, Var};

/// What the rewrite reads from a database: the SQL connection of the SQL engine or a
/// storage-trait snapshot (the native runner over redb).
pub(crate) trait SealedData {
    /// The id of a value, `None` when the database has no such term.
    fn encode(&mut self, v: &Value) -> Result<Option<ObjectId>>;
    /// The sensitive predicates, as raw ObjectIds. Empty when none was ever flagged
    /// or no key was ever made.
    fn sensitive(&mut self) -> Result<HashSet<i64>>;
    /// The sealed ids (ever stored) of predicate `p`, restricted to subject `s`.
    fn sealed_objects(&mut self, p: i64, s: Option<i64>) -> Result<Vec<i64>>;
    /// The plaintext of the sealed term with id `id` (`Erased` once its key is gone).
    fn unseal(&mut self, keys: &SealKeys, id: i64) -> Result<Option<Value>>;
}

/// [`SealedData`] on a SQL connection.
struct SqlData<'a>(&'a mut dyn Executor);

impl SealedData for SqlData<'_> {
    fn encode(&mut self, v: &Value) -> Result<Option<ObjectId>> {
        TermReader::encode(self.0, v)
    }

    fn sensitive(&mut self) -> Result<HashSet<i64>> {
        // no key was ever made, so nothing is sealed: skip without touching the dictionary
        match self.0.query_i64("SELECT 1 FROM seal_key LIMIT 1", &[]) {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(HashSet::new()),
            Err(e) if e.to_string().contains("no such table") => return Ok(HashSet::new()),
            Err(e) => return Err(e),
        }
        let mut out = HashSet::new();
        let (Some(flag), Some(yes)) = (
            TermReader::encode(self.0, &Value::iri(vocab::SYS_SENSITIVE))?,
            TermReader::encode(self.0, &Value::Bool(true))?,
        ) else {
            return Ok(out);
        };
        self.0.query(
            "SELECT s FROM triple WHERE p = ?1 AND o = ?2",
            &[SqlValue::Integer(flag.raw()), SqlValue::Integer(yes.raw())],
            &mut |r| {
                if let Some(s) = r[0].as_i64() {
                    out.insert(s);
                }
                Ok(())
            },
        )?;
        Ok(out)
    }

    fn sealed_objects(&mut self, p: i64, s: Option<i64>) -> Result<Vec<i64>> {
        let mut sql = "SELECT DISTINCT o FROM triple WHERE p = ?1 AND (o & 15) = ?2".to_string();
        let mut params = vec![SqlValue::Integer(p), SqlValue::Integer(Tag::Sealed as i64)];
        if let Some(s) = s {
            sql.push_str(" AND s = ?3");
            params.push(SqlValue::Integer(s));
        }
        let mut ids = Vec::new();
        self.0.query(&sql, &params, &mut |r| {
            ids.extend(r[0].as_i64());
            Ok(())
        })?;
        Ok(ids)
    }

    fn unseal(&mut self, keys: &SealKeys, id: i64) -> Result<Option<Value>> {
        let lex = self.0.first_row(
            "SELECT lex FROM term WHERE id = ?1",
            &[SqlValue::Integer(id >> 4)],
        )?;
        let Some(lex) = lex.as_ref().and_then(|r| r[0].as_str().map(str::to_string)) else {
            return Ok(None);
        };
        keys.unseal(&mut tm_core::seal::SqlKeys(self.0), &lex)
            .map(Some)
    }
}

/// [`SealedData`] on a storage-trait snapshot.
struct StoreData<'a>(&'a dyn tm_core::store::ReadStore);

impl SealedData for StoreData<'_> {
    fn encode(&mut self, v: &Value) -> Result<Option<ObjectId>> {
        tm_core::term::lookup_value(self.0, v)
    }

    fn sensitive(&mut self) -> Result<HashSet<i64>> {
        let (Some(flag), Some(yes)) = (
            tm_core::term::lookup_value(self.0, &Value::iri(vocab::SYS_SENSITIVE))?,
            tm_core::term::lookup_value(self.0, &Value::Bool(true))?,
        ) else {
            return Ok(HashSet::new());
        };
        let mut out = HashSet::new();
        for r in self.0.scan(
            tm_core::store::Pattern::new(None, Some(flag.raw()), Some(yes.raw())),
            tm_core::store::Scope::All,
        )? {
            out.insert(r?.s);
        }
        Ok(out)
    }

    fn sealed_objects(&mut self, p: i64, s: Option<i64>) -> Result<Vec<i64>> {
        let mut out = std::collections::BTreeSet::new();
        for r in self.0.scan(
            tm_core::store::Pattern::new(s, Some(p), None),
            tm_core::store::Scope::All,
        )? {
            let o = r?.o;
            if (o & 15) == Tag::Sealed as i64 {
                out.insert(o);
            }
        }
        Ok(out.into_iter().collect())
    }

    fn unseal(&mut self, _keys: &SealKeys, id: i64) -> Result<Option<Value>> {
        // the snapshot carries the key manager of its store
        let Some(t) = self.0.term(id >> 4)? else {
            return Ok(None);
        };
        self.0.unseal(&t.lex).map(Some)
    }
}

/// The raw id of a constant position, `None` when it names nothing in the database.
fn resolve(data: &mut dyn SealedData, t: &TermOrVar) -> Result<Option<Option<i64>>> {
    Ok(match t {
        TermOrVar::Const(v) => Some(data.encode(v)?.map(ObjectId::raw)),
        TermOrVar::Id(id) => Some(Some(id.raw())),
        _ => None,
    })
}

struct Rewriter<'a> {
    data: &'a mut dyn SealedData,
    keys: &'a SealKeys,
    sensitive: HashSet<i64>,
    fresh: usize,
    /// Object variables of sensitive patterns, which no expression may read.
    sealed_vars: Vec<Var>,
}

impl Rewriter<'_> {
    /// The sealed ids of predicate `p` (and subject `s`, when given) whose
    /// plaintext is `want`.
    fn matching(&mut self, p: i64, s: Option<i64>, want: &Value) -> Result<Vec<i64>> {
        let mut out = Vec::new();
        for id in self.data.sealed_objects(p, s)? {
            if self.data.unseal(self.keys, id)?.as_ref() == Some(want) {
                out.push(id);
            }
        }
        Ok(out)
    }

    fn op(&mut self, op: &mut Op) -> Result<()> {
        if let Op::Triple(t) = op {
            if let Some(p) = resolve(self.data, &t.p)?.flatten() {
                if self.sensitive.contains(&p) {
                    return self.triple(op, p);
                }
            }
        }
        // `FILTER(?o = "c")` over a sensitive pattern is constant equality too
        if let Op::Filter(f) = op {
            self.equalities(f)?;
        }
        for c in op.children_mut() {
            self.op(c)?;
        }
        self.expr_ops(op)
    }

    /// Rewrites the operators nested in the operator's own expressions (`EXISTS`).
    fn expr_ops(&mut self, op: &mut Op) -> Result<()> {
        let mut exprs: Vec<&mut Expr> = Vec::new();
        match op {
            Op::Filter(f) => exprs.push(&mut f.cond),
            Op::Extend(e) => exprs.push(&mut e.expr),
            Op::LeftJoin(l) => exprs.extend(l.cond.as_mut()),
            _ => {}
        }
        for e in exprs {
            self.expr(e)?;
        }
        Ok(())
    }

    fn expr(&mut self, e: &mut Expr) -> Result<()> {
        if let Expr::Exists(op, _) = e {
            return self.op(op);
        }
        for c in sub_exprs_mut(e) {
            self.expr(c)?;
        }
        Ok(())
    }

    /// Turns the conjuncts `?v = const` of `f` into sealed matches when `?v` is the
    /// object of a sensitive pattern under `f`, and drops them from the condition.
    fn equalities(&mut self, f: &mut tm_ir::op::Filter) -> Result<()> {
        let conjuncts: Vec<Expr> =
            match std::mem::replace(&mut f.cond, Expr::Const(Value::Bool(true))) {
                Expr::And(xs) => xs,
                x => vec![x],
            };
        let mut keep = Vec::new();
        for c in conjuncts {
            let eq = match &c {
                Expr::Cmp(tm_ir::expr::CmpOp::Eq, a, b) => match (&**a, &**b) {
                    (Expr::Var(v), Expr::Const(k)) | (Expr::Const(k), Expr::Var(v)) => {
                        Some((v.clone(), k.clone()))
                    }
                    _ => None,
                },
                _ => None,
            };
            match eq {
                Some((v, k)) if self.bind_equal(&mut f.input, &v, &k)? => {}
                _ => keep.push(c),
            }
        }
        f.cond = match keep.len() {
            0 => Expr::Const(Value::Bool(true)),
            1 => keep.remove(0),
            _ => Expr::And(keep),
        };
        Ok(())
    }

    /// Restricts the sensitive pattern whose object variable is `v` to the sealed
    /// values equal to `want`; false when there is no such pattern under `op`.
    fn bind_equal(&mut self, op: &mut Op, v: &Var, want: &Value) -> Result<bool> {
        match op {
            Op::Filter(f) => self.bind_equal(&mut f.input, v, want),
            Op::Triple(t) if t.o == TermOrVar::Var(v.clone()) => {
                let Some(p) = resolve(self.data, &t.p)?.flatten() else {
                    return Ok(false);
                };
                if !self.sensitive.contains(&p) {
                    return Ok(false);
                }
                let s = self.subject_filter(&t.s)?;
                let ids = self.matching(p, s, want)?;
                let pattern = t.clone();
                *op = values_join(pattern, v.clone(), ids);
                self.fresh += 1;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// The subject restriction of a scan: none for a variable, an id that matches
    /// nothing for a constant the database does not know.
    fn subject_filter(&mut self, s: &TermOrVar) -> Result<Option<i64>> {
        Ok(match resolve(self.data, s)? {
            None => None,
            Some(Some(s)) => Some(s),
            Some(None) => Some(i64::MIN),
        })
    }

    fn triple(&mut self, op: &mut Op, p: i64) -> Result<()> {
        let Op::Triple(t) = op else { return Ok(()) };
        match &t.o {
            TermOrVar::Var(v) => {
                self.sealed_vars.push(v.clone());
                Ok(())
            }
            TermOrVar::Const(want) => {
                let want = want.clone();
                let s = self.subject_filter(&t.s)?;
                let ids = self.matching(p, s, &want)?;
                self.fresh += 1;
                let var = Var::new(format!("_sealed{}", self.fresh));
                let mut pattern: TriplePattern = t.clone();
                pattern.o = TermOrVar::Var(var.clone());
                *op = values_join(pattern, var, ids);
                Ok(())
            }
            // an id or parameter object is not a plain literal: left to the planner
            _ => Ok(()),
        }
    }

    /// Refuses an expression that reads a sealed object variable.
    fn check(&self, op: &Op) -> Result<()> {
        let mut exprs: Vec<&Expr> = Vec::new();
        match op {
            Op::Filter(f) => exprs.push(&f.cond),
            Op::Extend(e) => exprs.push(&e.expr),
            Op::LeftJoin(l) => exprs.extend(l.cond.as_ref()),
            Op::OrderLimit(o) => exprs.extend(o.keys.iter().map(|k| &k.expr)),
            Op::RowNumber(r) => exprs.extend(r.order.iter().map(|k| &k.expr)),
            Op::Aggregate(a) => exprs.extend(a.aggs.iter().filter_map(|g| g.arg.as_ref())),
            _ => {}
        }
        let mut vars = Vec::new();
        // the `isLiteral(?o)` guard Cypher adds to a property read says nothing
        // about the value, and a sealed object is a literal
        exprs
            .iter()
            .filter(|e| !matches!(e, Expr::Func(tm_ir::expr::Func::IsLiteral, a) if matches!(a.as_slice(), [Expr::Var(_)])))
            .for_each(|e| e.vars(&mut vars));
        if vars.iter().any(|v| self.sealed_vars.contains(v)) {
            return Err(Error::unsupported(
                "comparing or computing on a sealed value (only a constant object in the \
                 pattern can match one)",
            ));
        }
        for c in op.children() {
            self.check(c)?;
        }
        // operators nested in `EXISTS`
        let mut nested = Vec::new();
        for e in exprs {
            exists_ops(e, &mut nested);
        }
        for n in nested {
            self.check(n)?;
        }
        Ok(())
    }
}

/// The operators of every `EXISTS` inside `e`.
fn exists_ops<'a>(e: &'a Expr, out: &mut Vec<&'a Op>) {
    match e {
        Expr::Exists(op, _) => out.push(op),
        Expr::Var(_) | Expr::Const(_) | Expr::Param(_) | Expr::Bound(_) => {}
        Expr::Cmp(_, a, b) | Expr::SameTerm(a, b) | Expr::Arith(_, a, b) => {
            exists_ops(a, out);
            exists_ops(b, out);
        }
        Expr::And(v) | Expr::Or(v) | Expr::Coalesce(v) | Expr::List(v) | Expr::Func(_, v) => {
            v.iter().for_each(|x| exists_ops(x, out))
        }
        Expr::Not(a) | Expr::Neg(a) => exists_ops(a, out),
        Expr::In(a, v, _) => {
            exists_ops(a, out);
            v.iter().for_each(|x| exists_ops(x, out));
        }
        Expr::If(a, b, c) => {
            exists_ops(a, out);
            exists_ops(b, out);
            exists_ops(c, out);
        }
        Expr::Lookup(l) => exists_ops(&l.subject, out),
    }
}

fn values_join(pattern: TriplePattern, var: Var, ids: Vec<i64>) -> Op {
    Op::Join(Join {
        inputs: vec![
            Op::Triple(pattern),
            Op::Values(Values {
                vars: vec![var],
                rows: ids
                    .into_iter()
                    .map(|id| vec![Some(TermOrVar::Id(ObjectId::from_raw(id)))])
                    .collect(),
            }),
        ],
        null_safe: Vec::new(),
    })
}

/// The direct sub-expressions of `e` (not the operator of an `EXISTS`).
fn sub_exprs_mut(e: &mut Expr) -> Vec<&mut Expr> {
    match e {
        Expr::Var(_) | Expr::Const(_) | Expr::Param(_) | Expr::Bound(_) | Expr::Exists(..) => {
            Vec::new()
        }
        Expr::Cmp(_, a, b) | Expr::SameTerm(a, b) | Expr::Arith(_, a, b) => {
            vec![&mut **a, &mut **b]
        }
        Expr::And(v) | Expr::Or(v) | Expr::Coalesce(v) | Expr::List(v) | Expr::Func(_, v) => {
            v.iter_mut().collect()
        }
        Expr::Not(a) | Expr::Neg(a) => vec![&mut **a],
        Expr::In(a, v, _) => std::iter::once(&mut **a).chain(v.iter_mut()).collect(),
        Expr::If(a, b, c) => vec![&mut **a, &mut **b, &mut **c],
        Expr::Lookup(l) => vec![&mut *l.subject],
    }
}

/// Rewrites `q` for sealed values, or returns `None` when nothing in it needs it.
// @tg: implements:: [[openspec:crypto-shredding#Reading sealed values]]
pub(crate) fn rewrite(
    exec: &mut dyn Executor,
    keys: &SealKeys,
    q: &tm_ir::IrQuery,
) -> Result<Option<tm_ir::IrQuery>> {
    rewrite_with(&mut SqlData(exec), keys, q)
}

/// [`rewrite`] over a storage-trait snapshot, for the native runner.
// @tg: implements:: [[openspec:crypto-shredding#Sealing on redb]]
pub fn rewrite_store(
    store: &dyn tm_core::store::ReadStore,
    keys: &SealKeys,
    q: &tm_ir::IrQuery,
) -> Result<Option<tm_ir::IrQuery>> {
    rewrite_with(&mut StoreData(store), keys, q)
}

fn rewrite_with(
    data: &mut dyn SealedData,
    keys: &SealKeys,
    q: &tm_ir::IrQuery,
) -> Result<Option<tm_ir::IrQuery>> {
    if !keys.is_enabled() {
        return Ok(None);
    }
    let sensitive = data.sensitive()?;
    if sensitive.is_empty() {
        return Ok(None);
    }
    let mut out = q.clone();
    let mut rw = Rewriter {
        data,
        keys,
        sensitive,
        fresh: 0,
        sealed_vars: Vec::new(),
    };
    rw.op(&mut out.root)?;
    rw.check(&out.root)?;
    Ok((rw.fresh > 0 || !rw.sealed_vars.is_empty()).then_some(out))
}
