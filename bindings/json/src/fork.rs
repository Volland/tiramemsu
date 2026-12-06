//! Forks on the bridge (OpenSpec change `add-memory-fork`): the reads `identity`,
//! `forks` and `forkStatus`, and the operations `fork` and `discardFork`.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value as J};
use tiramemsu::{
    CopyMethod, CopyMode, Db, DerivedMode, DiscardOptions, Eid, ForkEntry, ForkOptions, ForkState,
    MergeBackOptions, MergeBackReport, MergeFilter, MergePolicy, MergeRequest, OnConflict,
    OpenOptions, RebaseOptions, RebaseReport, TagBefore, UndoMergeReport,
};

use crate::checkpoint::tx_ref;
use crate::value::value_to_json;
use crate::{arg, Res};

fn string(args: &J, key: &str) -> Res<Option<String>> {
    match args.get(key) {
        None | Some(J::Null) => Ok(None),
        Some(J::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(arg(format!("`{key}` must be a string"))),
    }
}

fn required(args: &J, key: &str) -> Res<String> {
    string(args, key)?.ok_or_else(|| arg(format!("`{key}` is required")))
}

fn millis(args: &J, key: &str) -> Res<Option<Duration>> {
    match args.get(key) {
        None | Some(J::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(|n| Some(Duration::from_millis(n)))
            .ok_or_else(|| arg(format!("`{key}` must be a non-negative integer"))),
    }
}

fn flag(args: &J, key: &str) -> Res<bool> {
    match args.get(key) {
        None | Some(J::Null) => Ok(false),
        Some(J::Bool(b)) => Ok(*b),
        Some(_) => Err(arg(format!("`{key}` must be a boolean"))),
    }
}

fn state_name(s: ForkState) -> &'static str {
    match s {
        ForkState::Active => "active",
        ForkState::Pending => "pending",
        ForkState::Merged => "merged",
        ForkState::Rebased => "rebased",
        ForkState::Expired => "expired",
        ForkState::Discarded => "discarded",
    }
}

fn entry_json(f: &ForkEntry) -> J {
    json!({
        "uuid": f.uuid,
        "label": f.label,
        "recordedIn": f.recorded_in,
        "at": f.at,
        "expires": f.expires,
        "mergedBack": f.merged_back,
        "discardedAt": f.discarded_at,
        "rebasedInto": f.rebased_into,
        "rebasedT": f.rebased_t,
        "rebasedAt": f.rebased_at,
        "state": state_name(f.state),
    })
}

/// Runs one fork operation.
pub fn run(db: &Db, op: &str, args: &J) -> Res<J> {
    match op {
        "identity" => {
            let i = db.identity()?;
            Ok(json!({
                "uuid": i.uuid,
                "createdInstant": i.created_instant,
                "parent": i.parent.map(|p| json!({
                    "uuid": p.uuid,
                    "forkT": p.fork_t,
                    "baseT": p.base_t,
                    "hwStmt": p.hw_stmt,
                    "hwNode": p.hw_node,
                    "hwBnode": p.hw_bnode,
                })),
            }))
        }
        "forks" => Ok(J::Array(db.forks()?.iter().map(entry_json).collect())),
        "forkStatus" => {
            let child = Db::open(required(args, "path")?, OpenOptions::default())?;
            let s = db.fork_status(&child)?;
            Ok(json!({
                "ahead": s.ahead,
                "behind": s.behind,
                "declined": s.declined,
                "stranded": s.stranded,
            }))
        }
        "previewMergeBack" => {
            let child = Db::open(required(args, "path")?, OpenOptions::default())?;
            let opts = parse_merge_opts(args)?;
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let rep = db.preview_merge_back(&child, &opts)?;
            Ok(merge_report_json(&rep, limit))
        }
        "mergeBack" => {
            let child = Db::open(required(args, "path")?, OpenOptions::default())?;
            let opts = parse_merge_opts(args)?;
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let rep = db.merge_back(&child, &opts)?;
            Ok(merge_report_json(&rep, limit))
        }
        "mergeBackIfClean" => {
            let child = Db::open(required(args, "path")?, OpenOptions::default())?;
            let policy = parse_policy(args.get("policy"))?;
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let rep = db.merge_back_if_clean(&child, &policy)?;
            Ok(merge_report_json(&rep, limit))
        }
        "requestMergeBack" => {
            let child = Db::open(required(args, "path")?, OpenOptions::default())?;
            let note = string(args, "note")?;
            let opts = parse_merge_opts(args)?;
            let req = db.request_merge_back_with_opts(&child, note.as_deref(), &opts)?;
            Ok(merge_request_json(&req))
        }
        "mergeRequests" => {
            let list = db.merge_requests()?;
            Ok(J::Array(list.iter().map(merge_request_json).collect()))
        }
        "declineMergeBack" => {
            let uuid = required(args, "fork")?;
            let reason = required(args, "reason")?;
            db.decline_merge_back(&uuid, &reason)?;
            Ok(J::Null)
        }
        "mergeSource" => {
            let eid_n = args
                .get("eid")
                .and_then(|v| v.as_u64())
                .ok_or_else(|| arg("`eid` must be a non-negative integer"))?;
            let rows = db.now().merge_source(Eid::new(eid_n))?;
            Ok(J::Array(
                rows.iter()
                    .map(|r| {
                        json!({
                            "eid": Eid::from_oid(tiramemsu::ObjectId::from_raw(r.eid)).map(|e| e.n()),
                            "mergeT": r.merge_t,
                            "op": r.op.as_str(),
                            "fork": r.fork,
                            "childEid": Eid::from_oid(tiramemsu::ObjectId::from_raw(r.child_eid)).map(|e| e.n()),
                            "childT": r.child_t,
                            "childInstant": r.child_instant,
                        })
                    })
                    .collect(),
            ))
        }
        "resolveMerged" => {
            let fork = required(args, "fork")?;
            let iri = required(args, "iri")?;
            let resolved = db.now().resolve_merged(&fork, &iri)?;
            match resolved {
                Some(id) => Ok(json!({
                    "id": id.raw(),
                    "iri": tiramemsu::codec::skolem_iri(id),
                })),
                None => Ok(J::Null),
            }
        }
        "resolveRebased" => {
            let fork = required(args, "fork")?;
            let iri = required(args, "iri")?;
            let resolved = db.now().resolve_rebased(&fork, &iri)?;
            match resolved {
                Some(id) => Ok(json!({
                    "id": id.raw(),
                    "iri": tiramemsu::codec::skolem_iri(id),
                })),
                None => Ok(J::Null),
            }
        }
        "previewRebase" => {
            let old = Db::open(required(args, "oldPath")?, OpenOptions::default())?;
            let opts = parse_rebase_opts(args)?;
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let rep = db.preview_rebase(&old, &opts)?;
            Ok(rebase_report_json(&rep, limit))
        }
        "rebase" => {
            let old = Db::open(required(args, "oldPath")?, OpenOptions::default())?;
            let dst = required(args, "dst")?;
            let opts = parse_rebase_opts(args)?;
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let rep = db.rebase(&old, &dst, &opts)?;
            Ok(rebase_report_json(&rep, limit))
        }
        "previewUndoMergeBack" => {
            let fork = required(args, "fork")?;
            let merge_t = args
                .get("mergeT")
                .and_then(|v| v.as_u64())
                .ok_or_else(|| arg("`mergeT` must be a positive integer"))?;
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let rep = db.preview_undo_merge_back(&fork, merge_t)?;
            Ok(undo_report_json(&rep, limit))
        }
        "undoMergeBack" => {
            let fork = required(args, "fork")?;
            let merge_t = args
                .get("mergeT")
                .and_then(|v| v.as_u64())
                .ok_or_else(|| arg("`mergeT` must be a positive integer"))?;
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let rep = db.undo_merge_back(&fork, merge_t)?;
            Ok(undo_report_json(&rep, limit))
        }
        "fork" => {
            let mut o = ForkOptions {
                label: string(args, "label")?,
                expires_in: millis(args, "expiresInMs")?,
                ..ForkOptions::default()
            };
            if !matches!(args.get("at"), None | Some(J::Null)) {
                o.at = Some(tx_ref(args, "at")?);
            }
            if let Some(t) = millis(args, "timeoutMs")? {
                o.timeout = t;
            }
            o.copy = match string(args, "copy")?.as_deref() {
                None | Some("auto") => CopyMode::Auto,
                Some("clone") => CopyMode::Clone,
                Some("full") => CopyMode::Full,
                Some(other) => return Err(arg(format!("unknown copy mode {other:?}"))),
            };
            let i = db.fork(required(args, "path")?, &o)?;
            Ok(json!({
                "uuid": i.uuid,
                "path": i.path.display().to_string(),
                "forkT": i.fork_t,
                "baseT": i.base_t,
                "recordedIn": i.recorded_in,
                "copyMethod": match i.copy_method {
                    CopyMethod::Clone => "clone",
                    CopyMethod::Full => "full",
                },
            }))
        }
        "discardFork" => {
            let uuid = required(args, "uuid")?;
            db.discard_fork(
                &uuid,
                &DiscardOptions {
                    delete_file: flag(args, "deleteFile")?,
                    path: string(args, "path")?.map(PathBuf::from),
                    force: flag(args, "force")?,
                },
            )?;
            Ok(J::Null)
        }
        other => Err(arg(format!("unknown operation {other:?}"))),
    }
}

fn str_array(args: &J, key: &str) -> Res<Vec<String>> {
    match args.get(key) {
        None | Some(J::Null) => Ok(Vec::new()),
        Some(J::Array(a)) => a
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| arg(format!("`{key}` entries must be strings")))
            })
            .collect(),
        Some(_) => Err(arg(format!("`{key}` must be an array of strings"))),
    }
}

