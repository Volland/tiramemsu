//! Sealing on write and the erase transaction (OpenSpec change `add-redb-sealing`).
//! A port of `tm_core::engine::seal` onto the storage traits.

// @lat: [[time-model#Erasure]]

use tm_core::seal;
use tm_core::{Eid, Error, ObjectId, Position, Result, Tag, Value};

use super::{IntoObject, Tx};

impl Tx<'_> {
    /// True when `p` carries `sys:sensitive true`, so its literal objects are sealed.
    pub(crate) fn is_sensitive(&mut self, p: ObjectId) -> Result<bool> {
        if let Some(s) = self.cached_schema(p) {
            return Ok(s.sensitive);
        }
        Ok(self.schema(p)?.sensitive)
    }

    /// The data subject of a statement subject: the node reached by following
    /// `STMT` subjects down to an `IRI`, `NODE` or `BNODE`.
    pub(crate) fn data_subject(&mut self, s: ObjectId) -> Result<ObjectId> {
        let mut cur = s;
        for _ in 0..1_000_000 {
            match cur.tag()? {
                Tag::Iri | Tag::Node | Tag::BNode => return Ok(cur),
                Tag::Tx => {
                    return Err(Error::Unsupported {
                        feature: "sealing a value about a transaction".to_string(),
                    })
                }
                Tag::Stmt => {
                    let next = self.store.statement(cur.raw())?.map(|r| r.s);
                    cur = next
                        .map(ObjectId::from_raw)
                        .ok_or_else(|| Error::InvalidTerm {
                            position: Position::Subject,
                            reason: format!("unknown statement {cur}"),
                        })?;
                }
                _ => break,
            }
        }
        Err(Error::InvalidTerm {
            position: Position::Subject,
            reason: "a sealed value needs a data subject".to_string(),
        })
    }

    /// Seals literal `v` for the statement `(s, p, v)` and interns the sealed term.
    pub(crate) fn seal_object(&mut self, s: ObjectId, p: ObjectId, v: &Value) -> Result<ObjectId> {
        if !seal::is_sealable(v) {
            return Err(Error::InvalidTerm {
                position: Position::Object,
                reason: "a sensitive predicate takes a literal, which is sealed".to_string(),
            });
        }
        let subject = self.data_subject(s)?;
        let keys = self.keys.clone();
        let lex = keys.seal(
            &mut seal::StoreKeys(self.store),
            subject,
            p,
            v,
            self.t as i64,
        )?;
        let id = self
            .dict
            .lookup_or_insert(self.store, Tag::Sealed, &lex, None, None, None)?;
        Ok(ObjectId::from_unsigned(Tag::Sealed, id as u64))
    }

    /// The write-path invariant: a sensitive predicate holds only sealed objects, and
    /// a sealed object is never written under a predicate that is not sensitive.
    pub(crate) fn check_sealed_object(&mut self, p: ObjectId, o: ObjectId) -> Result<()> {
        let sealed = o.tag()? == Tag::Sealed;
        let sensitive = self.is_sensitive(p)?;
        if sensitive == sealed {
            return Ok(());
        }
        Err(Error::InvalidTerm {
            position: Position::Object,
            reason: if sensitive {
                "a sensitive predicate takes a literal, which is sealed".to_string()
            } else {
                "a sealed value can only be written by sealing a literal of a sensitive predicate"
                    .to_string()
            },
        })
    }

    /// The sealed term of `value` under `s`'s data subject key for predicate `p`.
    #[doc(hidden)]
    pub fn seal_for(
        &mut self,
        s: impl IntoObject,
        p: impl IntoObject,
        value: &Value,
    ) -> Result<ObjectId> {
        let s = s.into_object(self)?;
        let p = p.into_object(self)?;
        self.seal_object(s, p, value)
    }

    /// Erases a data subject: destroys its current sealing key in this transaction.
    /// Every statement, eid, time and history row stays; each sealed value of the
    /// subject then decodes as [`Value::Erased`]. Returns false when the subject has
    /// no live key.
    // @tg: implements:: [[openspec:crypto-shredding#Sealing on redb]]
    pub fn erase_subject(&mut self, subject: impl IntoObject) -> Result<bool> {
        let subject = subject.into_object(self)?;
        if !matches!(subject.tag()?, Tag::Iri | Tag::Node | Tag::BNode) {
            return Err(Error::InvalidTerm {
                position: Position::Subject,
                reason: "only an IRI, node or blank node can be erased".to_string(),
            });
        }
        let keys = self.keys.clone();
        match keys.destroy(&mut seal::StoreKeys(self.store), subject, self.t as i64)? {
            Some(generation) => {
                self.erased.push((subject, generation));
                self.delete_embeddings_of(subject)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Deletes the embeddings of every statement about `subject`: a vector can leak
    /// what the sealed value said.
    fn delete_embeddings_of(&mut self, subject: ObjectId) -> Result<()> {
        let rows = self.store.scan_eid(
            crate::Pattern::new(Some(subject.raw()), None, None),
            crate::Scope::All,
        )?;
        let models: Vec<i64> = self
            .store
            .embeddings_all()?
            .into_iter()
            .map(|e| e.model)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        for r in rows {
            for m in &models {
                self.store.delete_embedding(*m, r.eid)?;
            }
        }
        Ok(())
    }

    /// The `(subject, generation)` keys destroyed so far in this transaction.
    #[doc(hidden)]
    pub fn erased_keys(&self) -> &[(ObjectId, i64)] {
        &self.erased
    }

    /// Whether the statement's object is sealed.
    #[doc(hidden)]
    pub fn is_sealed(&mut self, eid: Eid) -> Result<bool> {
        Ok(self
            .store
            .statement(eid.oid().raw())?
            .is_some_and(|r| (r.o & 15) == Tag::Sealed as i64))
    }
}
