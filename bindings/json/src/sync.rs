//! Peer sync on the bridge (OpenSpec change `add-memory-merge`): the reads `origin`,
//! `origins`, `syncPeers`, `exportChanges` and `previewMerge`, and the operations
//! `setOrigin`, `makePeer` and `merge`.
//!
//! A change set travels as `tiramemsu-changeset/1` JSON. Statement ids in reports are
//! skolem IRIs (`urn:tiramemsu:stmt:2.7` for a foreign one), because a foreign id does
//! not fit a JavaScript number.

use serde_json::{json, Value as J};
use tiramemsu::{
    ChangeSet, ChangeSetFormat, Db, Eid, ExportFilter, ExportOptions, MergeOptions, MergePreview,
    MergeReport, OpenOptions, Value,
};

use crate::{arg, Res};

fn eid_iri(e: Eid) -> String {
    Value::Stmt(e).lexical()
}

fn strings(args: &J, key: &str) -> Res<Vec<String>> {
    match args.get(key) {
        None | Some(J::Null) => Ok(Vec::new()),
        Some(J::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| arg(format!("`{key}` must be a list of strings")))
            })
            .collect(),
        Some(_) => Err(arg(format!("`{key}` must be a list of strings"))),
    }
}

fn export_options(args: &J) -> Res<ExportOptions> {
    let graphs = strings(args, "graphs")?;
    let predicates = strings(args, "predicates")?;
    Ok(ExportOptions {
        filter: (!graphs.is_empty() || !predicates.is_empty())
            .then_some(ExportFilter { graphs, predicates }),
        peer: match args.get("peer") {
            None | Some(J::Null) => None,
            Some(J::String(s)) => Some(s.clone()),
            Some(_) => return Err(arg("`peer` must be a UUID string")),
        },
        metadata: match args.get("metadata") {
            None | Some(J::Null) => true,
            Some(J::Bool(b)) => *b,
            Some(_) => return Err(arg("`metadata` must be a boolean")),
        },
    })
}

fn merge_options(args: &J) -> Res<MergeOptions> {
    Ok(MergeOptions {
        max_retracts_local: match args.get("maxRetractsLocal") {
            None | Some(J::Null) => None,
            Some(v) => Some(
                v.as_u64()
                    .ok_or_else(|| arg("`maxRetractsLocal` must be a non-negative integer"))?
                    as usize,
            ),
        },
    })
}

fn change_set(args: &J) -> Res<ChangeSet> {
    let j = args
        .get("changeSet")
        .ok_or_else(|| arg("`changeSet` is required"))?;
    Ok(ChangeSet::from_json(j)?)
}

/// The JSON of a [`MergeReport`].
pub fn merge_report_json(r: &MergeReport) -> J {
    let kind = |k: tiramemsu::RetKind| match k {
        tiramemsu::RetKind::Explicit => "explicit",
        tiramemsu::RetKind::Cascade => "cascade",
        tiramemsu::RetKind::Supersede => "supersede",
        tiramemsu::RetKind::Cardinality => "cardinality",
    };
    json!({
        "source": r.source_uuid,
        "inserted": r.inserted.iter().map(|e| eid_iri(*e)).collect::<Vec<_>>(),
        "unchanged": r.unchanged,
        "retracted": r.retracted.iter().map(|(e, k)| json!({
            "id": eid_iri(*e),
            "kind": kind(*k),
        })).collect::<Vec<_>>(),
        "cascaded": r.cascaded.iter().map(|e| eid_iri(*e)).collect::<Vec<_>>(),
        "lateArrivals": r.late_arrivals.iter().map(|e| eid_iri(*e)).collect::<Vec<_>>(),
        "retractsLocal": r.retracts_local.iter().map(|e| eid_iri(*e)).collect::<Vec<_>>(),
        "registered": r.registered.iter().map(|o| json!({"n": o.n, "uuid": o.uuid})).collect::<Vec<_>>(),
        "receivedToT": r.received_to_t,
    })
}

fn preview_json(p: &MergePreview) -> J {
    json!({
        "wouldCommit": p.would_commit(),
        "failure": p.failure.as_ref().map(|e| json!({ "code": crate::error_code(e), "message": e.to_string() })),
        "violations": p.report.as_ref().map_or(0, |r| r.constraint_violations.len()),
        "merge": p.merge.as_ref().map(merge_report_json),
        "scope": { "basis": p.scope.basis.0, "t": p.scope.t.0, "instant": p.scope.instant },
    })
}

/// Runs one sync operation.
pub fn run(db: &Db, op: &str, args: &J) -> Res<J> {
    match op {
        "origin" => Ok(json!(db.origin()?)),
        "origins" => Ok(J::Array(
            db.origins()?
                .iter()
                .map(|o| json!({ "n": o.n, "uuid": o.uuid, "label": o.label }))
                .collect(),
        )),
        "syncPeers" => Ok(J::Array(
            db.sync_peers()?
                .iter()
                .map(|p| {
                    json!({
                        "uuid": p.uuid,
                        "receivedToT": p.received_to_t,
                        "sentToT": p.sent_to_t,
                    })
                })
                .collect(),
        )),
        "setOrigin" => {
            let n = args
                .get("origin")
                .and_then(J::as_u64)
                .and_then(|n| u16::try_from(n).ok())
                .ok_or_else(|| arg("`origin` must be a number from 1 to 4095"))?;
            db.set_origin(n)?;
            Ok(json!({ "origin": n }))
        }
        "makePeer" => {
            let path = args
                .get("path")
                .and_then(J::as_str)
                .ok_or_else(|| arg("`path` is required"))?;
            let child = Db::open(path, OpenOptions::default())?;
            let a = db.make_peer(&child)?;
            Ok(json!({ "uuid": a.uuid, "origin": a.origin, "new": a.new }))
        }
        "exportChanges" => {
            let opts = export_options(args)?;
            let cs = match &opts.peer {
                Some(uuid) if args.get("since").is_none_or(J::is_null) => {
                    db.export_changes_for(uuid, &opts)?
                }
                _ => {
                    let since = args.get("since").and_then(J::as_u64).unwrap_or(0);
                    db.export_changes(since, &opts)?
                }
            };
            Ok(cs.to_json())
        }
        "previewMerge" => {
            let p = db.preview_merge(&change_set(args)?, &merge_options(args)?)?;
            Ok(preview_json(&p))
        }
        "merge" => {
            let r = db.merge(&change_set(args)?, &merge_options(args)?)?;
            Ok(merge_report_json(&r))
        }
        other => Err(arg(format!("unknown sync operation {other:?}"))),
    }
}
