#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod datalog;
pub mod decode;
pub mod error;
pub mod exec;
pub mod host;
pub mod lftj;
pub mod native;
pub mod path;
pub mod plan;
pub mod recall;
pub mod result;
pub mod scan;
pub(crate) mod sealed_query;
pub mod sqlgen;
pub mod text;
pub mod udf;
pub mod udf_fn;
pub mod vector;
pub mod virtual_pred;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use tm_core::{Executor, Result};
use tm_ir::validate::{output_vars, validate};
use tm_ir::{IrQuery, Params};

pub use decode::{CacheMode, TermCache};
pub use exec::{ExecContext, Prepared};
pub use lftj::LftjOperator;
pub use native::{LftjConfig, NativeKind, NativeOperator, OperatorRegistry, PlannerOptions};
pub use path::{
    Hop, Path, PathEngine, PathOperator, PathOptions, PathRequest, PathRow, TimeRespecting,
};
pub use result::{ExecStats, Explain, QueryResult, RegionInfo, RegionKind, ResultValue, RouteNote};

type Hook = Arc<dyn Fn() + Send + Sync>;

/// The default [`QueryEngine::parallel_threshold`]: input rows of a join step.
pub const DEFAULT_PARALLEL_THRESHOLD: usize = 4096;

type PatternKey = (Option<i64>, Option<i64>, Option<i64>);

/// Cached bounded cardinality probes for SQLite BGP ordering under `Now + Unfiltered`,
/// invalidated whenever `meta.last_t` advances.
#[derive(Debug, Default)]
pub(crate) struct CardCache {
    last_t: i64,
    counts: HashMap<PatternKey, u64>,
}

impl CardCache {
    pub(crate) fn get(
        &self,
        last_t: i64,
        key: (Option<i64>, Option<i64>, Option<i64>),
    ) -> Option<u64> {
        if self.last_t == last_t {
            self.counts.get(&key).copied()
        } else {
            None
        }
    }

    pub(crate) fn put(
        &mut self,
        last_t: i64,
        key: (Option<i64>, Option<i64>, Option<i64>),
        val: u64,
    ) {
        if self.last_t != last_t {
            self.counts.clear();
            self.last_t = last_t;
        }
        if self.counts.len() >= 4096 {
            self.counts.clear();
        }
        self.counts.insert(key, val);
    }
}

/// Cached `pred_multi` predicate set keyed by `meta.multi_version`.
#[derive(Debug)]
pub(crate) struct PredMultiCache {
    version: i64,
    set: HashSet<i64>,
}

impl Default for PredMultiCache {
    fn default() -> Self {
        PredMultiCache {
            version: -1,
            set: HashSet::new(),
        }
    }
}

impl PredMultiCache {
    pub(crate) fn contains(&self, version: i64, p: i64) -> Option<bool> {
        (self.version == version).then(|| self.set.contains(&p))
    }

    pub(crate) fn replace(&mut self, version: i64, set: HashSet<i64>) {
        self.version = version;
        self.set = set;
    }
}

/// The query engine of one database: native operators, planner options and the
/// shared term cache.
///
/// One engine serves every connection of a database. The usual flow is
/// [`install`](QueryEngine::install) once per connection, then
/// [`prepare`](QueryEngine::prepare) a query (pure, no I/O) and
/// [`execute`](QueryEngine::execute) or [`explain`](QueryEngine::explain) it on
/// a connection inside a read transaction. The `tiramemsu` facade does all of
/// this for you.
///
/// # Example
///
/// ```
/// use tm_exec::{OperatorRegistry, PlannerOptions, QueryEngine};
/// use tm_ir::{builder::IrBuilder, Params};
///
/// let engine = QueryEngine::new(PlannerOptions::default(), OperatorRegistry::new(), 1024);
/// let b = IrBuilder::sparql();
/// let p = engine.prepare(&b.query(b.triple("?s", "v:p", "?o")), &Params::new())?;
/// assert_eq!(p.columns().len(), 2);
/// // A `$name` that was not supplied is rejected before any SQL exists.
/// let q = b.query(b.triple("?s", "v:p", "$missing"));
/// assert!(engine.prepare(&q, &Params::new()).is_err());
/// # Ok::<(), tm_core::Error>(())
/// ```
pub struct QueryEngine {
    registry: OperatorRegistry,
    options: PlannerOptions,
    cache: TermCache,
    encode_cache: decode::EncodeCache,
    pred_multi_cache: RwLock<PredMultiCache>,
    card_cache: RwLock<CardCache>,
    has_hook: AtomicBool,
    hook: Mutex<Option<Hook>>,
    parallel_threshold: usize,
    datalog: Option<Arc<dyn datalog::DatalogProvider>>,
    elpi: Option<Arc<dyn datalog::DatalogProvider>>,
    seal_keys: Arc<tm_core::seal::SealKeys>,
}

