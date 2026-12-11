//! Running a prepared query on one connection (design D3, D14): plan lookups, the
//! single SQL statement and decoding all use the same executor, so they share
//! one snapshot. The caller opens the read transaction on a reader (or runs on
//! the writer inside a speculation's savepoint).

use std::cell::RefCell;
use std::collections::HashMap;

use tm_core::{budget, Executor, Result, SqlValue, ValidSel, Value};
use tm_ir::{IrQuery, Var};

use crate::decode::{CacheMode, Decoder, ExecLoad};
use crate::lftj::LftjPattern;
use crate::plan::analyze::Dom;
use crate::plan::normalize::Planner;
use crate::plan::{CachedPlanSource, Cell, ExecSource, Node, PTerm, PTriple, PValues, PlanSource};
use crate::result::{Explain, QueryResult, RegionInfo, RegionKind, ResultValue};
use crate::scan::{view_predicates, ResolvedTx};
use crate::sqlgen::{Gen, ParamAlloc};
use crate::QueryEngine;

/// A validated query with its parameters bound, ready to run on any connection.
///
/// Made by [`QueryEngine::prepare`]. It holds no connection and no snapshot, so
/// it can be run more than once; each run re-plans against the data it sees.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub(crate) query: IrQuery,
    pub(crate) columns: Vec<Var>,
}

impl Prepared {
    /// `like` with its query replaced (the sealed-equality rewrite of the native runner).
    #[doc(hidden)]
    pub fn with_query(query: IrQuery, like: &Prepared) -> Prepared {
        Prepared {
            query,
            columns: like.columns.clone(),
        }
    }

    /// The result columns.
    pub fn columns(&self) -> &[Var] {
        &self.columns
    }

    /// The bound query.
    pub fn query(&self) -> &IrQuery {
        &self.query
    }
}

/// Where a query runs: an executor handle plus the cache mode.
pub struct ExecContext<'a> {
    /// The connection.
    pub exec: &'a mut dyn Executor,
    /// Shared (reader) or scoped (speculation) term caching.
    pub cache: CacheMode,
}

enum Body {
    Empty,
    Rows(PValues, Vec<Var>),
    Sql {
        sql: String,
        params: Vec<SqlValue>,
        doms: Vec<Dom>,
    },
}

struct Planned {
    body: Body,
    regions: Vec<RegionInfo>,
    synthetic: HashMap<i64, Value>,
}

fn constant_rows(node: &Node) -> Option<(PValues, Option<Vec<Var>>)> {
    match node {
        Node::Values(v) => Some((v.clone(), None)),
        Node::Project(i, vars, false) => match &**i {
            Node::Values(v) => Some((v.clone(), Some(vars.clone()))),
            _ => None,
        },
        _ => None,
    }
}

/// Maximum rows counted by a bounded SQLite cardinality probe for BGP ordering.
const SQL_PROBE_CAP: i64 = 512;

fn probe_triple_card(
    engine: &QueryEngine,
    exec: &mut dyn Executor,
    t: &PTriple,
    use_shared_cache: bool,
    last_t_slot: &mut Option<i64>,
) -> Result<u64> {
    let key = (
        match t.s {
            PTerm::Id(id) => Some(id.raw()),
            PTerm::Var(_) => None,
        },
        match t.p {
            PTerm::Id(id) => Some(id.raw()),
            PTerm::Var(_) => None,
        },
        match t.o {
            PTerm::Id(id) => Some(id.raw()),
            PTerm::Var(_) => None,
        },
    );
    let cacheable =
        use_shared_cache && t.view.tx == ResolvedTx::Now && t.view.valid == ValidSel::Unfiltered;
    if cacheable {
        let lt = match *last_t_slot {
            Some(v) => v,
            None => {
                let v = exec
                    .query_i64("SELECT coalesce(max(t), 0) FROM tx", &[])?
                    .unwrap_or(0);
                *last_t_slot = Some(v);
                v
            }
        };
        if let Ok(guard) = engine.card_cache().read() {
            if let Some(c) = guard.get(lt, key) {
                return Ok(c);
            }
        }
    }
    let mut params = ParamAlloc::default();
    let mut conds = Vec::new();
    for (col, v) in [("s", key.0), ("p", key.1), ("o", key.2)] {
        if let Some(id) = v {
            let ph = params.push(SqlValue::Integer(id));
            conds.push(format!("t.{col} = +{ph}"));
        }
    }
    conds.extend(view_predicates("t", &t.view, &mut params));
    let lim = params.push(SqlValue::Integer(SQL_PROBE_CAP));
    let where_sql = if conds.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", conds.join(" AND "))
    };
    let sql = format!("SELECT count(*) FROM (SELECT 1 FROM triple AS t{where_sql} LIMIT {lim})");
    let count = exec.query_i64(&sql, params.values())?.unwrap_or(0).max(0) as u64;
    if cacheable {
        if let Some(lt) = *last_t_slot {
            if let Ok(mut guard) = engine.card_cache().write() {
                guard.put(lt, key, count);
            }
        }
    }
    Ok(count)
}

