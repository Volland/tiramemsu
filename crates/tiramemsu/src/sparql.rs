//! `View::sparql`: SPARQL queries and updates through the `tm-sparql` front end.

use tm_core::{Error, Result, TxOptions};
use tm_exec::{CacheMode, Explain, QueryResult};
use tm_ir::Params;
use tm_sparql::env::Env;
use tm_sparql::lower::{QueryForm, QueryPlan};
use tm_sparql::results::{json, nt, RdfTriple, Solutions};
use tm_sparql::Prepared;

use crate::view::View;

/// The result of [`View::sparql`]: which variant you get follows the query form.
/// Use [`SparqlResult::solutions`] for `SELECT`, and `write_sparql_json` or
/// `write_ntriples` for the wire formats.
#[derive(Clone, Debug, PartialEq)]
pub enum SparqlResult {
    /// A `SELECT` result.
    Solutions(Solutions),
    /// An `ASK` answer.
    Boolean(bool),
    /// A `CONSTRUCT` graph.
    Graph(Vec<RdfTriple>),
    /// The report of an update request.
    Update(tm_core::TxReport),
}

impl SparqlResult {
    /// The SPARQL 1.1 Query Results JSON of a `SELECT` or `ASK`.
    pub fn write_sparql_json(&self) -> Result<String> {
        match self {
            SparqlResult::Solutions(s) => Ok(json::write_select(s)),
            SparqlResult::Boolean(b) => Ok(json::write_ask(*b)),
            _ => Err(Error::unsupported(
                "SPARQL JSON for a graph or update result",
            )),
        }
    }

    /// N-Triples (RDF 1.2 N-Triples when a triple term occurs) of a `CONSTRUCT`.
    pub fn write_ntriples(&self) -> Result<String> {
        match self {
            SparqlResult::Graph(g) => Ok(nt::write(g)),
            _ => Err(Error::unsupported("N-Triples for a non-graph result")),
        }
    }

    /// The solutions of a `SELECT`.
    pub fn solutions(&self) -> Option<&Solutions> {
        match self {
            SparqlResult::Solutions(s) => Some(s),
            _ => None,
        }
    }
}

fn to_solutions(r: &QueryResult) -> Result<Solutions> {
    let vars = r.columns.iter().map(|v| v.name().to_string()).collect();
    let mut rows = Vec::with_capacity(r.rows.len());
    for row in &r.rows {
        let mut out = Vec::with_capacity(row.len());
        for cell in row {
            out.push(match cell {
                None => None,
                Some(c) => match c.as_term() {
                    Some(v) => Some(v.clone()),
                    None => return Err(Error::unsupported("a list value in a SPARQL result")),
                },
            });
        }
        rows.push(out);
    }
    Ok(Solutions {
        vars,
        rows,
        provenance: None,
        provenance_gaps: Vec::new(),
        path_completeness: None,
    })
}

/// Options of [`View::sparql_with`]. Build it with `..Default::default()` so that
/// options added later keep their defaults.
///
/// ```
/// use tiramemsu::SparqlOptions;
///
/// let opts = SparqlOptions {
///     provenance: true,
///     ..Default::default()
/// };
/// assert!(opts.provenance);
/// assert!(!SparqlOptions::default().provenance);
/// assert!(!SparqlOptions::default().query_only);
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SparqlOptions {
    /// Attach to each `SELECT` row the eids of the stored statements that matched
    /// to produce it ([`Solutions::provenance`]). Off by default.
    pub provenance: bool,
    /// Refuse an update request with `Unsupported("update in a query-only call")`
    /// before anything runs, so text from an untrusted caller can only read. Off
    /// by default.
    pub query_only: bool,
    /// Execution parameters: `$name` in a `SERVICE
    /// <urn:tiramemsu:tm:timeRespecting/$name>` scope takes its start instant from
    /// here (an integer of epoch milliseconds, an `xsd:date` or an `xsd:dateTime`).
    /// Empty by default.
    pub params: Params,
}

