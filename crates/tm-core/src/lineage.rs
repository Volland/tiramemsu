//! File identity and fork records: the rows of the `lineage` table.
//!
//! Both backends keep the same logical rows (OpenSpec change `add-memory-fork`).
//! SQLite stores them in the `lineage` table of format 6; redb stores the same
//! values in its `lineage` table of layout 2, encoded by [`LineageRow::encode`].

// @lat: [[branching#Files Have An Identity And A Lineage]]

use crate::error::{Error, Result};
use crate::handle::TxHandle;
use crate::id::TxId;
use crate::value::Value;
use crate::Valid;
use crate::vocab;

/// Which record of a file a [`LineageRow`] is.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// The file's own identity.
    SelfRow,
    /// The record of the file this one was forked from (forks only).
    Parent,
}

impl Role {
    /// The value of the `role` column.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::SelfRow => "self",
            Role::Parent => "parent",
        }
    }

    /// Parses the `role` column.
    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "self" => Some(Role::SelfRow),
            "parent" => Some(Role::Parent),
            _ => None,
        }
    }
}

/// One row of the `lineage` table.
///
/// The `self` row carries only a UUID and its creation instant. The `parent` row
/// of a fork also carries the parent's last transaction at the fork (`fork_t`),
/// the child transaction after which the fork's own work starts (`base_t`), and
/// the parent's highest allocated statement, node and blank-node counters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineageRow {
    /// The UUID of this file (`self`) or of the parent file (`parent`).
    pub uuid: String,
    /// Epoch milliseconds at which the row was written.
    pub created_instant: i64,
    /// Parent's last transaction at the fork.
    pub fork_t: Option<i64>,
    /// Child transaction after which the fork's own work starts.
    pub base_t: Option<i64>,
    /// Parent's highest allocated statement counter at the fork.
    pub hw_stmt: Option<i64>,
    /// Parent's highest allocated node counter at the fork.
    pub hw_node: Option<i64>,
    /// Parent's highest allocated blank-node counter at the fork.
    pub hw_bnode: Option<i64>,
}

const UUID_LEN: usize = 36;
const FIELDS: usize = 5;
/// Encoded size: UUID, creation instant, presence bits, five integers.
const ENCODED_LEN: usize = UUID_LEN + 8 + 1 + 8 * FIELDS;

impl LineageRow {
    /// A `self` row.
    pub fn identity(uuid: String, created_instant: i64) -> LineageRow {
        LineageRow {
            uuid,
            created_instant,
            fork_t: None,
            base_t: None,
            hw_stmt: None,
            hw_node: None,
            hw_bnode: None,
        }
    }

    fn fields(&self) -> [Option<i64>; FIELDS] {
        [self.fork_t, self.base_t, self.hw_stmt, self.hw_node, self.hw_bnode]
    }

    /// The fixed-width encoding redb stores: the UUID as ASCII, the creation
    /// instant, one byte of presence bits and five big-endian integers.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(ENCODED_LEN);
        let mut uuid = [b'0'; UUID_LEN];
        let n = self.uuid.len().min(UUID_LEN);
        uuid[..n].copy_from_slice(&self.uuid.as_bytes()[..n]);
        out.extend_from_slice(&uuid);
        out.extend_from_slice(&self.created_instant.to_be_bytes());
        let fields = self.fields();
        let mut bits = 0u8;
        for (i, f) in fields.iter().enumerate() {
            if f.is_some() {
                bits |= 1 << i;
            }
        }
        out.push(bits);
        for f in fields {
            out.extend_from_slice(&f.unwrap_or(0).to_be_bytes());
        }
        out
    }

    /// Decodes [`LineageRow::encode`].
    ///
    /// # Errors
    ///
    /// [`Error::Storage`] when the bytes are not an encoded row.
    pub fn decode(b: &[u8]) -> Result<LineageRow> {
        if b.len() != ENCODED_LEN {
            return Err(Error::storage("lineage: malformed row"));
        }
        let uuid = std::str::from_utf8(&b[..UUID_LEN])
            .map_err(|_| Error::storage("lineage: malformed uuid"))?
            .to_string();
        let int = |at: usize| i64::from_be_bytes(b[at..at + 8].try_into().expect("8 bytes"));
        let bits = b[UUID_LEN + 8];
        let base = UUID_LEN + 9;
        let f = |i: usize| (bits & (1 << i) != 0).then(|| int(base + 8 * i));
        Ok(LineageRow {
            uuid,
            created_instant: int(UUID_LEN),
            fork_t: f(0),
            base_t: f(1),
            hw_stmt: f(2),
            hw_node: f(3),
            hw_bnode: f(4),
        })
    }
}

