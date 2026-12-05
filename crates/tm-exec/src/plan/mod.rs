//! Planning: parameters, views, constants, normalisation, analysis and routing.
//!
//! The planner turns a bound [`tm_ir::IrQuery`] into a [`Node`] tree whose
//! constants are encoded, whose views are resolved and in which patterns that
//! cannot match have become [`Node::Empty`].

pub mod analyze;
pub mod bind;
pub mod encode;
pub mod normalize;
pub mod resolve;
pub mod route;

use std::collections::HashSet;

use tm_core::codec::{self, Encoded};
use tm_core::term::TermKey;
use tm_core::{Executor, ObjectId, Result, SqlValue, TermReader, Value};
use tm_ir::{AggFunc, ArithOp, CmpOp, Func, LookupMode, Var};

use crate::result::RouteNote;
use crate::scan::ResolvedView;
use crate::virtual_pred::VirtualPred;
use crate::QueryEngine;

/// The data a planner reads: constant encoding, instant resolution,
/// `pred_multi` and volatile presence. The SQL path reads them on the executing
/// connection ([`ExecSource`]); the native runner reads them from a storage-trait
/// snapshot.
pub trait PlanSource {
    /// The ObjectId of a value (lookup only, never inserts).
    fn encode(&mut self, v: &Value) -> Result<Option<ObjectId>>;
    /// The largest transaction number whose instant is at most `ms` (0: none).
    fn instant_to_t(&mut self, ms: i64) -> Result<u64>;
    /// True when `p` is recorded in `pred_multi`.
    fn pred_multi(&mut self, p: ObjectId) -> Result<bool>;
    /// The current `meta.multi_version` (when supported, enables shared `pred_multi` caching).
    fn multi_version(&mut self) -> Result<Option<i64>> {
        Ok(None)
    }
    /// All predicate raw ids in `pred_multi` (used to populate the versioned cache).
    fn pred_multi_all(&mut self) -> Result<Option<HashSet<i64>>> {
        Ok(None)
    }
    /// True when the `volatile` table holds at least one row.
    fn has_any_volatile(&mut self) -> Result<bool> {
        Ok(true)
    }
    /// True when the `volatile` table holds at least one row for `key`.
    fn has_volatile(&mut self, _key: ObjectId) -> Result<bool> {
        Ok(true)
    }
}

/// Wraps any [`PlanSource`] with `QueryEngine`'s positive-only committed encoding
/// cache and `multi_version`-keyed `pred_multi` cache (for `CacheMode::Shared`).
pub struct CachedPlanSource<'a, S> {
    engine: &'a QueryEngine,
    inner: S,
    multi_ver: Option<Option<i64>>,
}

impl<'a, S: PlanSource> CachedPlanSource<'a, S> {
    /// Wraps `inner` with shared committed caches from `engine`.
    pub fn new(engine: &'a QueryEngine, inner: S) -> Self {
        CachedPlanSource {
            engine,
            inner,
            multi_ver: None,
        }
    }
}

impl<S: PlanSource> PlanSource for CachedPlanSource<'_, S> {
    fn encode(&mut self, v: &Value) -> Result<Option<ObjectId>> {
        match codec::encode(v) {
            Encoded::Inline(id) => id.check_origin().map(|_| Some(id)),
            Encoded::Term(spec) if spec.datatype.is_none() => {
                let key = TermKey {
                    tag: spec.tag as u8,
                    lex: spec.lex,
                    dt: None,
                    lang: spec.lang,
                };
                if let Some(id) = self.engine.cached_encode(&key) {
                    return Ok(Some(id));
                }
                let found = self.inner.encode(v)?;
                if let Some(id) = found {
                    self.engine.put_cached_encode(key, id);
                }
                Ok(found)
            }
            Encoded::Term(_) => self.inner.encode(v),
        }
    }

    fn instant_to_t(&mut self, ms: i64) -> Result<u64> {
        self.inner.instant_to_t(ms)
    }

    fn pred_multi(&mut self, p: ObjectId) -> Result<bool> {
        let ver = match self.multi_ver {
            Some(v) => v,
            None => {
                let v = self.inner.multi_version()?;
                self.multi_ver = Some(v);
                v
            }
        };
        if let Some(ver) = ver {
            if let Some(hit) = self.engine.cached_pred_multi(ver, p.raw()) {
                return Ok(hit);
            }
            if let Some(all) = self.inner.pred_multi_all()? {
                let contains = all.contains(&p.raw());
                self.engine.put_cached_pred_multi(ver, all);
                return Ok(contains);
            }
        }
        self.inner.pred_multi(p)
    }

    fn has_any_volatile(&mut self) -> Result<bool> {
        self.inner.has_any_volatile()
    }

    fn has_volatile(&mut self, key: ObjectId) -> Result<bool> {
        self.inner.has_volatile(key)
    }
}

