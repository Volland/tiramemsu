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
use crate::vocab;
use crate::Valid;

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
        [
            self.fork_t,
            self.base_t,
            self.hw_stmt,
            self.hw_node,
            self.hw_bnode,
        ]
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

/// The IRI of a contributing child transaction in the parent's provenance
/// statements: `urn:tiramemsu:fork:<uuid>/tx/<child_t>`.
pub fn source_tx_iri(uuid: &str, child_t: i64) -> String {
    format!("{}{uuid}/tx/{child_t}", vocab::FORK_IRI_PREFIX)
}

/// Parses a source transaction IRI back into `(fork_uuid, child_t)`.
pub fn parse_source_tx_iri(iri: &str) -> Option<(&str, i64)> {
    let rest = iri.strip_prefix(vocab::FORK_IRI_PREFIX)?;
    let (uuid, t_str) = rest.split_once("/tx/")?;
    let t = t_str.parse::<i64>().ok()?;
    Some((uuid, t))
}

/// The UUID of a fork IRI, or `None` when `iri` is not one (excludes `/tx/` IRIs).
pub fn fork_uuid(iri: &str) -> Option<&str> {
    let rest = iri.strip_prefix(vocab::FORK_IRI_PREFIX)?;
    if rest.contains('/') {
        None
    } else {
        Some(rest)
    }
}

/// Which kind of allocated id a `merge_map` or `rebase_map` row maps.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum MapKind {
    /// Statement eid (`STMT`).
    Stmt = 0,
    /// Anonymous node (`NODE`).
    Node = 1,
    /// Blank node (`BNODE`).
    BNode = 2,
}

impl MapKind {
    /// Stored integer code.
    pub fn as_i64(self) -> i64 {
        self as u8 as i64
    }

    /// Decodes from stored integer code.
    pub fn from_i64(v: i64) -> Option<MapKind> {
        match v {
            0 => Some(MapKind::Stmt),
            1 => Some(MapKind::Node),
            2 => Some(MapKind::BNode),
            _ => None,
        }
    }
}

/// One row of `merge_map`: maps a child-new statement, node or blank node id
/// (full ObjectId raw) to its parent id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeMapRow {
    /// Fork UUID.
    pub fork: String,
    /// Mapped id kind.
    pub kind: MapKind,
    /// Child ObjectId raw.
    pub child_id: i64,
    /// Parent ObjectId raw.
    pub parent_id: i64,
}

/// What operation a `merge_source` row records.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum MergeSourceOp {
    /// The statement was inserted by this merge-back.
    Insert = 0,
    /// The statement's content was already live in the parent and mapped.
    Existing = 1,
    /// The statement was retracted by this merge-back.
    Retract = 2,
}

impl MergeSourceOp {
    /// Stored integer code.
    pub fn as_i64(self) -> i64 {
        self as u8 as i64
    }

    /// Decodes from stored integer code.
    pub fn from_i64(v: i64) -> Option<MergeSourceOp> {
        match v {
            0 => Some(MergeSourceOp::Insert),
            1 => Some(MergeSourceOp::Existing),
            2 => Some(MergeSourceOp::Retract),
            _ => None,
        }
    }

    /// Stable wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            MergeSourceOp::Insert => "insert",
            MergeSourceOp::Existing => "existing",
            MergeSourceOp::Retract => "retract",
        }
    }
}

/// One row of `merge_source`: append-only provenance of a merged statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeSourceRow {
    /// Parent statement eid raw.
    pub eid: i64,
    /// Parent merge transaction number.
    pub merge_t: i64,
    /// Whether the merge inserted, matched existing, or retracted `eid`.
    pub op: MergeSourceOp,
    /// Fork UUID (original author fork for rebased forks).
    pub fork: String,
    /// Child statement eid raw.
    pub child_eid: i64,
    /// Child transaction number.
    pub child_t: i64,
    /// Child transaction instant (epoch milliseconds).
    pub child_instant: i64,
}

