//! The JSON form of a change set, `tiramemsu-changeset/1` (OpenSpec change
//! `add-memory-merge`).
//!
//! ```json
//! { "format": "tiramemsu-changeset/1", "source": "<uuid>", "origin": 2, "sinceT": 40, "toT": 52,
//!   "origins": [ {"n": 1, "uuid": "…"}, {"n": 2, "uuid": "…", "label": "laptop"} ],
//!   "statements": [ { "id": "2.5", "s": {"node": "2.1"}, "p": "…worksAt", "o": {"iri": "…acme"},
//!                     "validFrom": 1704067200000, "originT": 41, "originInstant": 1704067300000 } ],
//!   "retractions": [ { "id": "2.5", "kind": "explicit" } ] }
//! ```
//!
//! A canonical id is the string `<origin>.<counter>`; `{"stmt"|"node"|"bnode"|"tx": id}`
//! names one in a position, and values are `{"iri"}` or `{"lex", "datatype"|"lang"}`.

use serde_json::{json, Map, Value as J};
use tm_core::merge::{CTerm, CanonId, ChangeRetraction, ChangeSet, ChangeStatement};
use tm_core::sync::OriginRow;
use tm_core::{BTerm, Error, Position, Result, RetKind, Valid, Value};

use crate::bundle::{term_from_json, term_json};

/// The format string of the JSON form this build writes and reads.
pub const CHANGESET_FORMAT: &str = "tiramemsu-changeset/1";

/// The JSON form of a [`ChangeSet`].
pub trait ChangeSetFormat: Sized {
    /// The JSON form (`tiramemsu-changeset/1`).
    fn to_json(&self) -> J;

    /// Reads the JSON form back.
    ///
    /// # Errors
    ///
    /// `InvalidTerm` for another format string or a missing or malformed field.
    fn from_json(j: &J) -> Result<Self>;
}

fn bad(reason: impl Into<String>) -> Error {
    Error::InvalidTerm {
        position: Position::Value,
        reason: format!("change set JSON: {}", reason.into()),
    }
}

fn kind_name(k: RetKind) -> &'static str {
    match k {
        RetKind::Explicit => "explicit",
        RetKind::Cascade => "cascade",
        RetKind::Supersede => "supersede",
        RetKind::Cardinality => "cardinality",
    }
}

fn kind_from(name: &str) -> Option<RetKind> {
    Some(match name {
        "explicit" => RetKind::Explicit,
        "cascade" => RetKind::Cascade,
        "supersede" => RetKind::Supersede,
        "cardinality" => RetKind::Cardinality,
        _ => return None,
    })
}

fn id_from(j: &J, what: &str) -> Result<CanonId> {
    let s = j
        .as_str()
        .ok_or_else(|| bad(format!("{what} is not an id string")))?;
    let (o, n) = s
        .split_once('.')
        .ok_or_else(|| bad(format!("{what} is not `<origin>.<counter>`")))?;
    Ok(CanonId {
        origin: o.parse().map_err(|_| bad(format!("{what}: bad origin")))?,
        counter: n.parse().map_err(|_| bad(format!("{what}: bad counter")))?,
    })
}

fn cterm_json(t: &CTerm) -> J {
    match t {
        CTerm::Stmt(c) => json!({ "stmt": c.to_string() }),
        CTerm::Node(c) => json!({ "node": c.to_string() }),
        CTerm::BNode(c) => json!({ "bnode": c.to_string() }),
        CTerm::Tx(c) => json!({ "tx": c.to_string() }),
        CTerm::Value(v) => term_json(&BTerm::Value(v.clone())),
    }
}

fn cterm_from_json(j: &J, what: &str) -> Result<CTerm> {
    if let Some(o) = j.as_object() {
        for (key, make) in [
            ("stmt", CTerm::Stmt as fn(CanonId) -> CTerm),
            ("node", CTerm::Node),
            ("bnode", CTerm::BNode),
            ("tx", CTerm::Tx),
        ] {
            if let Some(v) = o.get(key) {
                return Ok(make(id_from(v, what)?));
            }
        }
    }
    match term_from_json(j, what)? {
        BTerm::Value(v) => Ok(CTerm::Value(v)),
        _ => Err(bad(format!("{what} is not a term"))),
    }
}

