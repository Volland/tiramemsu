//! Sealing on write and the erase transaction (OpenSpec change `add-crypto-shredding`).

// @lat: [[time-model#Erasure]]

use super::{IntoObject, Tx};
use crate::error::{Error, Position, Result};
use crate::exec::SqlValue;
use crate::id::{Eid, ObjectId, Tag};
use crate::seal;
use crate::value::Value;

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
    ///
    /// # Errors
    ///
    /// `Unsupported` for a chain ending in a transaction (transaction metadata is
    /// not personal data of a subject), `NotLive`-free: an unknown statement is
    /// `InvalidTerm`.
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
                    let next = self.exec.query_i64(
                        "SELECT s FROM triple WHERE eid = ?1",
                        &[SqlValue::Integer(cur.raw())],
                    )?;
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
    ///
    /// # Errors
    ///
    /// `InvalidTerm` when `v` is an IRI, node or statement, `Unsupported` for a
    /// transaction subject, `KeyUnavailable` when the key cannot be made or read.
    pub(crate) fn seal_object(&mut self, s: ObjectId, p: ObjectId, v: &Value) -> Result<ObjectId> {
        if !seal::is_sealable(v) {
            return Err(Error::InvalidTerm {
                position: Position::Object,
                reason: "a sensitive predicate takes a literal, which is sealed".to_string(),
            });
        }
        let subject = self.data_subject(s)?;
        let keys = self.dict.keys().clone();
        let lex = keys.seal(&mut seal::SqlKeys(self.exec), subject, p, v, self.t as i64)?;
        let id = self
            .dict
            .lookup_or_insert(self.exec, Tag::Sealed, &lex, None, None, None)?;
        Ok(ObjectId::from_unsigned(Tag::Sealed, id as u64))
    }

    /// The write-path invariant: a sensitive predicate holds only sealed objects, and
    /// a sealed object is never written under a predicate that is not sensitive. A
    /// plaintext object of a sensitive predicate would outlive the key.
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
    /// no live key (nothing was sealed for it, or it was already erased).
    ///
    /// The key bytes are overwritten, or the key provider's `destroy` runs, inside
    /// this transaction. After the commit the facade checkpoints the WAL, so the
    /// old page images leave the file.
    ///
    /// # Errors
    ///
    /// `InvalidTerm` when `subject` is not an IRI, node or blank node, and
    /// `KeyUnavailable` when the provider cannot destroy the key.
    // @tg: implements:: [[openspec:crypto-shredding#Erase transaction]]
    pub fn erase_subject(&mut self, subject: impl IntoObject) -> Result<bool> {
        let subject = subject.into_object(self)?;
        if !matches!(subject.tag()?, Tag::Iri | Tag::Node | Tag::BNode) {
            return Err(Error::InvalidTerm {
                position: Position::Subject,
                reason: "only an IRI, node or blank node can be erased".to_string(),
            });
        }
        let keys = self.dict.keys().clone();
        match keys.destroy(&mut seal::SqlKeys(self.exec), subject, self.t as i64)? {
            Some(generation) => {
                self.erased.push((subject, generation));
                self.delete_embeddings_of(subject)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Deletes the embeddings of every statement about `subject`: a vector can leak
    /// what the sealed value said. `embedding` is append-only, so the delete guard
    /// is dropped and recreated inside this transaction (DDL is transactional in
    /// SQLite), the single exception to `embedding_no_delete`.
    // @tg: implements:: [[openspec:crypto-shredding#Erase transaction]]
    fn delete_embeddings_of(&mut self, subject: ObjectId) -> Result<()> {
        // only a database that defined an embedding model can hold embeddings; the
        // definition is a statement, so this check does not touch `embedding`
        let defined = self.exec.query_i64(
            "SELECT 1 FROM triple t JOIN term d ON d.id = (t.p >> 4) \
             WHERE d.tag = ?1 AND d.lex = ?2 LIMIT 1",
            &[
                SqlValue::Integer(Tag::Iri as i64),
                SqlValue::from(crate::vocab::SYS_DIMENSIONS),
            ],
        )?;
        if defined.is_none() {
            return Ok(());
        }
        self.exec
            .execute("DROP TRIGGER IF EXISTS embedding_no_delete", &[])?;
        let deleted = self.exec.execute(
            "DELETE FROM embedding WHERE eid IN (SELECT eid FROM triple WHERE s = ?1)",
            &[SqlValue::Integer(subject.raw())],
        );
        let restored = self.exec.execute(crate::storage::EMBEDDING_NO_DELETE, &[]);
        deleted?;
        restored.map(|_| ())
    }

    /// The `(subject, generation)` keys destroyed so far in this transaction, for
    /// the facade to confirm after the commit.
    #[doc(hidden)]
    pub fn erased_keys(&self) -> &[(ObjectId, i64)] {
        &self.erased
    }

    /// Whether the statement's object is sealed.
    #[doc(hidden)]
    pub fn is_sealed(&mut self, eid: Eid) -> Result<bool> {
        let o = self.exec.query_i64(
            "SELECT o FROM triple WHERE eid = ?1",
            &[SqlValue::Integer(eid.oid().raw())],
        )?;
        Ok(o.is_some_and(|o| (o & 15) == Tag::Sealed as i64))
    }
}