impl std::fmt::Debug for QueryEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueryEngine")
            .field("registry", &self.registry)
            .field("options", &self.options)
            .finish()
    }
}

impl QueryEngine {
    /// An engine with these operators, options and term-cache capacity.
    pub fn new(
        options: PlannerOptions,
        registry: OperatorRegistry,
        term_cache_capacity: usize,
    ) -> QueryEngine {
        QueryEngine {
            registry,
            options,
            cache: TermCache::new(term_cache_capacity),
            encode_cache: decode::EncodeCache::new(term_cache_capacity),
            pred_multi_cache: RwLock::new(PredMultiCache::default()),
            card_cache: RwLock::new(CardCache::default()),
            has_hook: AtomicBool::new(false),
            hook: Mutex::new(None),
            parallel_threshold: DEFAULT_PARALLEL_THRESHOLD,
            datalog: None,
            elpi: None,
            seal_keys: Arc::new(tm_core::seal::SealKeys::new()),
        }
    }

    /// This engine with the database's key manager, so results unseal sealed values
    /// (`lat.md/time-model#Erasure`).
    #[must_use]
    pub fn with_seal_keys(mut self, keys: Arc<tm_core::seal::SealKeys>) -> QueryEngine {
        self.seal_keys = keys;
        self
    }

    /// The key manager results are unsealed with.
    pub fn seal_keys(&self) -> &Arc<tm_core::seal::SealKeys> {
        &self.seal_keys
    }

    /// This engine with a Datalog provider: the `tm_datalog` calls of both routes
    /// run goals through it (`lat.md/query#Datalog Calls`). Without one a goal
    /// call fails with `Unsupported`.
    #[must_use]
    pub fn with_datalog_provider(mut self, p: Arc<dyn datalog::DatalogProvider>) -> QueryEngine {
        self.datalog = Some(p);
        self
    }

    /// The registered Datalog provider, if any.
    pub fn datalog_provider(&self) -> Option<&Arc<dyn datalog::DatalogProvider>> {
        self.datalog.as_ref()
    }

    /// This engine with an ELPI provider: goal calls whose language is ELPI
    /// (`SERVICE <urn:tiramemsu:elpi:query>`, `CALL tiramemsu.elpi.query`) run
    /// through it. Without one such a call fails with `Unsupported`.
    #[must_use]
    pub fn with_elpi_provider(mut self, p: Arc<dyn datalog::DatalogProvider>) -> QueryEngine {
        self.elpi = Some(p);
        self
    }

    /// The goal-call providers of both languages.
    pub fn goal_providers(&self) -> datalog::GoalProviders {
        datalog::GoalProviders {
            datalog: self.datalog.clone(),
            elpi: self.elpi.clone(),
        }
    }

    /// This engine with another parallel threshold: the input rows above which
    /// the native runner (over the storage traits) splits a join step into
    /// morsels run on several threads; `0` disables parallelism. The SQL route
    /// ignores it.
    #[must_use]
    pub fn with_parallel_threshold(mut self, rows: usize) -> QueryEngine {
        self.parallel_threshold = rows;
        self
    }

    /// The parallel threshold (see [`QueryEngine::with_parallel_threshold`]).
    pub fn parallel_threshold(&self) -> usize {
        self.parallel_threshold
    }

