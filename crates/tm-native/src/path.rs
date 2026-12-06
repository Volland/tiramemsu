//! Paths on the native runner: the path engine of `tm-exec` (automaton, search
//! modes, time respect, completeness) reading the graph through the store's
//! permutations instead of SQL, and the path node evaluated per input row as
//! `tm_path` is.

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;

use tm_core::store::ReadStore;
use tm_core::vocab::{RDF, SYS};
use tm_core::{Error, ObjectId, Result, Tag, Value, ViewSpec, Vocab};
use tm_exec::path::automaton::Dir;
use tm_exec::path::engine::{PathRequest, PathSource};
use tm_exec::path::fetch::{Nb, NeighbourFetch};
use tm_exec::path::resolve::{Fetch, RLetter};
use tm_exec::path::row::{virtual_pred_id, HopKind};
use tm_exec::plan::analyze::{Dom, VClass};
use tm_exec::plan::{PGraphs, PPath, PTerm};
use tm_exec::result::RouteNote;
use tm_exec::scan::ResolvedView;
use tm_ir::PathMode;
use tm_store::{Pattern, StmtRow, View};

use crate::exec::{store_view, Exec};
use crate::rel::{Col, Rel};
use crate::value::V;

/// Neighbour cache shared across repeated path searches on one snapshot.
struct FetchCache {
    rv: Option<(View, Rv)>,
    sys: HashMap<i64, bool>,
}

impl FetchCache {
    fn new() -> Self {
        Self {
            rv: None,
            sys: HashMap::new(),
        }
    }
}

enum CacheRef<'a> {
    Owned(FetchCache),
    Borrowed(&'a mut FetchCache),
}

impl CacheRef<'_> {
    fn get_mut(&mut self) -> &mut FetchCache {
        match self {
            CacheRef::Owned(c) => c,
            CacheRef::Borrowed(c) => c,
        }
    }
}

/// [`PathSource`] on a snapshot with caches hoisted across outer rows of a
/// correlated path join (`path::eval`).
struct CachedStorePathSource<'a> {
    store: &'a dyn ReadStore,
    vocab: Option<Vocab>,
    iris: HashMap<String, Option<ObjectId>>,
    views: HashMap<ViewSpec, Option<ResolvedView>>,
    in_graph: Option<Option<i64>>,
    fetch_cache: FetchCache,
}

impl<'a> CachedStorePathSource<'a> {
    fn new(store: &'a dyn ReadStore) -> Self {
        Self {
            store,
            vocab: None,
            iris: HashMap::new(),
            views: HashMap::new(),
            in_graph: None,
            fetch_cache: FetchCache::new(),
        }
    }

    fn in_graph_id(&mut self) -> Result<Option<i64>> {
        if let Some(id) = self.in_graph {
            return Ok(id);
        }
        let id = tm_store::dict::encode(self.store, &Value::iri(tm_core::vocab::SYS_IN_GRAPH))?
            .map(ObjectId::raw);
        self.in_graph = Some(id);
        Ok(id)
    }
}

impl PathSource for CachedStorePathSource<'_> {
    fn vocab(&mut self) -> Result<Vocab> {
        if let Some(v) = &self.vocab {
            return Ok(v.clone());
        }
        let (v, prefixes) = tm_store::read::settings(self.store)?;
        let mut out = Vocab::default();
        if let Some(v) = v {
            out.vocab = v;
        }
        out.prefixes = prefixes;
        self.vocab = Some(out.clone());
        Ok(out)
    }

    fn encode_iri(&mut self, iri: &str) -> Result<Option<ObjectId>> {
        if let Some(&id) = self.iris.get(iri) {
            return Ok(id);
        }
        let id = tm_store::dict::encode(self.store, &Value::iri(iri))?;
        self.iris.insert(iri.to_string(), id);
        Ok(id)
    }

    fn resolve_view(&mut self, spec: ViewSpec) -> Result<Option<ResolvedView>> {
        if let Some(v) = self.views.get(&spec) {
            return Ok(*v);
        }
        let mut src = crate::source::StoreSource(self.store);
        let v = tm_exec::plan::resolve::resolve_with(&mut src, &spec.into())?;
        self.views.insert(spec, v);
        Ok(v)
    }

    fn fetcher<'s>(
        &'s mut self,
        view: ResolvedView,
        _batch: usize,
        graphs: Option<&[ObjectId]>,
    ) -> Result<Box<dyn NeighbourFetch + 's>> {
        let scope = match graphs {
            None => Scope::All,
            Some([]) => Scope::Nothing,
            Some(gs) => match self.in_graph_id()? {
                None => Scope::Nothing,
                Some(ig) => Scope::Graphs {
                    in_graph: ig,
                    ids: gs.iter().map(|g| g.raw()).collect(),
                },
            },
        };
        let store = self.store;
        Ok(Box::new(StoreFetch {
            store,
            view: store_view(&view),
            scope,
            cache: CacheRef::Borrowed(&mut self.fetch_cache),
        }))
    }
}