/// A [`PlanSource`] on a SQL connection.
pub struct ExecSource<'a>(pub &'a mut dyn Executor);

impl PlanSource for ExecSource<'_> {
    fn encode(&mut self, v: &Value) -> Result<Option<ObjectId>> {
        TermReader::encode(self.0, v)
    }

    fn instant_to_t(&mut self, ms: i64) -> Result<u64> {
        Ok(self
            .0
            .query_i64(
                "SELECT coalesce(max(t), 0) FROM tx WHERE instant <= ?1",
                &[SqlValue::Integer(ms)],
            )?
            .unwrap_or(0)
            .max(0) as u64)
    }

    fn pred_multi(&mut self, p: ObjectId) -> Result<bool> {
        Ok(self
            .0
            .query_i64(
                "SELECT 1 FROM pred_multi WHERE p = ?1",
                &[SqlValue::Integer(p.raw())],
            )?
            .is_some())
    }

    fn multi_version(&mut self) -> Result<Option<i64>> {
        self.0
            .query_i64("SELECT value FROM meta WHERE key = 'multi_version'", &[])
    }

    fn pred_multi_all(&mut self) -> Result<Option<HashSet<i64>>> {
        let mut set = HashSet::new();
        self.0.query("SELECT p FROM pred_multi", &[], &mut |r| {
            if let Some(p) = r[0].as_i64() {
                set.insert(p);
            }
            Ok(())
        })?;
        Ok(Some(set))
    }

    fn has_any_volatile(&mut self) -> Result<bool> {
        Ok(self
            .0
            .query_i64("SELECT 1 FROM volatile LIMIT 1", &[])?
            .is_some())
    }

    fn has_volatile(&mut self, key: ObjectId) -> Result<bool> {
        Ok(self
            .0
            .query_i64(
                "SELECT 1 FROM volatile WHERE key = ?1 LIMIT 1",
                &[SqlValue::Integer(key.raw())],
            )?
            .is_some())
    }
}

/// A pattern position after encoding.
#[derive(Clone, Debug, PartialEq)]
pub enum PTerm {
    /// A variable.
    Var(Var),
    /// An encoded constant.
    Id(ObjectId),
}

impl PTerm {
    /// The variable, if this is one.
    pub fn var(&self) -> Option<&Var> {
        match self {
            PTerm::Var(v) => Some(v),
            PTerm::Id(_) => None,
        }
    }
}

/// A stored-triple pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct PTriple {
    /// Subject.
    pub s: PTerm,
    /// Predicate.
    pub p: PTerm,
    /// Object.
    pub o: PTerm,
    /// Eid variable.
    pub eid: Option<Var>,
    /// Resolved view.
    pub view: ResolvedView,
    /// Match group (only under relationship isomorphism).
    pub iso_group: Option<u32>,
    /// Add the canonical-eid predicate (set semantics, design D10 / D27).
    pub canonical: bool,
}

/// The object of a virtual-predicate pattern.
#[derive(Clone, Debug, PartialEq)]
pub enum PObj {
    /// A variable bound to the computed object.
    Var(Var),
    /// A constant, as the column value it compares with.
    Column(i64),
}

/// A virtual-predicate pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct PVirtual {
    /// The statement: an eid variable or a statement id.
    pub subject: PTerm,
    /// The predicate.
    pub pred: VirtualPred,
    /// The object.
    pub object: PObj,
    /// Resolved view of the statement.
    pub view: ResolvedView,
}

/// A pattern that also matches volatile values (`{Now, Unfiltered}` only).
#[derive(Clone, Debug, PartialEq)]
pub struct PVolatile {
    /// Subject.
    pub s: PTerm,
    /// The key / predicate.
    pub p: ObjectId,
    /// Object.
    pub o: PTerm,
}

/// A routed path pattern: `tm_path(arg, path, mode, max_hops, view)` binds `other`
/// from its `"end"` column.
#[derive(Clone, Debug, PartialEq)]
pub struct PPath {
    /// The endpoint the call starts from (the start, or the end when inverted).
    pub arg: PTerm,
    /// The other endpoint.
    pub other: PTerm,
    /// Path text (already inverted when routed from the end).
    pub text: String,
    /// Mode text.
    pub mode: &'static str,
    /// Hop cap.
    pub max_hops: Option<u32>,
    /// Path variable.
    pub bind_path: Option<Var>,
    /// The arrival variable of a time-respecting path (the `arrival` column).
    pub bind_arrival: Option<Var>,
    /// View text, with the `timeRespecting[/<ms>]` and `hopCap` parts of the call.
    pub view_text: String,
    /// Forward or inverted.
    pub note: RouteNote,
    /// The graph selection (the `graphs` argument of the call).
    pub graphs: PGraphs,
    /// The resolved view (for the graph enumeration of [`PGraphs::Var`]).
    pub view: ResolvedView,
    /// The id of `sys:inGraph`; `None` when no membership was ever written.
    pub in_graph: Option<ObjectId>,
}