fn plan(
    engine: &QueryEngine,
    exec: &mut dyn Executor,
    p: &Prepared,
    cache_mode: CacheMode,
) -> Result<Planned> {
    let (node, synthetic) = {
        let src: Box<dyn PlanSource + '_> = if cache_mode == CacheMode::Shared {
            Box::new(CachedPlanSource::new(engine, ExecSource(&mut *exec)))
        } else {
            Box::new(ExecSource(&mut *exec))
        };
        let mut planner = Planner::with_source(src, &p.query);
        let node = planner.plan(&p.query.root)?;
        (node, std::mem::take(&mut planner.synthetic))
    };
    if let Node::Empty(_) = node {
        return Ok(Planned {
            body: Body::Empty,
            regions: Vec::new(),
            synthetic,
        });
    }
    if let Some((values, proj)) = constant_rows(&node) {
        return Ok(Planned {
            body: Body::Rows(values, proj.unwrap_or_else(|| p.columns.clone())),
            regions: Vec::new(),
            synthetic,
        });
    }
    // Both estimators read the same snapshot as planning.
    let exec_cell = RefCell::new(&mut *exec);
    let use_shared = cache_mode == CacheMode::Shared;
    let mut last_t_slot: Option<i64> = None;
    let mut estimate = |ps: &[LftjPattern], cap: u64| {
        let mut e = exec_cell.borrow_mut();
        crate::lftj::estimate(&mut **e, ps, cap)
    };
    let mut card_estimate = |t: &PTriple| {
        let mut e = exec_cell.borrow_mut();
        probe_triple_card(engine, &mut **e, t, use_shared, &mut last_t_slot)
    };
    let mut gen = Gen::new(p.query.semantics, &engine.registry, &engine.options);
    gen.estimator = Some(&mut estimate);
    gen.card_estimator = Some(&mut card_estimate);
    gen.set_synthetic(&synthetic);
    let (sql, doms) = gen.root(&node, &p.columns)?;
    Ok(Planned {
        body: Body::Sql {
            sql,
            params: gen.params.values().to_vec(),
            doms,
        },
        regions: gen.regions,
        synthetic,
    })
}

/// `p` with constant equality on sealed values resolved, when it needs that.
fn sealed_form(
    engine: &QueryEngine,
    exec: &mut dyn Executor,
    p: &Prepared,
) -> Result<Option<Prepared>> {
    Ok(
        crate::sealed_query::rewrite(exec, engine.seal_keys(), &p.query)?.map(|query| Prepared {
            query,
            columns: p.columns.clone(),
        }),
    )
}