fn parse_policy(v: Option<&J>) -> Res<MergePolicy> {
    let Some(j) = v.filter(|j| !j.is_null()) else {
        return Ok(MergePolicy::default());
    };
    let mut p = MergePolicy::default();
    if let Some(b) = j.get("autoApply").and_then(|x| x.as_bool()) {
        p.auto_apply = b;
    }
    p.scope_graphs = str_array(j, "scopeGraphs")?;
    p.scope_predicates = str_array(j, "scopePredicates")?;
    if let Some(n) = j.get("maxChanges").and_then(|x| x.as_u64()) {
        p.max_changes = n as usize;
    }
    if let Some(n) = j.get("maxBehind").and_then(|x| x.as_u64()) {
        p.max_behind = Some(n);
    }
    if let Some(n) = j.get("maxCorrections").and_then(|x| x.as_u64()) {
        p.max_corrections = n as usize;
    }
    Ok(p)
}

fn parse_merge_opts(args: &J) -> Res<MergeBackOptions> {
    let mut o = MergeBackOptions::default();
    if let Some(s) = string(args, "onConflict")? {
        o.on_conflict =
            OnConflict::parse(&s).ok_or_else(|| arg(format!("unknown onConflict {s:?}")))?;
    }
    if let Some(s) = string(args, "derived")? {
        o.derived =
            DerivedMode::parse(&s).ok_or_else(|| arg(format!("unknown derived mode {s:?}")))?;
    }
    match args.get("tagBefore") {
        None => {}
        Some(J::Null) | Some(J::Bool(false)) => o.tag_before = TagBefore::None,
        Some(J::Bool(true)) => o.tag_before = TagBefore::Auto,
        Some(J::String(name)) => o.tag_before = TagBefore::Named(name.clone()),
        Some(_) => return Err(arg("`tagBefore` must be a string, boolean, or null")),
    }
    if let Some(t) = args.get("through").and_then(|v| v.as_u64()) {
        o.through = Some(t);
    }
    o.expect = string(args, "expect")?;
    o.allow_expired = flag(args, "allowExpired")?;
    if let Some(f) = args.get("filter").filter(|v| !v.is_null()) {
        let filter = MergeFilter {
            graphs: str_array(f, "graphs")?,
            predicates: str_array(f, "predicates")?,
        };
        if !filter.is_empty() {
            o.filter = Some(filter);
        }
    }
    if let Some(pol) = args.get("policy").filter(|v| !v.is_null()) {
        o.policy = Some(parse_policy(Some(pol))?);
    }
    Ok(o)
}