/// A text recall: `tm_text(query, mode, view, graphs, limit)` binds the eid and
/// the optional score, rank and confidence columns.
#[derive(Clone, Debug, PartialEq)]
pub struct PText {
    /// The words.
    pub query: String,
    /// `all`, `any` or `phrase`.
    pub mode: &'static str,
    /// View text (as for `tm_path`).
    pub view_text: String,
    /// The graph filter: `None` = any statement.
    pub graphs: Option<Vec<ObjectId>>,
    /// Hit limit.
    pub limit: Option<u32>,
    /// Eid variable.
    pub eid: Var,
    /// Score variable.
    pub score: Option<Var>,
    /// Rank variable.
    pub rank: Option<Var>,
    /// Confidence variable.
    pub confidence: Option<Var>,
}

/// The program of a planned Datalog call.
#[derive(Clone, Debug, PartialEq)]
pub enum PDlProgram {
    /// A stored program: the node's IRI.
    Stored(String),
    /// Program text.
    Text(String),
}

/// A Datalog goal call: `tm_datalog(spec)` binds the goal's variables and the
/// optional interval columns. Evaluated once per execution.
#[derive(Clone, Debug, PartialEq)]
pub struct PDatalog {
    /// The language of the program.
    pub language: tm_ir::GoalLanguage,
    /// The program.
    pub program: PDlProgram,
    /// The goal body.
    pub goal: String,
    /// View text (as for `tm_path`).
    pub view_text: String,
    /// The goal variables and the variables they bind, in column order.
    pub outputs: Vec<(String, Var)>,
    /// The interval start and end variables.
    pub valid: Option<(Var, Var)>,
}

/// A vector recall: `tm_vector(model, vector, view, graphs, limit)` binds the eid
/// and the optional similarity, rank and confidence columns.
#[derive(Clone, Debug, PartialEq)]
pub struct PVector {
    /// The model IRI.
    pub model: String,
    /// The query vector as a JSON array.
    pub vector: String,
    /// View text (as for `tm_path`).
    pub view_text: String,
    /// The graph filter: `None` = any statement.
    pub graphs: Option<Vec<ObjectId>>,
    /// Hit limit.
    pub limit: Option<u32>,
    /// Eid variable.
    pub eid: Var,
    /// Similarity variable.
    pub similarity: Option<Var>,
    /// Rank variable.
    pub rank: Option<Var>,
    /// Confidence variable.
    pub confidence: Option<Var>,
    /// The predicate filter: `None` = any predicate.
    pub predicates: Option<Vec<ObjectId>>,
}

/// A hybrid recall: `tm_recall(text, mode, model, vector, view, graphs, limit,
/// expand)` binds the eid and the optional score, rank and via columns.
#[derive(Clone, Debug, PartialEq)]
pub struct PRecall {
    /// The words, if there is a text channel.
    pub text: Option<String>,
    /// `all`, `any` or `phrase`.
    pub mode: &'static str,
    /// The model IRI, if there is a vector channel.
    pub model: Option<String>,
    /// The query vector as a JSON array, if there is a vector channel.
    pub vector: Option<String>,
    /// View text (as for `tm_path`).
    pub view_text: String,
    /// The graph filter: `None` = any statement.
    pub graphs: Option<Vec<ObjectId>>,
    /// Fused-hit limit.
    pub limit: Option<u32>,
    /// Expansion per fused hit.
    pub expand: u32,
    /// Eid variable.
    pub eid: Var,
    /// Score variable.
    pub score: Option<Var>,
    /// Rank variable.
    pub rank: Option<Var>,
    /// Via variable.
    pub via: Option<Var>,
}

/// The graph selection of a routed path.
#[derive(Clone, Debug, PartialEq)]
pub enum PGraphs {
    /// No graph filter: the call gets no `graphs` argument.
    Any,
    /// Every traversed statement is in one of these graphs. Graphs missing from the
    /// dictionary are dropped, so the list may be empty (only zero-hop rows).
    Ids(Vec<ObjectId>),
    /// The path lies in the graph bound to the variable: a column of the join when
    /// a pattern of it binds the variable, otherwise each graph of the view in turn.
    Var(Var),
}

/// A Values cell after encoding.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    /// A term (possibly a plan-local id for a value missing from the dictionary).
    Id(ObjectId),
    /// A computed integer (the count of an aggregate over an empty input).
    Int(i64),
    /// An empty list (`collect` over an empty input).
    EmptyList,
}