impl View<'_> {
    /// The environment for SPARQL text on this view: the view descriptor, the
    /// database `@vocab` and prefix table, and the start instant for `NOW()`.
    fn sparql_env(&self) -> Result<Env> {
        self.sparql_env_with(None)
    }

    /// [`View::sparql_env`] with the `@vocab` and prefix table given instead of
    /// read from the database (saved answers re-run with the settings they were
    /// saved with).
    pub(crate) fn sparql_env_with(&self, settings: Option<&Settings>) -> Result<Env> {
        let mut env = Env::new(self.descriptor());
        env.speculative = self.db().is_none();
        env.now_ms = match self.db() {
            Some(db) => db.now_ms(),
            None => std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64),
        };
        let (vocab_iri, prefixes) = match settings {
            Some(s) => s.clone(),
            None => self.either(
                |e, _| read_settings(e),
                |s, _, _| tm_store::read::settings(s),
            )?,
        };
        if let Some(v) = vocab_iri {
            env.vocab = v;
        }
        env.prefixes = prefixes;
        Ok(env)
    }

    /// Runs SPARQL query text on this view (`SELECT`, `ASK`, `CONSTRUCT`) or an
    /// update request on the plain current view. RDF 1.2 annotations (`{| ... |}`,
    /// `~ ?r`) reach the layers of a fact, and `SERVICE <urn:tiramemsu:tm:asOf/N>`
    /// changes the time of one group. `v:`, `sys:`, `tm:`, `rdf:`, `rdfs:` and `xsd:`
    /// are predeclared. An update is one transaction on the writer.
    ///
    /// # Errors
    ///
    /// `Parse` for invalid text, `Unsupported` for constructs outside the supported
    /// subset (including an update on an as-of, history or valid-at view), `Eval`
    /// for runtime errors, and the write errors of [`crate::Db::transact`] for updates.
    ///
    /// ```
    /// # use tiramemsu::*;
    /// # let dir = tempfile::tempdir().unwrap();
    /// # let db = Db::open(dir.path().join("m.db"), OpenOptions::default())?;
    /// db.now().sparql("INSERT DATA { v:alice v:worksAt v:acme }")?;
    /// let r = db.now().sparql("SELECT ?o WHERE { v:alice v:worksAt ?o }")?;
    /// let solutions = r.solutions().unwrap();
    /// assert_eq!(solutions.vars, ["o"]);
    /// assert_eq!(solutions.rows.len(), 1);
    /// assert!(matches!(db.now().sparql("SELECT ?"), Err(Error::Parse { .. })));
    /// # Ok::<(), Error>(())
    /// ```
    pub fn sparql(&self, text: &str) -> Result<SparqlResult> {
        self.sparql_with(text, &SparqlOptions::default())
    }

    /// Runs SPARQL text like [`View::sparql`], with options.
    ///
    /// With `provenance`, each row of a `SELECT` carries the eids of the stored
    /// statements that matched to produce it, read with [`Solutions::provenance`]:
    /// the patterns of the group, matched `OPTIONAL` parts, the `UNION` branch
    /// taken, annotations, `GRAPH` memberships and `SERVICE` time scopes (an eid
    /// matched in an as-of scope may be retracted now). Statements only tested by
    /// `FILTER EXISTS`, `NOT EXISTS` or `MINUS`, virtual predicates and recursive
    /// property paths add none; a query with a recursive path lists
    /// [`ProvenanceGap::RecursivePath`](crate::ProvenanceGap) in
    /// [`Solutions::provenance_gaps`], and [`Solutions::provenance_complete`] is
    /// then `Some(false)`. The rows themselves are those of [`View::sparql`];
    /// several eids with the same `(s, p, o)` are one SPARQL triple and are all
    /// listed. `DISTINCT` merges rows and unions their provenance, and a group's
    /// provenance is the union over its rows.
    ///
    /// # Errors
    ///
    /// The errors of [`View::sparql`], and with `provenance`:
    /// `Unsupported("provenance for ASK")`, `("provenance for CONSTRUCT")` and
    /// `("provenance for updates")`, before anything runs. With `query_only`, an
    /// update request is `Unsupported("update in a query-only call")`, also before
    /// anything runs.
    ///
    /// ```
    /// # use tiramemsu::*;
    /// # let dir = tempfile::tempdir().unwrap();
    /// # let db = Db::open(dir.path().join("m.db"), OpenOptions::default())?;
    /// db.now().sparql("INSERT DATA { v:alice v:worksAt v:acme . v:acme v:in v:paris }")?;
    /// let opts = SparqlOptions { provenance: true, ..Default::default() };
    /// let r = db.now().sparql_with("SELECT ?c WHERE { v:alice v:worksAt ?o . ?o v:in ?c }", &opts)?;
    /// let s = r.solutions().unwrap();
    /// let cited = s.provenance(0).unwrap();
    /// assert_eq!(cited.len(), 2); // both statements, ascending
    /// assert!(cited[0] < cited[1]);
    /// // without the option there is no provenance
    /// let plain = db.now().sparql("SELECT ?c WHERE { v:alice v:worksAt ?o . ?o v:in ?c }")?;
    /// assert_eq!(plain.solutions().unwrap().provenance(0), None);
    /// // a recursive path leaves its statements uncited
    /// let r = db.now().sparql_with("SELECT ?c WHERE { v:alice (v:worksAt/v:in)+ ?c }", &opts)?;
    /// assert_eq!(r.solutions().unwrap().provenance_complete(), Some(false));
    /// // query-only text cannot write
    /// let read = SparqlOptions { query_only: true, ..Default::default() };
    /// let e = db.now().sparql_with("INSERT DATA { v:a v:p v:b }", &read);
    /// assert!(matches!(e, Err(Error::Unsupported { .. })));
    /// # Ok::<(), Error>(())
    /// ```
    pub fn sparql_with(&self, text: &str, opts: &SparqlOptions) -> Result<SparqlResult> {
        self.op(|| {
            // a short-lived local, moved once: boxing would only add an allocation
            #[allow(clippy::large_enum_variant)]
            enum Outcome {
                Done(SparqlResult),
                Update(tm_sparql::update::UpdatePlan),
            }
            let outcome = self.with_kv_snapshot(|v| {
                let env = v.sparql_env()?;
                match tm_sparql::prepare(text, &env)? {
                    Prepared::Query(plan) if opts.provenance => {
                        Ok(Outcome::Done(v.run_provenance_with(&plan, &opts.params)?))
                    }
                    Prepared::Query(plan) => {
                        Ok(Outcome::Done(v.run_plan_with(&plan, &opts.params)?))
                    }
                    Prepared::Update(_) if opts.query_only => {
                        Err(Error::unsupported(tm_sparql::error::UPDATE_QUERY_ONLY))
                    }
                    Prepared::Update(_) if opts.provenance => {
                        Err(Error::unsupported(tm_sparql::error::PROVENANCE_UPDATE))
                    }
                    Prepared::Update(plan) => Ok(Outcome::Update(plan)),
                }
            })?;
            match outcome {
                Outcome::Done(r) => Ok(r),
                Outcome::Update(plan) => self.run_update(&plan),
            }
        })
    }

    /// Explains SPARQL query text without running it: how each region is routed
    /// (generated SQL, the native path operator or the native cyclic-join
    /// operator) with the reason in [`RouteNote`](crate::RouteNote), the SQL text,
    /// its parameters and SQLite's `EXPLAIN QUERY PLAN`. Planning lookups run in
    /// one snapshot, as for [`View::explain_ir`].
    ///
    /// # Errors
    ///
    /// The parse and planning errors of [`View::sparql`];
    /// `Unsupported("explain of a SPARQL update")` for an update request.
    ///
    /// ```
    /// # use tiramemsu::*;
    /// # let dir = tempfile::tempdir().unwrap();
    /// # let db = Db::open(dir.path().join("m.db"), OpenOptions::default())?;
    /// db.now().sparql("INSERT DATA { v:a v:knows v:b . v:b v:knows v:c . v:c v:knows v:a }")?;
    /// let ex = db.now().explain_sparql(
    ///     "SELECT * WHERE { ?x v:knows ?y . ?y v:knows ?z . ?z v:knows ?x }",
    /// )?;
    /// // LFTJ is off by default, so the cycle stays in SQL and says why
    /// assert!(ex.regions.iter().any(|r| r.note == RouteNote::CyclicLftjDisabled));
    /// # Ok::<(), Error>(())
    /// ```
    pub fn explain_sparql(&self, text: &str) -> Result<Explain> {
        self.with_kv_snapshot(|v| {
            let env = v.sparql_env()?;
            match tm_sparql::prepare(text, &env)? {
                Prepared::Query(plan) => v.explain_ir(&plan.query, &Params::new()),
                Prepared::Update(_) => Err(Error::unsupported("explain of a SPARQL update")),
            }
        })
    }

    /// Runs a `SELECT` with provenance: the instrumented query and its sibling
    /// lookups in one read, so both see the same state, and under one operation
    /// budget, so the lookups draw on what the main query left.
    #[cfg_attr(not(feature = "cypher"), allow(dead_code))] // saved answers
    pub(crate) fn run_provenance(&self, plan: &QueryPlan) -> Result<SparqlResult> {
        self.run_provenance_with(plan, &Params::new())
    }

    /// [`View::run_provenance`] with execution parameters.
    fn run_provenance_with(&self, plan: &QueryPlan, params: &Params) -> Result<SparqlResult> {
        let p = tm_sparql::provenance::instrument(plan)?;
        let engine = self.engine()?;
        let mode = if self.db().is_some() {
            CacheMode::Shared
        } else {
            CacheMode::Scoped
        };
        let main = engine.prepare(&p.query, params)?;
        let (sol, paths) = tm_exec::path::report::collect(|| {
            self.either(
                |e, _| {
                    let raw = to_solutions(&engine.execute(&mut *e, mode, &main)?)?;
                    p.assemble(raw, &mut |q| {
                        let lookup = engine.prepare(q, &Params::new())?;
                        to_solutions(&engine.execute(&mut *e, mode, &lookup)?)
                    })
                },
                |s, _, _| {
                    let raw = to_solutions(&tm_native::execute(engine, s, mode, &main)?)?;
                    p.assemble(raw, &mut |q| {
                        let lookup = engine.prepare(q, &Params::new())?;
                        to_solutions(&tm_native::execute(engine, s, mode, &lookup)?)
                    })
                },
            )
        });
        let mut sol = sol?;
        sol.path_completeness = paths;
        Ok(SparqlResult::Solutions(sol))
    }

    /// Runs a checked update: the whole request is one transaction on the writer.
    fn run_update(&self, plan: &tm_sparql::update::UpdatePlan) -> Result<SparqlResult> {
        let db = self
            .db()
            .ok_or_else(|| Error::unsupported(tm_sparql::error::UPDATE_NON_CURRENT))?;
        let engine = self.engine()?;
        let report = db.transact(TxOptions::default(), |tx| {
            tm_sparql::update::run(plan, tx, &mut |tx, q| {
                let p = engine.prepare(q, &Params::new())?;
                let r =
                    match tx.read_store(|s| tm_native::execute(engine, s, CacheMode::Scoped, &p)) {
                        Some(r) => r?,
                        None => tx.read_with(|e| engine.execute(e, CacheMode::Scoped, &p))?,
                    };
                to_solutions(&r)
            })
        })?;
        Ok(SparqlResult::Update(report))
    }

    #[cfg_attr(not(feature = "cypher"), allow(dead_code))] // saved answers
    pub(crate) fn run_plan(&self, plan: &QueryPlan) -> Result<SparqlResult> {
        self.run_plan_with(plan, &Params::new())
    }

    /// [`View::run_plan`] with execution parameters; a `SELECT` reports the
    /// completeness of its path searches in [`Solutions::path_completeness`].
    fn run_plan_with(&self, plan: &QueryPlan, params: &Params) -> Result<SparqlResult> {
        let (r, paths) = tm_exec::path::report::collect(|| self.execute_ir(&plan.query, params));
        let mut sol = to_solutions(&r?)?;
        sol.path_completeness = paths;
        Ok(match &plan.form {
            QueryForm::Select => SparqlResult::Solutions(sol),
            QueryForm::Ask => SparqlResult::Boolean(!sol.rows.is_empty()),
            QueryForm::Construct { template } => {
                SparqlResult::Graph(tm_sparql::construct::instantiate(template, &sol)?)
            }
        })
    }
}

use tm_core::mapping::{read_settings, Settings};