/// [`PathSource`] on a snapshot.
pub struct StorePathSource<'a>(pub &'a dyn ReadStore);

impl PathSource for StorePathSource<'_> {
    fn vocab(&mut self) -> Result<Vocab> {
        let (v, prefixes) = tm_store::read::settings(self.0)?;
        let mut out = Vocab::default();
        if let Some(v) = v {
            out.vocab = v;
        }
        out.prefixes = prefixes;
        Ok(out)
    }

    fn encode_iri(&mut self, iri: &str) -> Result<Option<ObjectId>> {
        tm_store::dict::encode(self.0, &Value::iri(iri))
    }

    fn resolve_view(&mut self, spec: ViewSpec) -> Result<Option<ResolvedView>> {
        let mut src = crate::source::StoreSource(self.0);
        tm_exec::plan::resolve::resolve_with(&mut src, &spec.into())
    }

    fn fetcher<'s>(
        &'s mut self,
        view: ResolvedView,
        _batch: usize,
        graphs: Option<&[ObjectId]>,
    ) -> Result<Box<dyn NeighbourFetch + 's>> {
        let scope = match graphs {
            None => Scope::All,
            Some([]) => Scope::Nothing,
            Some(gs) => {
                match tm_store::dict::encode(self.0, &Value::iri(tm_core::vocab::SYS_IN_GRAPH))? {
                    None => Scope::Nothing,
                    Some(ig) => Scope::Graphs {
                        in_graph: ig.raw(),
                        ids: gs.iter().map(|g| g.raw()).collect(),
                    },
                }
            }
        };
        Ok(Box::new(StoreFetch {
            store: self.0,
            view: store_view(&view),
            scope,
            cache: CacheRef::Owned(FetchCache::new()),
        }))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Scope {
    All,
    Graphs { in_graph: i64, ids: HashSet<i64> },
    Nothing,
}

struct Rv {
    edge_true: HashSet<i64>,
    edge_false: HashSet<i64>,
    rdf_type: Option<i64>,
}

/// Neighbours read from the permutations (the native [`NeighbourFetch`]).
// @tg: implements:: [[openspec:native-query-execution#Allocation-free probes and single-sort native paths]] {since: "2026-12-05"}
struct StoreFetch<'a> {
    store: &'a dyn ReadStore,
    view: View,
    scope: Scope,
    cache: CacheRef<'a>,
}