/// Inline rows after encoding.
#[derive(Clone, Debug, PartialEq)]
pub struct PValues {
    /// The variables.
    pub vars: Vec<Var>,
    /// The rows (`None` = UNDEF).
    pub rows: Vec<Vec<Option<Cell>>>,
}

/// A constant of an expression.
#[derive(Clone, Debug, PartialEq)]
pub struct PConst {
    /// The canonical value.
    pub value: Value,
    /// Its ObjectId: stored, inline, or plan-local; `None` for a plain string,
    /// IRI or number that is not in the dictionary (compared by value only).
    pub id: Option<ObjectId>,
}

/// A correlated lookup.
#[derive(Clone, Debug, PartialEq)]
pub struct PLookup {
    /// Subject expression.
    pub subject: Box<PExpr>,
    /// Encoded predicate.
    pub pred: ObjectId,
    /// Resolved view.
    pub view: ResolvedView,
    /// Multiplicity.
    pub multi: LookupMode,
    /// Also read volatile values (only honoured under `{Now, Unfiltered}`).
    pub volatile: bool,
}

/// A planned expression.
#[derive(Clone, Debug, PartialEq)]
pub enum PExpr {
    /// A variable.
    Var(Var),
    /// A constant.
    Const(PConst),
    /// A constant truth value (folded existence tests).
    Bool(bool),
    /// A missing value.
    Null,
    /// Comparison.
    Cmp(CmpOp, Box<PExpr>, Box<PExpr>),
    /// Term identity.
    SameTerm(Box<PExpr>, Box<PExpr>),
    /// Conjunction.
    And(Vec<PExpr>),
    /// Disjunction.
    Or(Vec<PExpr>),
    /// Negation.
    Not(Box<PExpr>),
    /// Bound test.
    Bound(Var),
    /// Membership.
    In(Box<PExpr>, Vec<PExpr>, bool),
    /// Arithmetic.
    Arith(ArithOp, Box<PExpr>, Box<PExpr>),
    /// Unary minus.
    Neg(Box<PExpr>),
    /// First non-missing.
    Coalesce(Vec<PExpr>),
    /// Conditional.
    If(Box<PExpr>, Box<PExpr>, Box<PExpr>),
    /// Built-in function.
    Func(Func, Vec<PExpr>),
    /// Existence test.
    Exists(Box<Node>, bool),
    /// Lookup.
    Lookup(PLookup),
    /// List literal.
    List(Vec<PExpr>),
}

/// A planned aggregate.
#[derive(Clone, Debug, PartialEq)]
pub struct PAgg {
    /// Output variable.
    pub var: Var,
    /// Function.
    pub func: AggFunc,
    /// Argument.
    pub arg: Option<PExpr>,
    /// Distinct.
    pub distinct: bool,
}

/// A planned sort key.
#[derive(Clone, Debug, PartialEq)]
pub struct PKey {
    /// Expression.
    pub expr: PExpr,
    /// Descending.
    pub desc: bool,
}

/// The planned operator tree.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// No rows; exposes these variables.
    Empty(Vec<Var>),
    /// Stored triples.
    Triple(PTriple),
    /// A virtual predicate.
    Virtual(PVirtual),
    /// Stored triples plus volatile values.
    Volatile(PVolatile),
    /// A path pattern (native region).
    Path(PPath),
    /// A text recall (`tm_text`).
    Text(PText),
    /// A Datalog goal call (`tm_datalog`).
    Datalog(PDatalog),
    /// Vector recall through `tm_vector`.
    Vector(PVector),
    /// Hybrid recall through `tm_recall`.
    Recall(PRecall),
    /// Inline rows.
    Values(PValues),
    /// List unnesting.
    Unnest(Box<Node>, PExpr, Var),
    /// Natural join with null-safe variables.
    Join(Vec<Node>, Vec<Var>),
    /// Optional join.
    LeftJoin(Box<Node>, Box<Node>, Option<PExpr>),
    /// Filter.
    Filter(Box<Node>, PExpr),
    /// Bag union.
    Union(Vec<Node>),
    /// Computed variable.
    Extend(Box<Node>, Var, PExpr),
    /// Grouping.
    Aggregate(Box<Node>, Vec<Var>, Vec<PAgg>),
    /// Projection.
    Project(Box<Node>, Vec<Var>, bool),
    /// Order, skip, limit.
    OrderLimit(Box<Node>, Vec<PKey>, Option<u64>, Option<u64>),
    /// Row numbering.
    RowNumber(Box<Node>, Vec<Var>, Vec<PKey>, Var),
    /// The input plus always-missing variables (an empty optional side or union
    /// branch).
    PadMissing(Box<Node>, Vec<Var>),
}