/// One row of `rebase_map`: maps an old fork's id to its new id in a rebased fork.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebaseMapRow {
    /// Earlier fork UUID.
    pub fork: String,
    /// Mapped id kind.
    pub kind: MapKind,
    /// Old ObjectId raw.
    pub old_id: i64,
    /// New ObjectId raw.
    pub new_id: i64,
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

    /// Records the origin number given to a peer: `(fork sys:peerOrigin n)`.
    ///
    /// # Errors
    ///
    /// The errors of an engine write.
    // @tg: implements:: [[openspec:memory-merge#Peers take origin numbers from their parent]]
    pub fn record_peer_origin(&mut self, uuid: &str, origin: u16) -> Result<()> {
        self.write_engine(
            Value::iri(fork_iri(uuid)),
            Value::iri(vocab::SYS_PEER_ORIGIN),
            Value::Int(i64::from(origin)),
            Valid::ALWAYS,
        )
        .map(|_| ())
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

    /// Records a pending merge-back request payload on `uuid`, replacing any
    /// earlier live request or decline for that fork.
    pub fn record_merge_request(&mut self, uuid: &str, payload: &str) -> Result<()> {
        let f_iri = fork_iri(uuid);
        if let Some(f_id) = self.lookup(&Value::iri(&f_iri))? {
            for pred_iri in [vocab::SYS_MERGE_REQUESTED, vocab::SYS_MERGE_DECLINED] {
                if let Some(p_id) = self.lookup(&Value::iri(pred_iri))? {
                    for r in self.live_rows(Some(f_id), Some(p_id), None)? {
                        let eid = crate::Eid::from_oid(crate::ObjectId::from_raw(r.eid))
                            .unwrap_or(crate::Eid::new(0));
                        self.retract_merged(eid, crate::RetKind::Explicit)?;
                    }
                }
            }
        }
        self.write_engine(
            Value::iri(f_iri),
            Value::iri(vocab::SYS_MERGE_REQUESTED),
            Value::str(payload),
            Valid::ALWAYS,
        )
        .map(|_| ())
    }

    /// Records a merge-back decline with `reason` on `uuid`, clearing any
    /// pending request or earlier decline.
    pub fn record_merge_decline(&mut self, uuid: &str, reason: &str) -> Result<()> {
        let f_iri = fork_iri(uuid);
        if let Some(f_id) = self.lookup(&Value::iri(&f_iri))? {
            for pred_iri in [vocab::SYS_MERGE_REQUESTED, vocab::SYS_MERGE_DECLINED] {
                if let Some(p_id) = self.lookup(&Value::iri(pred_iri))? {
                    for r in self.live_rows(Some(f_id), Some(p_id), None)? {
                        let eid = crate::Eid::from_oid(crate::ObjectId::from_raw(r.eid))
                            .unwrap_or(crate::Eid::new(0));
                        self.retract_merged(eid, crate::RetKind::Explicit)?;
                    }
                }
            }
        }
        self.write_engine(
            Value::iri(f_iri),
            Value::iri(vocab::SYS_MERGE_DECLINED),
            Value::str(reason),
            Valid::ALWAYS,
        )
        .map(|_| ())
    }

    /// Records a rebase in the parent: `(tx sys:forkedTo new)`, moves `label`
    /// and `expires_ms` onto `new`, records `(new sys:rebasedFrom old)` with
    /// `(rebased_from_eid sys:forkedAt old_t)`, and clears any pending
    /// `sys:mergeRequested` on `old`.
    ///
    /// # Errors
    ///
    /// The errors of an engine write.
    // @tg: implements:: [[openspec:memory-rebase#Lineage records the rebase]]
    pub fn record_rebase(
        &mut self,
        new_uuid: &str,
        old_uuid: &str,
        old_t: u64,
        label: Option<&str>,
        expires_ms: Option<i64>,
    ) -> Result<String> {
        let new_iri = self.record_fork(new_uuid, label, expires_ms, None)?;
        let old_iri = fork_iri(old_uuid);
        let rf_eid = self.write_engine(
            Value::iri(new_iri.clone()),
            Value::iri(vocab::SYS_REBASED_FROM),
            Value::iri(old_iri.clone()),
            Valid::ALWAYS,
        )?;
        self.write_engine(
            rf_eid,
            Value::iri(vocab::SYS_FORKED_AT),
            Value::Int(old_t as i64),
            Valid::ALWAYS,
        )?;
        // Clear any pending merge request for the old fork.
        if let (Some(old_id), Some(req_p)) = (
            self.lookup(&Value::iri(&old_iri))?,
            self.lookup(&Value::iri(vocab::SYS_MERGE_REQUESTED))?,
        ) {
            for r in self.live_rows(Some(old_id), Some(req_p), None)? {
                if let Some(eid) = crate::Eid::from_oid(crate::ObjectId::from_raw(r.eid)) {
                    self.retract_merged(eid, crate::RetKind::Explicit)?;
                }
            }
        }
        Ok(new_iri)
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
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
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