/// Plans, runs and decodes a prepared query.
pub fn run(engine: &QueryEngine, ctx: ExecContext<'_>, p: &Prepared) -> Result<QueryResult> {
    let exec = ctx.exec;
    let sealed = sealed_form(engine, &mut *exec, p)?;
    let p = sealed.as_ref().unwrap_or(p);
    let planned = plan(engine, &mut *exec, p, ctx.cache)?;
    let mut dec = Decoder::new(engine.term_cache(), ctx.cache, &planned.synthetic)
        .with_keys(engine.seal_keys().clone());
    let mut rows = Vec::new();
    // only an operation with a budget pays for counting decoded bytes
    let metered = budget::active();
    match &planned.body {
        Body::Empty => {}
        Body::Rows(v, proj) => {
            for r in &v.rows {
                let mut out = Vec::new();
                for col in &p.columns {
                    let cell = match (v.vars.iter().position(|x| x == col), proj.contains(col)) {
                        (Some(i), true) => match &r[i] {
                            None => None,
                            Some(Cell::Id(id)) => {
                                Some(ResultValue::Term(dec.term(&mut ExecLoad(&mut *exec), *id)?))
                            }
                            Some(Cell::Int(n)) => Some(ResultValue::Term(Value::Int(*n))),
                            Some(Cell::EmptyList) => Some(ResultValue::List(Vec::new())),
                        },
                        _ => None,
                    };
                    out.push(cell);
                }
                if metered {
                    budget::charge_rows(1)?;
                    charge_row(&out)?;
                }
                rows.push(out);
            }
        }
        Body::Sql { sql, params, doms } => {
            engine.run_hook();
            // an operation budget counts rows as SQL produces them, so a runaway
            // result fails before it is materialised (lat.md/query#Query Budgets)
            let mut raw = Vec::new();
            exec.query(sql, params, &mut |r| {
                if metered {
                    budget::charge_rows(1)?;
                }
                raw.push(r.to_vec());
                Ok(())
            })?;
            dec.stats.sql_executed = true;
            for r in raw {
                let mut out = Vec::with_capacity(doms.len());
                for (v, d) in r.iter().zip(doms) {
                    out.push(dec.cell(&mut ExecLoad(&mut *exec), v, d)?);
                }
                if metered {
                    charge_row(&out)?;
                }
                rows.push(out);
            }
        }
    }
    Ok(QueryResult {
        columns: p.columns.clone(),
        rows,
        stats: dec.stats,
    })
}

/// Charges the decoded bytes of one result row to the operation budget.
fn charge_row(row: &[Option<ResultValue>]) -> Result<()> {
    fn bytes(c: &Option<ResultValue>) -> u64 {
        match c {
            None => 8,
            Some(ResultValue::Term(v)) => budget::value_bytes(v),
            Some(ResultValue::List(xs)) => 8 + xs.iter().map(bytes).sum::<u64>(),
        }
    }
    budget::charge_bytes(row.iter().map(bytes).sum())
}

fn scan_target(detail: &str) -> Option<&str> {
    let mut words = detail.split_whitespace();
    match words.next()? {
        "SCAN" | "SEARCH" => words.next(),
        _ => None,
    }
}

/// Explains a prepared query: routing, SQL, parameters and `EXPLAIN QUERY PLAN`
/// with the real parameters bound. The query itself is never stepped.
pub fn explain(engine: &QueryEngine, exec: &mut dyn Executor, p: &Prepared) -> Result<Explain> {
    let planned = plan(engine, &mut *exec, p, CacheMode::Scoped)?;
    let Body::Sql { sql, params, .. } = planned.body else {
        return Ok(Explain {
            regions: planned.regions,
            short_circuit: true,
            sql: None,
            params: Vec::new(),
            query_plan: Vec::new(),
        });
    };
    let rows = exec.rows(&format!("EXPLAIN QUERY PLAN {sql}"), &params)?;
    let plan: Vec<String> = rows
        .iter()
        .filter_map(|r| r.last().and_then(|d| d.as_str()).map(str::to_string))
        .collect();
    let mut regions = planned.regions;
    for reg in &mut regions {
        reg.query_plan = plan
            .iter()
            .filter(|d| scan_target(d).is_some_and(|t| reg.aliases.iter().any(|a| a == t)))
            .cloned()
            .collect();
        if reg.kind == RegionKind::Sql && reg.aliases.is_empty() {
            reg.query_plan = plan.clone();
        }
    }
    Ok(Explain {
        regions,
        short_circuit: false,
        sql: Some(sql),
        params,
        query_plan: plan,
    })
}