    /// Checks the host capabilities of a connection and registers the SQL helper
    /// functions and native operators on it. Call it once per connection, before
    /// running queries on it.
    ///
    /// # Errors
    ///
    /// `MissingCapability` if the host lacks `functions` or `vtab`.
    pub fn install(&self, exec: &mut dyn Executor) -> Result<()> {
        host::install(exec, &self.registry, self.goal_providers())
    }

    /// Validates `q`, binds `params` and checks routing, without any I/O.
    ///
    /// # Errors
    ///
    /// `InvalidQuery` for structurally invalid IR or a missing parameter, and
    /// `Unsupported` for a path pattern when no path operator is registered.
    pub fn prepare(&self, q: &IrQuery, params: &Params) -> Result<Prepared> {
        validate(q)?;
        let query = plan::bind::bind(q, params)?;
        plan::route::precheck(&query, &self.registry)?;
        // graph joins add internal variables to the plan, never to the result
        let columns = output_vars(&q.root);
        Ok(Prepared { query, columns })
    }

    /// Runs a prepared query on `exec`.
    ///
    /// Call it inside a read transaction so planning, the statement and
    /// decoding share one snapshot. Use [`CacheMode::Shared`] on a reader and
    /// [`CacheMode::Scoped`] on the writer inside a speculation.
    pub fn execute(
        &self,
        exec: &mut dyn Executor,
        cache: CacheMode,
        p: &Prepared,
    ) -> Result<QueryResult> {
        exec::run(self, ExecContext { exec, cache }, p)
    }

    /// Explains a prepared query on `exec` without running it: routing, SQL
    /// text, bound parameters and `EXPLAIN QUERY PLAN`. Use it to check that a
    /// query uses the index you expect.
    pub fn explain(&self, exec: &mut dyn Executor, p: &Prepared) -> Result<Explain> {
        exec::explain(self, exec, p)
    }

    /// The shared term cache.
    pub fn term_cache(&self) -> &TermCache {
        &self.cache
    }

    /// Looks up a positive committed encoding in the sharded cache.
    pub fn cached_encode(&self, key: &tm_core::term::TermKey) -> Option<tm_core::ObjectId> {
        self.encode_cache.get(key)
    }

    /// Stores a positive committed encoding in the sharded cache.
    pub fn put_cached_encode(&self, key: tm_core::term::TermKey, id: tm_core::ObjectId) {
        self.encode_cache.put(key, id);
    }

    /// Looks up whether `p` is in `pred_multi` when the cached version matches `version`.
    pub fn cached_pred_multi(&self, version: i64, p: i64) -> Option<bool> {
        self.pred_multi_cache
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(version, p)
    }

    /// Replaces the cached `pred_multi` set for `version`.
    pub fn put_cached_pred_multi(&self, version: i64, set: HashSet<i64>) {
        self.pred_multi_cache
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .replace(version, set);
    }

    pub(crate) fn card_cache(&self) -> &RwLock<CardCache> {
        &self.card_cache
    }

    /// The registered native operators.
    pub fn registry(&self) -> &OperatorRegistry {
        &self.registry
    }

    /// The path engine, when the registered path operator has one.
    pub fn path_engine(&self) -> Option<&Arc<PathEngine>> {
        self.registry.path().and_then(|o| o.engine())
    }

    /// The planner options.
    pub fn options(&self) -> &PlannerOptions {
        &self.options
    }

    /// Test hook run after planning and before the SQL statement (snapshot tests).
    #[doc(hidden)]
    pub fn set_test_hook(&self, f: Option<Arc<dyn Fn() + Send + Sync>>) {
        let present = f.is_some();
        *self.hook.lock().unwrap_or_else(|p| p.into_inner()) = f;
        self.has_hook.store(present, Ordering::Release);
    }

    /// Runs the test hook, if one is set (also called by other runners).
    #[doc(hidden)]
    pub fn run_hook(&self) {
        if !self.has_hook.load(Ordering::Acquire) {
            return;
        }
        let h = self.hook.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(h) = h {
            h();
        }
    }
}