fn take_slice<T>(xs: &[T], limit: Option<usize>) -> &[T] {
    match limit {
        Some(n) => &xs[..xs.len().min(n)],
        None => xs,
    }
}

/// Renders a [`MergeBackReport`] as JSON, optionally bounding list lengths to
/// `limit` while preserving exact totals and per-predicate / per-graph counts (B13).
pub fn merge_report_json(rep: &MergeBackReport, limit: Option<usize>) -> J {
    let stmt_j = |m: &tiramemsu::MergedStatement| {
        json!({
            "childEid": m.child_eid.n(),
            "parentEid": m.parent_eid.n(),
            "s": value_to_json(&m.s),
            "p": m.p,
            "o": value_to_json(&m.o),
            "validFrom": m.valid.from,
            "validTo": m.valid.to,
        })
    };
    let ret_j = |r: &tiramemsu::RetractedStatement| {
        json!({
            "eid": r.eid.n(),
            "kind": format!("{:?}", r.kind).to_lowercase(),
            "s": value_to_json(&r.s),
            "p": r.p,
            "o": value_to_json(&r.o),
        })
    };
    let conf_j = |c: &tiramemsu::MergeConflict| {
        json!({
            "kind": c.kind.as_str(),
            "predicate": c.predicate,
            "subject": c.subject.as_ref().map(value_to_json),
            "parentEids": c.parent_eids.iter().map(|e| e.n()).collect::<Vec<_>>(),
            "childEid": c.child_eid.n(),
            "mappedEid": c.mapped_eid.map(|e| e.n()),
            "inheritedEid": c.inherited_eid.map(|e| e.n()),
            "resolved": c.resolved,
        })
    };
    json!({
        "fork": rep.fork,
        "from": rep.from,
        "through": rep.through,
        "mergeT": rep.merge_t,
        "tag": rep.tag,
        "inserted": take_slice(&rep.inserted, limit).iter().map(stmt_j).collect::<Vec<_>>(),
        "insertedTotal": rep.inserted.len(),
        "existing": take_slice(&rep.existing, limit).iter().map(stmt_j).collect::<Vec<_>>(),
        "existingTotal": rep.existing.len(),
        "retracted": take_slice(&rep.retracted, limit).iter().map(ret_j).collect::<Vec<_>>(),
        "retractedTotal": rep.retracted.len(),
        "alreadyRetracted": take_slice(&rep.already_retracted, limit).iter().map(|e| e.n()).collect::<Vec<_>>(),
        "alreadyRetractedTotal": rep.already_retracted.len(),
        "cascaded": take_slice(&rep.cascaded, limit).iter().map(|e| e.n()).collect::<Vec<_>>(),
        "cascadedTotal": rep.cascaded.len(),
        "layersLost": take_slice(&rep.layers_lost, limit).iter().map(|e| e.n()).collect::<Vec<_>>(),
        "layersLostTotal": rep.layers_lost.len(),
        "lateArrivals": take_slice(&rep.late_arrivals, limit).iter().map(stmt_j).collect::<Vec<_>>(),
        "lateArrivalsTotal": rep.late_arrivals.len(),
        "conflicts": take_slice(&rep.conflicts, limit).iter().map(conf_j).collect::<Vec<_>>(),
        "conflictsTotal": rep.conflicts.len(),
        "failures": take_slice(&rep.failures, limit),
        "failuresTotal": rep.failures.len(),
        "skipped": {
            "tags": rep.skipped.tags,
            "txMetadata": rep.skipped.tx_metadata,
            "derivations": rep.skipped.derivations,
            "lineage": rep.skipped.lineage,
        },
        "unembedded": take_slice(&rep.unembedded, limit)
            .iter()
            .map(|(e, m)| json!({ "eid": e.n(), "model": m }))
            .collect::<Vec<_>>(),
        "unembeddedTotal": rep.unembedded.len(),
        "digest": rep.digest,
        "reviewReasons": rep.review_reasons.iter().map(|r| json!({
            "kind": r.kind.as_str(),
            "count": r.count,
        })).collect::<Vec<_>>(),
        "clean": rep.clean,
        "applied": rep.applied,
        "needsReview": rep.needs_review,
        "approval": rep.approval,
        "byPredicate": rep.by_predicate,
        "byGraph": rep.by_graph,
    })
}