/// The IRI that names the fork with this UUID in its parent's statements.
pub fn fork_iri(uuid: &str) -> String {
    format!("{}{uuid}", vocab::FORK_IRI_PREFIX)
}

/// The UUID of a fork IRI, or `None` when `iri` is not one.
pub fn fork_uuid(iri: &str) -> Option<&str> {
    iri.strip_prefix(vocab::FORK_IRI_PREFIX)
}

/// Engine-owned lineage writes on the transaction handle.
impl TxHandle<'_> {
    /// Records a fork in this (the parent's) transaction: `(tx sys:forkedTo
    /// fork)` and, when given, the label, the expiry (epoch milliseconds) and
    /// the checkpoint `at` the fork started from. Returns the fork's IRI.
    ///
    /// # Errors
    ///
    /// The errors of an engine write.
    // @tg: implements:: [[openspec:memory-fork#The parent records forks as history]]
    pub fn record_fork(
        &mut self,
        uuid: &str,
        label: Option<&str>,
        expires_ms: Option<i64>,
        at: Option<TxId>,
    ) -> Result<String> {
        let iri = fork_iri(uuid);
        let t = self.t();
        self.write_engine(
            t.oid(),
            Value::iri(vocab::SYS_FORKED_TO),
            Value::iri(iri.clone()),
            Valid::ALWAYS,
        )?;
        if let Some(l) = label {
            self.write_engine(
                Value::iri(iri.clone()),
                Value::iri(vocab::SYS_FORK_LABEL),
                Value::str(l),
                Valid::ALWAYS,
            )?;
        }
        if let Some(ms) = expires_ms {
            self.write_engine(
                Value::iri(iri.clone()),
                Value::iri(vocab::SYS_FORK_EXPIRES),
                Value::DateTime { ms, tz: None },
                Valid::ALWAYS,
            )?;
        }
        if let Some(r) = at {
            self.write_engine(
                Value::iri(iri.clone()),
                Value::iri(vocab::SYS_FORKED_AT),
                r.oid(),
                Valid::ALWAYS,
            )?;
        }
        Ok(iri)
    }

    /// Records that the fork with this UUID was thrown away:
    /// `(fork sys:discarded true)`.
    ///
    /// # Errors
    ///
    /// The errors of an engine write.
    pub fn record_discard(&mut self, uuid: &str) -> Result<()> {
        self.write_engine(
            Value::iri(fork_iri(uuid)),
            Value::iri(vocab::SYS_DISCARDED),
            Value::Bool(true),
            Valid::ALWAYS,
        )
        .map(|_| ())
    }
}

/// Formats 16 random bytes as a version-4 UUID (RFC 9562): lower-case, hyphenated.
///
/// The caller supplies the randomness, so `tm-core` needs no random-number crate;
/// SQLite builds its UUIDs from `randomblob` in the format-6 column default.
///
/// ```
/// let u = tm_core::lineage::uuid_v4([0xff; 16]);
/// assert_eq!(u, "ffffffff-ffff-4fff-bfff-ffffffffffff");
/// ```
pub fn uuid_v4(mut b: [u8; 16]) -> String {
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_round_trip() {
        let id = LineageRow::identity(uuid_v4([7; 16]), 1_700_000_000_000);
        assert_eq!(LineageRow::decode(&id.encode()).unwrap(), id);
        let parent = LineageRow {
            uuid: uuid_v4([9; 16]),
            created_instant: -5,
            fork_t: Some(40),
            base_t: Some(0),
            hw_stmt: Some(i64::MAX),
            hw_node: None,
            hw_bnode: Some(3),
        };
        assert_eq!(LineageRow::decode(&parent.encode()).unwrap(), parent);
        assert!(LineageRow::decode(&[0; 3]).is_err());
    }

    #[test]
    fn uuid_has_version_and_variant() {
        let u = uuid_v4([0; 16]);
        assert_eq!(u, "00000000-0000-4000-8000-000000000000");
    }

    #[test]
    fn roles_parse() {
        for r in [Role::SelfRow, Role::Parent] {
            assert_eq!(Role::parse(r.as_str()), Some(r));
        }
        assert_eq!(Role::parse("other"), None);
    }
}