impl ChangeSetFormat for ChangeSet {
    fn to_json(&self) -> J {
        let statements: Vec<J> = self
            .statements
            .iter()
            .map(|st| {
                let mut o = Map::new();
                o.insert("id".into(), json!(st.id.to_string()));
                o.insert("s".into(), cterm_json(&st.s));
                o.insert("p".into(), json!(st.p.lexical()));
                o.insert("o".into(), cterm_json(&st.o));
                if let Some(f) = st.valid.from {
                    o.insert("validFrom".into(), json!(f));
                }
                if let Some(t) = st.valid.to {
                    o.insert("validTo".into(), json!(t));
                }
                o.insert("originT".into(), json!(st.origin_t));
                o.insert("originInstant".into(), json!(st.origin_instant));
                J::Object(o)
            })
            .collect();
        let origins: Vec<J> = self
            .origins
            .iter()
            .map(|r| {
                let mut o = Map::new();
                o.insert("n".into(), json!(r.n));
                o.insert("uuid".into(), json!(r.uuid));
                if let Some(l) = &r.label {
                    o.insert("label".into(), json!(l));
                }
                J::Object(o)
            })
            .collect();
        json!({
            "format": CHANGESET_FORMAT,
            "source": self.source_uuid,
            "origin": self.origin,
            "sinceT": self.since_t,
            "toT": self.to_t,
            "origins": origins,
            "statements": statements,
            "retractions": self.retractions.iter().map(|r| json!({
                "id": r.id.to_string(),
                "kind": kind_name(r.kind),
            })).collect::<Vec<_>>(),
        })
    }

    fn from_json(j: &J) -> Result<ChangeSet> {
        match j.get("format").and_then(J::as_str) {
            Some(CHANGESET_FORMAT) => {}
            Some(other) => return Err(bad(format!("unknown format {other:?}"))),
            None => return Err(bad("`format` is missing")),
        }
        let text = |k: &str| {
            j.get(k)
                .and_then(J::as_str)
                .map(str::to_string)
                .ok_or_else(|| bad(format!("`{k}` is missing")))
        };
        let num = |k: &str| {
            j.get(k)
                .and_then(J::as_u64)
                .ok_or_else(|| bad(format!("`{k}` is not a number")))
        };
        let list = |k: &str| {
            j.get(k)
                .and_then(J::as_array)
                .ok_or_else(|| bad(format!("`{k}` is not a list")))
        };
        let origins = list("origins")?
            .iter()
            .map(|r| {
                Ok(OriginRow {
                    n: r.get("n")
                        .and_then(J::as_u64)
                        .and_then(|n| u16::try_from(n).ok())
                        .ok_or_else(|| bad("origin number"))?,
                    uuid: r
                        .get("uuid")
                        .and_then(J::as_str)
                        .ok_or_else(|| bad("origin uuid"))?
                        .to_string(),
                    label: r.get("label").and_then(J::as_str).map(str::to_string),
                    registered_t: 0,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let statements = list("statements")?
            .iter()
            .enumerate()
            .map(|(k, s)| {
                let what = format!("statements[{k}]");
                let field = |f: &str| {
                    s.get(f)
                        .ok_or_else(|| bad(format!("{what}.{f} is missing")))
                };
                let time = |f: &str| -> Result<Option<i64>> {
                    match s.get(f) {
                        None | Some(J::Null) => Ok(None),
                        Some(t) => t
                            .as_i64()
                            .map(Some)
                            .ok_or_else(|| bad(format!("{what}.{f}"))),
                    }
                };
                Ok(ChangeStatement {
                    id: id_from(field("id")?, &format!("{what}.id"))?,
                    s: cterm_from_json(field("s")?, &format!("{what}.s"))?,
                    p: Value::iri(
                        field("p")?
                            .as_str()
                            .ok_or_else(|| bad(format!("{what}.p is not an IRI string")))?,
                    ),
                    o: cterm_from_json(field("o")?, &format!("{what}.o"))?,
                    valid: Valid {
                        from: time("validFrom")?,
                        to: time("validTo")?,
                    },
                    origin_t: time("originT")?.unwrap_or(0),
                    origin_instant: time("originInstant")?.unwrap_or(0),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let retractions = list("retractions")?
            .iter()
            .enumerate()
            .map(|(k, r)| {
                let what = format!("retractions[{k}]");
                Ok(ChangeRetraction {
                    id: id_from(r.get("id").ok_or_else(|| bad(format!("{what}.id")))?, &what)?,
                    kind: r
                        .get("kind")
                        .and_then(J::as_str)
                        .and_then(kind_from)
                        .ok_or_else(|| bad(format!("{what}.kind")))?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(ChangeSet {
            source_uuid: text("source")?,
            origin: u16::try_from(num("origin")?).map_err(|_| bad("`origin`"))?,
            since_t: num("sinceT")?,
            to_t: num("toT")?,
            origins,
            statements,
            retractions,
            // the exporter's own report; it is not part of the wire form
            excluded: Vec::new(),
        })
    }
}
