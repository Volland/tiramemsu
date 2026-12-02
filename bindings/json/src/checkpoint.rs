//! Memory checkpoints on the bridge (OpenSpec change `add-memory-checkpoints`):
//! the reads `tags`, `resolve`, `diff` and `previewRevert`, and the JSON forms
//! shared with the transaction ops `tag`, `untag` and `revertTo`.

use serde_json::{json, Value as J};
use tiramemsu::{Db, DiffEntry, DiffOptions, RevertOptions, RevertReport, TxRef};

use crate::read::{ret_kind, view_from_json};
use crate::value::value_to_json;
use crate::{arg, BindError, Res};

/// A reference from JSON: a transaction number, `"now"`, or a tag name.
pub fn tx_ref(args: &J, key: &str) -> Res<TxRef> {
    match args.get(key) {
        None | Some(J::Null) => Err(arg(format!("`{key}` is required"))),
        Some(J::Number(n)) => n
            .as_u64()
            .map(TxRef::Tx)
            .ok_or_else(|| arg(format!("`{key}` must be a non-negative integer"))),
        Some(J::String(s)) => Ok(TxRef::parse(s)),
        Some(_) => Err(arg(format!("`{key}` must be a number or a string"))),
    }
}

fn flag(args: &J, key: &str) -> Res<bool> {
    match args.get(key) {
        None | Some(J::Null) => Ok(false),
        Some(J::Bool(b)) => Ok(*b),
        Some(_) => Err(arg(format!("`{key}` must be a boolean"))),
    }
}

/// `RevertOptions` from `{tagBefore}`.
pub fn revert_options(args: &J) -> Res<RevertOptions> {
    Ok(RevertOptions {
        tag_before: match args.get("tagBefore") {
            None | Some(J::Null) => None,
            Some(J::String(s)) => Some(s.clone()),
            Some(_) => return Err(arg("`tagBefore` must be a string")),
        },
    })
}

/// A revert report as `{t, target, retracted, restored: [{from, to}], erased}`.
pub fn revert_json(r: &RevertReport) -> J {
    json!({
        "t": r.t.0,
        "target": r.target.0,
        "retracted": r.retracted.iter().map(|e| e.n()).collect::<Vec<_>>(),
        "restored": r.restored.iter().map(|(a, b)| json!({ "from": a.n(), "to": b.n() })).collect::<Vec<_>>(),
        "erased": r.erased.iter().map(|e| e.n()).collect::<Vec<_>>(),
    })
}

fn entry_json(e: &DiffEntry) -> J {
    let ms = |o: Option<i64>| o.map_or(J::Null, |v| json!(v));
    json!({
        "eid": e.eid.n(),
        "s": value_to_json(&e.s),
        "p": value_to_json(&e.p),
        "o": value_to_json(&e.o),
        "validFrom": ms(e.valid.from),
        "validTo": ms(e.valid.to),
        "tAdd": e.t_add.0,
        "tRet": e.t_ret.map_or(J::Null, |t| json!(t.0)),
        "retKind": e.kind.map_or(J::Null, |k| json!(ret_kind(k))),
    })
}

/// Runs one checkpoint read: `tags` (`view`), `resolve` (`ref`), `diff`
/// (`from`, `to`, `byContent`, `includeTransient`, `includeBookkeeping`,
/// `limit`) or `previewRevert` (`target`, `tagBefore`).
// @tg: implements:: [[openspec:memory-checkpoints#Checkpoint surfaces]] {confidence: partial, note: "JSON bridge"}
pub fn run(db: &Db, op: &str, args: &J) -> Res<J> {
    match op {
        "tags" => {
            let view = view_from_json(db, args.get("view").unwrap_or(&J::Null))?;
            Ok(json!({ "tags": view.tags()?.iter().map(|t| json!({
                "name": t.name, "t": t.t.0, "taggedIn": t.tagged_in.0, "eid": t.eid.n(),
            })).collect::<Vec<_>>() }))
        }
        "resolve" => Ok(json!({ "t": db.resolve(&tx_ref(args, "ref")?)?.0 })),
        "diff" => {
            let to = match args.get("to") {
                None | Some(J::Null) => TxRef::Now,
                _ => tx_ref(args, "to")?,
            };
            let opts = DiffOptions {
                by_content: flag(args, "byContent")?,
                include_transient: flag(args, "includeTransient")?,
                include_bookkeeping: flag(args, "includeBookkeeping")?,
                limit: match args.get("limit") {
                    None | Some(J::Null) => None,
                    Some(j) => Some(
                        j.as_u64()
                            .ok_or_else(|| arg("`limit` must be a non-negative integer"))?
                            as usize,
                    ),
                },
            };
            let d = db.diff(&tx_ref(args, "from")?, &to, &opts)?;
            let list = |l: &[DiffEntry]| l.iter().map(entry_json).collect::<Vec<_>>();
            Ok(json!({
                "from": d.from.0,
                "to": d.to.0,
                "added": list(&d.added),
                "removed": list(&d.removed),
                "superseded": d.superseded.iter().map(|(a, b)| json!({ "removed": a.n(), "added": b.n() })).collect::<Vec<_>>(),
                "transient": list(&d.transient),
                "complete": d.complete,
            }))
        }
        "previewRevert" => {
            let p = db.preview_revert(&tx_ref(args, "target")?, &revert_options(args)?)?;
            Ok(json!({
                "wouldCommit": p.would_commit(),
                "report": p.report.as_ref().map_or(J::Null, revert_json),
                "failure": p.failure.map_or(J::Null, |e| BindError::Db(e).to_json()),
            }))
        }
        other => Err(arg(format!("unknown operation {other:?}"))),
    }
}