impl StoreFetch<'_> {
    fn load_rv(&mut self) -> Result<()> {
        let view = self.view;
        let cache = self.cache.get_mut();
        if cache.rv.as_ref().is_some_and(|(v, _)| *v == view) {
            return Ok(());
        }
        let store = self.store;
        let enc = |iri: &str| tm_store::dict::encode(store, &Value::iri(iri));
        let mut rv = Rv {
            edge_true: HashSet::new(),
            edge_false: HashSet::new(),
            rdf_type: enc(&format!("{RDF}type"))?.map(ObjectId::raw),
        };
        if let Some(p) = enc(tm_core::vocab::SYS_IS_EDGE)? {
            let (yes, no) = (
                ObjectId::from_unsigned(Tag::Bool, 1).raw(),
                ObjectId::from_unsigned(Tag::Bool, 0).raw(),
            );
            for r in view.scan_eid(store, Pattern::new(None, Some(p.raw()), None))? {
                rv.edge_true.remove(&r.s);
                rv.edge_false.remove(&r.s);
                if r.o == yes {
                    rv.edge_true.insert(r.s);
                } else if r.o == no {
                    rv.edge_false.insert(r.s);
                }
            }
        }
        cache.rv = Some((view, rv));
        Ok(())
    }

    fn is_sys(&mut self, p: i64) -> Result<bool> {
        let store = self.store;
        let cache = self.cache.get_mut();
        if let Some(b) = cache.sys.get(&p) {
            return Ok(*b);
        }
        let id = ObjectId::from_raw(p);
        let b = id.tag_bits() == Tag::Iri as u8
            && store
                .term(id.unsigned_payload() as i64)?
                .is_some_and(|t| t.lex.starts_with(SYS));
        cache.sys.insert(p, b);
        Ok(b)
    }

    fn passes(&mut self, p: i64, o: i64) -> Result<bool> {
        let sys = self.is_sys(p)?;
        let (_, rv) = self.cache.get_mut().rv.as_ref().expect("loaded");
        if Some(p) == rv.rdf_type || sys || rv.edge_false.contains(&p) {
            return Ok(false);
        }
        Ok(rv.edge_true.contains(&p) || ObjectId::from_raw(o).tag().is_ok_and(|t| t.is_subject()))
    }

    fn in_scope(&self, eid: i64) -> Result<bool> {
        Ok(match &self.scope {
            Scope::All => true,
            Scope::Nothing => false,
            Scope::Graphs { in_graph, ids } => {
                let mut found = false;
                self.view.scan_each(
                    self.store,
                    Pattern::new(Some(eid), Some(*in_graph), None),
                    &mut |m| {
                        if ids.contains(&m.o) {
                            found = true;
                            Ok(ControlFlow::Break(()))
                        } else {
                            Ok(ControlFlow::Continue(()))
                        }
                    },
                )?;
                found
            }
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn push_nb(
        &mut self,
        letter: &RLetter,
        virt: Option<HopKind>,
        from: i64,
        eid: i64,
        to: i64,
        r: &StmtRow,
        out: &mut HashMap<i64, Vec<Nb>>,
    ) -> Result<()> {
        if !self.in_scope(r.eid)? {
            return Ok(());
        }
        let object = if letter.dir == Dir::Out { to } else { from };
        match &letter.fetch {
            Fetch::Other { excl } => {
                if excl.binary_search(&r.p).is_ok() || !self.passes(r.p, object)? {
                    return Ok(());
                }
            }
            Fetch::Pred { rv: Some(want), .. } => {
                if self.passes(r.p, object)? != *want {
                    return Ok(());
                }
            }
            _ => {}
        }
        let (kind, p) = match virt {
            Some(k) => (k, virtual_pred_id(k).raw()),
            None => (HopKind::Stored, r.p),
        };
        out.entry(from).or_default().push(Nb {
            from,
            eid,
            to,
            p,
            kind,
            dir: letter.dir,
            v_from: r.v_from,
            v_to: r.v_to,
        });
        Ok(())
    }
}

impl NeighbourFetch for StoreFetch<'_> {
    fn fetch(&mut self, letter: &RLetter, nodes: &[i64]) -> Result<HashMap<i64, Vec<Nb>>> {
        let mut out: HashMap<i64, Vec<Nb>> = HashMap::new();
        if matches!(letter.fetch, Fetch::Dead) || self.scope == Scope::Nothing {
            return Ok(out);
        }
        let needs_rv = matches!(
            &letter.fetch,
            Fetch::Other { .. } | Fetch::Pred { rv: Some(_), .. }
        );
        if needs_rv {
            self.load_rv()?;
        }
        let virt = match &letter.fetch {
            Fetch::Virtual(k) => Some(*k),
            _ => None,
        };
        let view = self.view;
        let store = self.store;
        let mut seen: Option<HashSet<i64>> =
            (nodes.len() > 1).then(|| HashSet::with_capacity(nodes.len()));
        for &n in nodes {
            if let Some(s) = &mut seen {
                if !s.insert(n) {
                    continue;
                }
            }
            let keep = match ObjectId::from_raw(n).tag() {
                Err(_) => false,
                Ok(t) => match (&letter.fetch, letter.dir) {
                    (Fetch::Virtual(_), Dir::Out) => t == Tag::Stmt,
                    (_, Dir::Out) => t.is_subject(),
                    _ => true,
                },
            };
            if !keep {
                continue;
            }
            match (&letter.fetch, letter.dir) {
                (Fetch::Dead, _) => {}
                (Fetch::Pred { p, .. }, Dir::Out) => {
                    view.scan_each(
                        store,
                        Pattern::new(Some(n), Some(p.raw()), None),
                        &mut |r| {
                            self.push_nb(letter, virt, r.s, r.eid, r.o, r, &mut out)?;
                            Ok(ControlFlow::Continue(()))
                        },
                    )?;
                }
                (Fetch::Pred { p, .. }, Dir::In) => {
                    view.scan_each(
                        store,
                        Pattern::new(None, Some(p.raw()), Some(n)),
                        &mut |r| {
                            self.push_nb(letter, virt, r.o, r.eid, r.s, r, &mut out)?;
                            Ok(ControlFlow::Continue(()))
                        },
                    )?;
                }
                (Fetch::Other { .. }, Dir::Out) => {
                    view.scan_each(store, Pattern::new(Some(n), None, None), &mut |r| {
                        self.push_nb(letter, virt, r.s, r.eid, r.o, r, &mut out)?;
                        Ok(ControlFlow::Continue(()))
                    })?;
                }
                (Fetch::Other { .. }, Dir::In) => {
                    view.scan_each(store, Pattern::new(None, None, Some(n)), &mut |r| {
                        self.push_nb(letter, virt, r.o, r.eid, r.s, r, &mut out)?;
                        Ok(ControlFlow::Continue(()))
                    })?;
                }
                (Fetch::Virtual(k), Dir::Out) => {
                    if let Some(r) = store.statement(n)? {
                        if view.selects(&r) {
                            let to = match k {
                                HopKind::Subject => r.s,
                                HopKind::Object => r.o,
                                _ => r.p,
                            };
                            self.push_nb(letter, virt, r.eid, r.eid, to, &r, &mut out)?;
                        }
                    }
                }
                (Fetch::Virtual(k), Dir::In) => {
                    let pat = match k {
                        HopKind::Subject => Pattern::new(Some(n), None, None),
                        HopKind::Object => Pattern::new(None, None, Some(n)),
                        _ => Pattern::new(None, Some(n), None),
                    };
                    view.scan_each(store, pat, &mut |r| {
                        self.push_nb(letter, virt, n, r.eid, r.eid, r, &mut out)?;
                        Ok(ControlFlow::Continue(()))
                    })?;
                }
            }
        }
        for v in out.values_mut() {
            v.sort_unstable_by_key(Nb::key);
        }
        Ok(out)
    }
}

/// The graphs of a view that hold at least one selected statement (the graph
/// enumeration of a `GRAPH ?g` path no joined pattern binds).
fn view_graphs(ex: &Exec<'_>, p: &PPath) -> Result<Vec<i64>> {
    let Some(ig) = p.in_graph else {
        return Ok(Vec::new());
    };
    let view = store_view(&p.view);
    let mut out: Vec<i64> = Vec::new();
    for m in view.scan(ex.store, Pattern::new(None, Some(ig.raw()), None))? {
        let m = m?;
        if out.contains(&m.o) {
            continue;
        }
        if ex.store.statement(m.s)?.is_some_and(|e| view.selects(&e)) {
            out.push(m.o);
        }
    }
    out.sort_unstable();
    Ok(out)
}

/// Evaluates a path once per row of `acc`, extending each row with the path's
/// outputs (a dependent join, as the SQL route's correlated `tm_path` call).
pub fn eval(ex: &Exec<'_>, p: &PPath, acc: &Rel) -> Result<Rel> {
    let engine = tm_exec::PathEngine::new(tm_exec::PathOptions {
        max_hops: ex.path_max_hops,
        max_states: ex.path_max_states,
        ..tm_exec::PathOptions::default()
    });
    let start_col = match &p.arg {
        PTerm::Id(_) => None,
        PTerm::Var(v) => Some(acc.idx(v).ok_or_else(|| {
            tm_exec::error::unsupported(
                "a path whose bound endpoint is not bound by a pattern joined with it".to_string(),
            )
        })?),
    };
    let mode: PathMode = p
        .mode
        .parse()
        .map_err(|m: String| Error::invalid_query(format!("tm_path: mode: {m}")))?;
    let (max_hops, default_cap) = match p.max_hops {
        None if mode == PathMode::Trail => (Some(engine.options().max_hops), true),
        None => (None, false),
        Some(n) => (Some(n), false),
    };
    let va = tm_exec::path::view::parse_call_view(&p.view_text)
        .map_err(|m| Error::invalid_query(format!("tm_path: view: {m}")))?;
    let mut out = Rel {
        vars: acc.vars.clone(),
        cols: acc.cols.clone(),
        rows: Vec::new(),
        iso: acc.iso.clone(),
    };
    // the graph column: a joined pattern's, or one call per graph of the view
    let (graph_col, enumerate) = match &p.graphs {
        PGraphs::Var(g) => match acc.idx(g) {
            Some(i) => (Some(i), None),
            None => {
                let i = out.push_col(g, Col::term(false), V::Null);
                out.rows.clear();
                (Some(i), Some(view_graphs(ex, p)?))
            }
        },
        _ => (None, None),
    };
    let other_col = match &p.other {
        PTerm::Var(v) => match out.idx(v) {
            Some(i) => Some((i, true)),
            None => Some((out.push_col(v, Col::term(false), V::Null), false)),
        },
        PTerm::Id(_) => None,
    };
    let arrival_col = p.bind_arrival.as_ref().map(|v| {
        out.push_col(
            v,
            Col {
                dom: Dom::Computed(VClass::Int),
                mm: true,
                null: false,
            },
            V::Null,
        )
    });
    let path_col = p.bind_path.as_ref().map(|v| {
        out.push_col(
            v,
            Col {
                dom: Dom::PathJson {
                    reversed: p.note == RouteNote::PathInverted,
                },
                mm: false,
                null: false,
            },
            V::Null,
        )
    });
    out.rows.clear();
    let end = match &p.other {
        PTerm::Id(id) => Some(*id),
        PTerm::Var(_) => None,
    };
    let with_path = mode != PathMode::Reachability;
    let width = out.vars.len();
    let mut src = CachedStorePathSource::new(ex.store);
    for row in &acc.rows {
        let start = match (&p.arg, start_col) {
            (PTerm::Id(id), _) => Some(*id),
            (_, Some(i)) => row[i].as_i64().map(ObjectId::from_raw),
            _ => None,
        };
        let Some(start) = start else { continue };
        let graph_sets: Vec<(Option<i64>, Option<Vec<ObjectId>>)> =
            match (&p.graphs, graph_col, &enumerate) {
                (PGraphs::Any, _, _) => vec![(None, None)],
                (PGraphs::Ids(ids), _, _) => vec![(None, Some(ids.clone()))],
                (PGraphs::Var(_), Some(_), Some(gs)) => gs
                    .iter()
                    .map(|g| (Some(*g), Some(vec![ObjectId::from_raw(*g)])))
                    .collect(),
                (PGraphs::Var(_), Some(i), None) => match row[i].as_i64() {
                    Some(g) => vec![(None, Some(vec![ObjectId::from_raw(g)]))],
                    None => continue,
                },
                (PGraphs::Var(_), None, _) => vec![(None, None)],
            };
        for (gval, graphs) in graph_sets {
            let req = PathRequest {
                start,
                path: &p.text,
                mode,
                max_hops,
                hop_cap: default_cap || va.hop_cap,
                view: va.spec,
                end,
                graphs,
                time_respecting: va.time_respecting,
            };
            let mut found = Vec::new();
            engine.run_on(&mut src, &req, &mut |r| {
                found.push(r);
                Ok(true)
            })?;
            for r in found {
                let mut o = row.clone();
                o.resize(width, V::Null);
                if let (Some(g), Some(i)) = (gval, graph_col) {
                    o[i] = V::Integer(g);
                }
                if let Some((i, bound)) = other_col {
                    if bound {
                        if o[i].as_i64() != Some(r.end.raw()) {
                            continue;
                        }
                    } else {
                        o[i] = V::Integer(r.end.raw());
                    }
                }
                if let Some(i) = arrival_col {
                    o[i] = r.arrival.map_or(V::Null, V::Integer);
                }
                if let Some(i) = path_col {
                    o[i] = match (&r.path, with_path) {
                        (Some(path), true) => V::Text(path.to_json()),
                        _ => V::Null,
                    };
                }
                out.rows.push(o);
            }
        }
    }
    ex.note_with(|| format!("path {} ({:?}, {} rows)", p.text, mode, out.rows.len()));
    Ok(out)
}