/// Renders a [`MergeRequest`] as JSON.
pub fn merge_request_json(req: &MergeRequest) -> J {
    json!({
        "fork": req.fork,
        "label": req.label,
        "digest": req.digest,
        "through": req.through,
        "note": req.note,
        "reviewReasons": req.review_reasons.iter().map(|r| json!({
            "kind": r.kind.as_str(),
            "count": r.count,
        })).collect::<Vec<_>>(),
        "requestedIn": req.requested_in,
        "requestedAt": req.requested_at,
        "stale": req.stale,
    })
}

/// Renders an [`UndoMergeReport`] as JSON, optionally bounded by `limit`.
pub fn undo_report_json(rep: &UndoMergeReport, limit: Option<usize>) -> J {
    json!({
        "fork": rep.fork,
        "mergeT": rep.merge_t,
        "undoT": rep.undo_t,
        "retracted": take_slice(&rep.retracted, limit).iter().map(|e| e.n()).collect::<Vec<_>>(),
        "retractedTotal": rep.retracted.len(),
        "cascaded": take_slice(&rep.cascaded, limit).iter().map(|e| e.n()).collect::<Vec<_>>(),
        "cascadedTotal": rep.cascaded.len(),
        "restored": take_slice(&rep.restored, limit)
            .iter()
            .map(|(orig, new)| json!({ "originalEid": orig.n(), "restoredEid": new.n() }))
            .collect::<Vec<_>>(),
        "restoredTotal": rep.restored.len(),
        "notRestored": take_slice(&rep.not_restored, limit)
            .iter()
            .map(|(orig, reason)| json!({ "originalEid": orig.n(), "reason": reason }))
            .collect::<Vec<_>>(),
        "notRestoredTotal": rep.not_restored.len(),
    })
}

