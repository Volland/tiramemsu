//! `Tx::merge`: the union of a peer's change set with this file, with the earliest
//! retraction of each statement (OpenSpec change `add-memory-merge`).

// @lat: [[branching#Two Merge Modes]]

use std::collections::HashSet;
use std::sync::Arc;

use super::{IntoObject, Tx};
use crate::error::{Error, Result};
use crate::exec::SqlValue;
use crate::id::{Eid, ObjectId, Tag};
use crate::merge::{CTerm, CanonId, ChangeSet, MergeOptions, MergeReport};
use crate::report::{RetKind, Valid};
use crate::sync::{self, IdKind, OriginContext, OriginRow, OriginScope};

impl Tx<'_> {
    /// Merges a peer's change set.
    ///
    /// Every statement whose canonical id is unknown is inserted with its content and
    /// valid time (references need no order, so cycles merge); a known id with equal
    /// stored content is left alone, and one with other content fails the merge with
    /// `MergeConflict`. Every retraction reported for a locally live statement is
    /// applied with the reported kind and cascades to local dependents (kind
    /// `cascade`); a locally retracted statement stays retracted. A statement whose
    /// referent is retracted, here or in the change set, is inserted and retracted at
    /// once with kind `cascade`. `sys:one` replacement and `sys:unique` checks do not
    /// run across origins. Each inserted statement gets this transaction as `t_add`
    /// and a `merged_from` row with its origin transaction and instant; the peer's
    /// cursor advances to the change set's end.
    ///
    /// # Errors
    ///
    /// `OriginUnset` (this file has no number), `SameIdentity` (the change set came
    /// from a copy of this file), `OriginConflict`, `MergeConflict`, `MergeRefused`
    /// when more than `max_retracts_local` statements this file originated would be
    /// retracted, `Unsupported` for an unregistered origin, or a storage error.
    // @tg: implements:: [[openspec:memory-merge#Merge is union with earliest retraction]]
    pub fn merge(&mut self, cs: &ChangeSet, opts: &MergeOptions) -> Result<MergeReport> {
        let own = sync::own_origin(self.exec)?;
        if own == 0 {
            return Err(Error::OriginUnset);
        }
        let my_uuid = crate::merge::own_uuid(self.exec)?;
        if cs.source_uuid == my_uuid {
            return Err(Error::SameIdentity { uuid: my_uuid });
        }
        if cs.origin == 0 || cs.origin > sync::MAX_ORIGIN || cs.origin == own {
            return Err(Error::OriginConflict {
                origin: cs.origin,
                reason: format!("the change set claims number {}, this file is {own}", cs.origin),
            });
        }
        let mut report = MergeReport {
            source_uuid: cs.source_uuid.clone(),
            received_to_t: cs.to_t,
            ..MergeReport::default()
        };
        // 1. the registry: the source and every origin the change set mentions
        if !cs.origins.iter().any(|o| o.n == cs.origin && o.uuid == cs.source_uuid) {
            return Err(Error::OriginConflict {
                origin: cs.origin,
                reason: "the change set does not register its own source".to_string(),
            });
        }
        let before = sync::origins(self.exec)?;
        for row in &cs.origins {
            if row.n == own {
                if row.uuid != my_uuid {
                    return Err(Error::OriginConflict {
                        origin: row.n,
                        reason: format!("this file's number is held by {}, not {}", row.uuid, my_uuid),
                    });
                }
                continue;
            }
            sync::register(
                self.exec,
                &OriginRow {
                    registered_t: self.t as i64,
                    ..row.clone()
                },
            )?;
            if !before.iter().any(|b| b.n == row.n) {
                report.registered.push(row.clone());
            }
        }
        let ctx = Arc::new(OriginContext::new(
            own,
            &sync::origins(self.exec)?,
            &sync::ranges(self.exec)?,
        ));
        let _scope = OriginScope::enter(ctx.clone());
        let local = |kind: Option<IdKind>, tag: Tag, id: &CanonId| -> Result<ObjectId> {
            let payload = ctx.localize(kind, id.origin, id.counter);
            let origin = (payload >> crate::id::COUNTER_BITS) as u16;
            if origin != 0 && !sync::accepts(origin) {
                return Err(Error::Unsupported {
                    feature: crate::id::origin_feature(origin),
                });
            }
            Ok(ObjectId::from_unsigned(tag, payload))
        };
        let term = |tx: &mut Tx<'_>, t: &CTerm| -> Result<ObjectId> {
            Ok(match t {
                CTerm::Stmt(c) => local(Some(IdKind::Stmt), Tag::Stmt, c)?,
                CTerm::Node(c) => local(Some(IdKind::Node), Tag::Node, c)?,
                CTerm::BNode(c) => local(Some(IdKind::BNode), Tag::BNode, c)?,
                CTerm::Tx(c) => local(None, Tag::Tx, c)?,
                CTerm::Value(v) => v.clone().into_object(tx)?,
            })
        };
        let retracted_in_cs: HashSet<CanonId> = cs.retractions.iter().map(|r| r.id).collect();
        // 2. statements: union by canonical id
        for st in &cs.statements {
            let eid = Eid::from_oid(local(Some(IdKind::Stmt), Tag::Stmt, &st.id)?).expect("a statement id");
            let s = term(self, &st.s)?;
            let p = st.p.clone().into_object(self)?;
            let o = term(self, &st.o)?;
            let known = self.exec.first_row(
                "SELECT s, p, o, v_from, v_to FROM triple WHERE eid = ?1",
                &[SqlValue::Integer(eid.oid().raw())],
            )?;
            if let Some(k) = known {
                let same = k[0].as_i64() == Some(s.raw())
                    && k[1].as_i64() == Some(p.raw())
                    && k[2].as_i64() == Some(o.raw())
                    && k[3].as_i64() == st.valid.from
                    && k[4].as_i64() == st.valid.to;
                if !same {
                    return Err(Error::MergeConflict {
                        id: st.id.to_string(),
                        reason: "the id is held with other content".to_string(),
                    });
                }
                report.unchanged += 1;
                continue;
            }
            // a referent retracted here, or in this change set, makes a late arrival
            let mut late = false;
            for (id, c) in [(s, &st.s), (o, &st.o)] {
                if let Some(e) = Eid::from_oid(id) {
                    let t_ret = self
                        .exec
                        .first_row(
                            "SELECT t_ret IS NOT NULL FROM triple WHERE eid = ?1",
                            &[SqlValue::Integer(e.oid().raw())],
                        )?
                        .and_then(|r| r[0].as_i64());
                    let in_cs = matches!(c, CTerm::Stmt(cid) if retracted_in_cs.contains(cid));
                    late |= t_ret == Some(1) || in_cs;
                }
            }
            self.insert_canonical(eid, s, p, o, st.valid)?;
            self.exec.execute(
                "INSERT INTO merged_from(eid, origin, origin_t, origin_instant) VALUES (?1, ?2, ?3, ?4)",
                &[
                    SqlValue::Integer(eid.oid().raw()),
                    SqlValue::Integer(i64::from(st.id.origin)),
                    SqlValue::Integer(st.origin_t),
                    SqlValue::Integer(st.origin_instant),
                ],
            )?;
            report.inserted.push(eid);
            if late {
                self.retract_merged(eid, RetKind::Cascade)?;
                report.late_arrivals.push(eid);
            }
        }
        // 3. retractions: the earliest one wins
        for r in &cs.retractions {
            let eid = Eid::from_oid(local(Some(IdKind::Stmt), Tag::Stmt, &r.id)?).expect("a statement id");
            if self.live(eid)? != Some(true) {
                continue;
            }
            let set = self.retract_merged(eid, r.kind)?;
            report.retracted.push((eid, r.kind));
            report.cascaded.extend(set.iter().skip(1).copied());
            let (origin, _) = ctx.canonical(IdKind::Stmt, eid.oid().counter().unwrap_or(0));
            if origin == own {
                report.retracts_local.push(eid);
            }
        }
        if let Some(max) = opts.max_retracts_local {
            if report.retracts_local.len() > max {
                return Err(Error::MergeRefused {
                    retracts_local: report.retracts_local.len(),
                    max,
                });
            }
        }
        // 4. the cursor
        self.exec.execute(
            "INSERT INTO sync_peer(uuid, received_to_t, sent_to_t) VALUES (?1, ?2, 0) \
             ON CONFLICT(uuid) DO UPDATE SET received_to_t = max(received_to_t, excluded.received_to_t)",
            &[
                SqlValue::from(cs.source_uuid.as_str()),
                SqlValue::Integer(cs.to_t as i64),
            ],
        )?;
        Ok(report)
    }

    /// Inserts a merged statement under its canonical eid: positions are checked
    /// (foreign origins must be registered), nothing else, because cardinality and
    /// uniqueness do not apply across origins.
    fn insert_canonical(
        &mut self,
        eid: Eid,
        s: ObjectId,
        p: ObjectId,
        o: ObjectId,
        valid: Valid,
    ) -> Result<()> {
        self.check_positions(s, p, o)?;
        valid.check()?;
        self.insert_row(eid, s, p, o, valid)
    }
}