fn parse_rebase_opts(args: &J) -> Res<RebaseOptions> {
    let mut o = RebaseOptions::default();
    if let Some(s) = string(args, "onConflict")? {
        o.on_conflict =
            OnConflict::parse(&s).ok_or_else(|| arg(format!("unknown onConflict {s:?}")))?;
    }
    if let Some(s) = string(args, "derived")? {
        o.derived =
            DerivedMode::parse(&s).ok_or_else(|| arg(format!("unknown derived mode {s:?}")))?;
    }
    o.copy = match string(args, "copy")?.as_deref() {
        None | Some("auto") => CopyMode::Auto,
        Some("clone") => CopyMode::Clone,
        Some("full") => CopyMode::Full,
        Some(other) => return Err(arg(format!("unknown copy mode {other:?}"))),
    };
    if let Some(t) = millis(args, "timeoutMs")? {
        o.timeout = t;
    }
    o.allow_expired = flag(args, "allowExpired")?;
    o.label = string(args, "label")?;
    Ok(o)
}

/// Renders a [`RebaseReport`] as JSON, optionally bounding list lengths to `limit`.
pub fn rebase_report_json(rep: &RebaseReport, limit: Option<usize>) -> J {
    let stmt_j = |m: &tiramemsu::MergedStatement| {
        json!({
            "oldEid": m.child_eid.n(),
            "newEid": m.parent_eid.n(),
            "s": value_to_json(&m.s),
            "p": m.p,
            "o": value_to_json(&m.o),
            "validFrom": m.valid.from,
            "validTo": m.valid.to,
        })
    };
    let ret_j = |r: &tiramemsu::RetractedStatement| {
        json!({
            "eid": r.eid.n(),
            "kind": format!("{:?}", r.kind).to_lowercase(),
            "s": value_to_json(&r.s),
            "p": r.p,
            "o": value_to_json(&r.o),
        })
    };
    let conf_j = |c: &tiramemsu::MergeConflict| {
        json!({
            "kind": c.kind.as_str(),
            "predicate": c.predicate,
            "subject": c.subject.as_ref().map(value_to_json),
            "parentEids": c.parent_eids.iter().map(|e| e.n()).collect::<Vec<_>>(),
            "childEid": c.child_eid.n(),
            "mappedEid": c.mapped_eid.map(|e| e.n()),
            "inheritedEid": c.inherited_eid.map(|e| e.n()),
            "resolved": c.resolved,
        })
    };
    let map_j = |r: &tiramemsu::RebaseMapRow| {
        json!({
            "fork": r.fork,
            "kind": format!("{:?}", r.kind).to_lowercase(),
            "oldId": r.old_id,
            "newId": r.new_id,
            "oldIri": tiramemsu::codec::skolem_iri(tiramemsu::ObjectId::from_raw(r.old_id)),
            "newIri": tiramemsu::codec::skolem_iri(tiramemsu::ObjectId::from_raw(r.new_id)),
        })
    };
    json!({
        "oldFork": rep.old_fork,
        "newFork": if rep.new_fork.is_empty() { J::Null } else { json!(rep.new_fork) },
        "path": rep.path.as_ref().map(|p| p.display().to_string()),
        "forkT": rep.fork_t,
        "oldThrough": rep.old_through,
        "copyMethod": match rep.copy_method {
            CopyMethod::Clone => "clone",
            CopyMethod::Full => "full",
        },
        "applied": rep.applied,
        "inserted": take_slice(&rep.inserted, limit).iter().map(stmt_j).collect::<Vec<_>>(),
        "insertedTotal": rep.inserted.len(),
        "existing": take_slice(&rep.existing, limit).iter().map(stmt_j).collect::<Vec<_>>(),
        "existingTotal": rep.existing.len(),
        "retracted": take_slice(&rep.retracted, limit).iter().map(ret_j).collect::<Vec<_>>(),
        "retractedTotal": rep.retracted.len(),
        "alreadyRetracted": take_slice(&rep.already_retracted, limit).iter().map(|e| e.n()).collect::<Vec<_>>(),
        "alreadyRetractedTotal": rep.already_retracted.len(),
        "cascaded": take_slice(&rep.cascaded, limit).iter().map(|e| e.n()).collect::<Vec<_>>(),
        "cascadedTotal": rep.cascaded.len(),
        "layersLost": take_slice(&rep.layers_lost, limit).iter().map(|e| e.n()).collect::<Vec<_>>(),
        "layersLostTotal": rep.layers_lost.len(),
        "lateArrivals": take_slice(&rep.late_arrivals, limit).iter().map(stmt_j).collect::<Vec<_>>(),
        "lateArrivalsTotal": rep.late_arrivals.len(),
        "conflicts": take_slice(&rep.conflicts, limit).iter().map(conf_j).collect::<Vec<_>>(),
        "conflictsTotal": rep.conflicts.len(),
        "failures": take_slice(&rep.failures, limit),
        "failuresTotal": rep.failures.len(),
        "skipped": {
            "tags": rep.skipped.tags,
            "txMetadata": rep.skipped.tx_metadata,
            "derivations": rep.skipped.derivations,
            "lineage": rep.skipped.lineage,
        },
        "unembedded": take_slice(&rep.unembedded, limit)
            .iter()
            .map(|(e, m)| json!({ "eid": e.n(), "model": m }))
            .collect::<Vec<_>>(),
        "unembeddedTotal": rep.unembedded.len(),
        "idMap": take_slice(&rep.id_map, limit).iter().map(map_j).collect::<Vec<_>>(),
        "idMapTotal": rep.id_map.len(),
        "byPredicate": rep.by_predicate,
        "byGraph": rep.by_graph,
    })
}
