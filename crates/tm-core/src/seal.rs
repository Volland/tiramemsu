//! Crypto-shredding: sealed values, per-subject keys and erasure.
//!
//! The literal objects of `sys:sensitive` predicates are stored encrypted with
//! AES-SIV (RFC 5297, deterministic) under the key of their data subject, with the
//! predicate as associated data. Erasing a subject destroys its key, so every row
//! stays and the sealed values stop being readable ([`Value::Erased`]).
//!
//! A sealed dictionary term (`Tag::Sealed`, tag 15) has the lexical form
//! `<subject>.<generation>.<predicate>:<base64 ciphertext>`: the ids are raw
//! ObjectIds. Naming the predicate in the term lets a context-free decode find
//! everything it needs; the predicate is also the associated data, so a term whose
//! predicate is edited no longer authenticates.

// @lat: [[time-model#Erasure]]

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use crate::error::{Error, Position, Result};
use crate::exec::{Executor, SqlValue};
use crate::id::ObjectId;
use crate::value::{self, Value};

/// Whether this build has the `sealing` feature (AES-SIV, AES-KW, zeroize).
pub const BUILT: bool = cfg!(feature = "sealing");

/// Length of a sealing key in bytes (AES-256-SIV takes a 512-bit key).
pub const KEY_LEN: usize = 64;

/// Length of the key-encryption key in bytes (AES-256 key wrap).
pub const KEK_LEN: usize = 32;

/// The length of a wrapped key: the key plus the 8-byte AES-KW integrity block.
pub const WRAPPED_KEY_LEN: usize = KEY_LEN + 8;

/// Where keys live outside the file (OS keychain, KMS, HSM).
///
/// With a provider, `seal_key` holds only the reference returned by [`create`]
/// and never the key bytes. `fetch` may fail while the provider is down; reading
/// the affected values then fails with `KeyUnavailable` and everything else keeps
/// working.
///
/// [`create`]: KeyProvider::create
pub trait KeyProvider: Send + Sync {
    /// Creates a key for `subject` (its IRI or skolem form, for the provider's
    /// own audit) and returns `(reference, key)`. The key is [`KEY_LEN`] bytes.
    fn create(&self, subject: &str) -> Result<(String, Vec<u8>)>;
    /// Returns the key stored under `reference`.
    fn fetch(&self, reference: &str) -> Result<Vec<u8>>;
    /// Destroys the key stored under `reference`, irrecoverably.
    fn destroy(&self, reference: &str) -> Result<()>;
}

/// The outcome of looking a key up.
#[derive(Clone)]
pub enum KeyState {
    /// The key is live.
    Live(Arc<Key>),
    /// The key was destroyed by an erase transaction.
    Destroyed,
}

/// A sealing key. The bytes are zeroized when the last reference is dropped.
pub struct Key(Zeroing);

impl Key {
    fn new(bytes: Vec<u8>) -> Result<Key> {
        if bytes.len() != KEY_LEN {
            return Err(unavailable(format!(
                "a sealing key must be {KEY_LEN} bytes, got {}",
                bytes.len()
            )));
        }
        Ok(Key(Zeroing::new(bytes)))
    }

    fn bytes(&self) -> &[u8] {
        self.0.as_slice()
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(..)")
    }
}

/// A byte buffer wiped when dropped (a no-op wrapper without the `sealing` feature).
struct Zeroing(Vec<u8>);

impl Zeroing {
    fn new(v: Vec<u8>) -> Zeroing {
        Zeroing(v)
    }
    fn as_slice(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Zeroing {
    fn drop(&mut self) {
        #[cfg(feature = "sealing")]
        zeroize::Zeroize::zeroize(&mut self.0);
        #[cfg(not(feature = "sealing"))]
        self.0.fill(0);
    }
}

fn unavailable(reason: impl Into<String>) -> Error {
    Error::KeyUnavailable {
        reason: reason.into(),
    }
}

#[derive(Default)]
struct State {
    live: HashMap<(i64, i64), Arc<Key>>,
    destroyed: HashSet<(i64, i64)>,
}

/// The key manager of one database: the key-encryption key, the optional
/// provider, and a cache of live keys shared by the writer and every reader.
pub struct SealKeys {
    enabled: bool,
    kek: Option<Zeroing>,
    provider: Option<Arc<dyn KeyProvider>>,
    state: Mutex<State>,
}

impl std::fmt::Debug for SealKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealKeys")
            .field("enabled", &self.enabled)
            .field("wrapped", &self.kek.is_some())
            .field("provider", &self.provider.is_some())
            .finish()
    }
}

/// A key row of `seal_key`.
pub struct KeyRow {
    /// The raw or wrapped key bytes; `None` when held by a provider or destroyed.
    pub key: Option<Vec<u8>>,
    /// The provider's reference, for a key held outside the file.
    pub provider_ref: Option<String>,
    /// True once the key was destroyed.
    pub destroyed: bool,
}

/// Where a key manager keeps its key rows: the `seal_key` table of a SQLite file
/// ([`SqlKeys`]) or of a storage-trait store.
pub trait KeyRows {
    /// The row `(subject, generation)`.
    fn row(&mut self, subject: i64, generation: i64) -> Result<Option<KeyRow>>;
    /// The newest generation of `subject` and whether it was destroyed.
    fn latest(&mut self, subject: i64) -> Result<Option<(i64, bool)>>;
    /// The generation of `subject` that is live, with its provider reference.
    fn live(&mut self, subject: i64) -> Result<Option<(i64, Option<String>)>>;
    /// Stores a new key row.
    fn insert(
        &mut self,
        subject: i64,
        generation: i64,
        key: Option<&[u8]>,
        provider_ref: Option<&str>,
        created_t: i64,
    ) -> Result<()>;
    /// Overwrites the key of a live row with nothing and records the transaction.
    fn destroy(&mut self, subject: i64, generation: i64, t: i64) -> Result<()>;
    /// [`KEY_LEN`] random bytes.
    fn random_key(&mut self) -> Result<Vec<u8>>;
}

/// [`KeyRows`] over a SQLite connection.
pub struct SqlKeys<'a>(pub &'a mut dyn Executor);

impl KeyRows for SqlKeys<'_> {
    fn row(&mut self, subject: i64, generation: i64) -> Result<Option<KeyRow>> {
        let r = self.0.first_row(
            "SELECT key, provider_ref, destroyed_t FROM seal_key WHERE subject = ?1 AND generation = ?2",
            &[SqlValue::Integer(subject), SqlValue::Integer(generation)],
        )?;
        Ok(r.map(|r| KeyRow {
            key: r[0].as_blob().map(<[u8]>::to_vec),
            provider_ref: r[1].as_str().map(str::to_string),
            destroyed: !r[2].is_null(),
        }))
    }

    fn latest(&mut self, subject: i64) -> Result<Option<(i64, bool)>> {
        let r = self.0.first_row(
            "SELECT generation, destroyed_t IS NOT NULL FROM seal_key WHERE subject = ?1 \
             ORDER BY generation DESC LIMIT 1",
            &[SqlValue::Integer(subject)],
        )?;
        Ok(r.map(|r| (r[0].as_i64().unwrap_or(1), r[1].as_i64() == Some(1))))
    }

    fn live(&mut self, subject: i64) -> Result<Option<(i64, Option<String>)>> {
        let r = self.0.first_row(
            "SELECT generation, provider_ref FROM seal_key WHERE subject = ?1 \
             AND destroyed_t IS NULL",
            &[SqlValue::Integer(subject)],
        )?;
        Ok(r.map(|r| {
            (
                r[0].as_i64().unwrap_or(1),
                r[1].as_str().map(str::to_string),
            )
        }))
    }

    fn insert(
        &mut self,
        subject: i64,
        generation: i64,
        key: Option<&[u8]>,
        provider_ref: Option<&str>,
        created_t: i64,
    ) -> Result<()> {
        self.0.execute(
            "INSERT INTO seal_key(subject, generation, key, provider_ref, created_t) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            &[
                SqlValue::Integer(subject),
                SqlValue::Integer(generation),
                key.map_or(SqlValue::Null, |k| SqlValue::Blob(k.to_vec())),
                provider_ref.map_or(SqlValue::Null, SqlValue::from),
                SqlValue::Integer(created_t),
            ],
        )?;
        Ok(())
    }

    fn destroy(&mut self, subject: i64, generation: i64, t: i64) -> Result<()> {
        self.0.execute(
            "UPDATE seal_key SET key = NULL, destroyed_t = ?3 WHERE subject = ?1 AND generation = ?2",
            &[
                SqlValue::Integer(subject),
                SqlValue::Integer(generation),
                SqlValue::Integer(t),
            ],
        )?;
        Ok(())
    }

    fn random_key(&mut self) -> Result<Vec<u8>> {
        random_key(self.0)
    }
}

/// [`KeyRows`] over a writable storage-trait store.
pub struct StoreKeys<'a>(pub &'a mut dyn crate::store::WriteStore);

impl KeyRows for StoreKeys<'_> {
    fn row(&mut self, subject: i64, generation: i64) -> Result<Option<KeyRow>> {
        self.0.seal_key_row(subject, generation)
    }
    fn latest(&mut self, subject: i64) -> Result<Option<(i64, bool)>> {
        self.0.seal_key_latest(subject)
    }
    fn live(&mut self, subject: i64) -> Result<Option<(i64, Option<String>)>> {
        self.0.seal_key_live(subject)
    }
    fn insert(
        &mut self,
        subject: i64,
        generation: i64,
        key: Option<&[u8]>,
        provider_ref: Option<&str>,
        created_t: i64,
    ) -> Result<()> {
        self.0
            .insert_seal_key(subject, generation, key, provider_ref, created_t)
    }
    fn destroy(&mut self, subject: i64, generation: i64, t: i64) -> Result<()> {
        self.0.destroy_seal_key(subject, generation, t)
    }
    fn random_key(&mut self) -> Result<Vec<u8>> {
        self.0.random_bytes(KEY_LEN)
    }
}

/// [`KeyRows`] over a read-only store: enough to unseal, never to create or destroy.
pub struct ReadKeys<'a>(pub &'a dyn crate::store::ReadStore);

impl KeyRows for ReadKeys<'_> {
    fn row(&mut self, subject: i64, generation: i64) -> Result<Option<KeyRow>> {
        self.0.seal_key_row(subject, generation)
    }
    fn latest(&mut self, subject: i64) -> Result<Option<(i64, bool)>> {
        self.0.seal_key_latest(subject)
    }
    fn live(&mut self, subject: i64) -> Result<Option<(i64, Option<String>)>> {
        self.0.seal_key_live(subject)
    }
    fn insert(&mut self, _: i64, _: i64, _: Option<&[u8]>, _: Option<&str>, _: i64) -> Result<()> {
        Err(Error::unsupported(
            "creating a sealing key in a read-only snapshot",
        ))
    }
    fn destroy(&mut self, _: i64, _: i64, _: i64) -> Result<()> {
        Err(Error::unsupported(
            "destroying a sealing key in a read-only snapshot",
        ))
    }
    fn random_key(&mut self) -> Result<Vec<u8>> {
        Err(Error::unsupported(
            "creating a sealing key in a read-only snapshot",
        ))
    }
}

/// A key row of `seal_key` as the manager reads it.
type Row = KeyRow;

impl SealKeys {
    /// A key manager with no key-encryption key and no provider: keys live raw in
    /// the file.
    pub fn new() -> SealKeys {
        SealKeys {
            enabled: true,
            kek: None,
            provider: None,
            state: Mutex::new(State::default()),
        }
    }

    /// A key manager with a key-encryption key (keys are stored wrapped) and/or a
    /// provider (keys are stored outside the file).
    ///
    /// # Errors
    ///
    /// `KeyUnavailable` when `kek` is not [`KEK_LEN`] bytes.
    pub fn with(kek: Option<Vec<u8>>, provider: Option<Arc<dyn KeyProvider>>) -> Result<SealKeys> {
        if let Some(k) = &kek {
            if k.len() != KEK_LEN {
                return Err(unavailable(format!(
                    "the key-encryption key must be {KEK_LEN} bytes, got {}",
                    k.len()
                )));
            }
        }
        Ok(SealKeys {
            enabled: true,
            kek: kek.map(Zeroing::new),
            provider,
            state: Mutex::new(State::default()),
        })
    }

    /// A key manager with sealing switched off (`OpenOptions::sealing = false`):
    /// sealing or unsealing a value fails with `MissingCapability("sealing")`,
    /// while everything else works.
    pub fn disabled() -> SealKeys {
        SealKeys {
            enabled: false,
            ..SealKeys::new()
        }
    }

    /// Whether sealing is available (the `sealing` feature is built in and was not
    /// switched off).
    pub fn is_enabled(&self) -> bool {
        self.enabled && BUILT
    }

    fn require_enabled(&self) -> Result<()> {
        if self.is_enabled() {
            return Ok(());
        }
        Err(Error::MissingCapability {
            capability: "sealing".to_string(),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Looks the key `(subject, generation)` up: the cache first, then the file
    /// (unwrapping it, or fetching it from the provider).
    ///
    /// # Errors
    ///
    /// `KeyUnavailable` when the key is wrapped and no key-encryption key was
    /// given, is external and no provider was given, or the provider fails, and
    /// `InvalidTerm` when no such key exists.
    pub fn key(&self, rows: &mut dyn KeyRows, subject: i64, generation: i64) -> Result<KeyState> {
        self.require_enabled()?;
        {
            let st = self.state();
            if st.destroyed.contains(&(subject, generation)) {
                return Ok(KeyState::Destroyed);
            }
            if let Some(k) = st.live.get(&(subject, generation)) {
                return Ok(KeyState::Live(k.clone()));
            }
        }
        let row = rows
            .row(subject, generation)?
            .ok_or_else(|| Error::InvalidTerm {
                position: Position::Value,
                reason: format!("no sealing key for subject {subject} generation {generation}"),
            })?;
        if row.destroyed {
            self.state().destroyed.insert((subject, generation));
            return Ok(KeyState::Destroyed);
        }
        let key = Arc::new(self.load(&row)?);
        let mut st = self.state();
        if st.destroyed.contains(&(subject, generation)) {
            return Ok(KeyState::Destroyed);
        }
        st.live.insert((subject, generation), key.clone());
        Ok(KeyState::Live(key))
    }

    fn load(&self, row: &Row) -> Result<Key> {
        if let Some(r) = &row.provider_ref {
            let p = self.provider.as_ref().ok_or_else(|| {
                unavailable("the key is held by a key provider and none was given")
            })?;
            return Key::new(p.fetch(r)?);
        }
        let stored = row
            .key
            .as_deref()
            .ok_or_else(|| unavailable("the key row holds no key"))?;
        match (stored.len(), &self.kek) {
            (KEY_LEN, None) => Key::new(stored.to_vec()),
            (KEY_LEN, Some(_)) => Err(unavailable(
                "the key is stored raw but a key-encryption key was given",
            )),
            (WRAPPED_KEY_LEN, Some(kek)) => Key::new(unwrap_key(kek.as_slice(), stored)?),
            (WRAPPED_KEY_LEN, None) => Err(unavailable(
                "the key is wrapped and no key-encryption key was given",
            )),
            (n, _) => Err(unavailable(format!("a stored key of {n} bytes"))),
        }
    }

    /// The current live key of `subject`, creating generation 1, or the generation
    /// after the last destroyed one, when none is live. Returns `(generation, key)`.
    ///
    /// # Errors
    ///
    /// `KeyUnavailable` as for [`SealKeys::key`], or when the provider cannot
    /// create a key.
    pub fn current(
        &self,
        rows: &mut dyn KeyRows,
        subject: ObjectId,
        t: i64,
    ) -> Result<(i64, Arc<Key>)> {
        self.require_enabled()?;
        let s = subject.raw();
        let next = match rows.latest(s)? {
            Some((g, false)) => {
                return match self.key(rows, s, g)? {
                    KeyState::Live(k) => Ok((g, k)),
                    KeyState::Destroyed => Err(unavailable("the current key was destroyed")),
                };
            }
            Some((g, true)) => g + 1,
            None => 1,
        };
        let (stored, provider_ref, key) = if let Some(p) = &self.provider {
            let (r, bytes) = p.create(&format!("{subject}"))?;
            (None, Some(r), Key::new(bytes)?)
        } else {
            let bytes = rows.random_key()?;
            let stored = match &self.kek {
                Some(kek) => wrap_key(kek.as_slice(), &bytes)?,
                None => bytes.clone(),
            };
            (Some(stored), None, Key::new(bytes)?)
        };
        rows.insert(s, next, stored.as_deref(), provider_ref.as_deref(), t)?;
        let key = Arc::new(key);
        self.state().live.insert((s, next), key.clone());
        Ok((next, key))
    }

    /// Destroys the live key of `subject` in the running transaction: the key
    /// bytes become NULL, `destroyed_t` is set to `t`, and the provider's `destroy`
    /// runs. Returns the destroyed `(generation)`, or `None` when the subject has
    /// no live key. The key leaves the cache, but readers keep treating it as live
    /// until [`SealKeys::confirm_destroyed`] runs after the commit.
    ///
    /// # Errors
    ///
    /// `KeyUnavailable` when the provider's `destroy` fails.
    pub fn destroy(
        &self,
        rows: &mut dyn KeyRows,
        subject: ObjectId,
        t: i64,
    ) -> Result<Option<i64>> {
        self.require_enabled()?;
        let s = subject.raw();
        let Some((generation, provider_ref)) = rows.live(s)? else {
            return Ok(None);
        };
        if let Some(reference) = provider_ref.as_deref() {
            let p = self.provider.as_ref().ok_or_else(|| {
                unavailable("the key is held by a key provider and none was given")
            })?;
            p.destroy(reference)?;
        }
        rows.destroy(s, generation, t)?;
        self.state().live.remove(&(s, generation));
        Ok(Some(generation))
    }

    /// Records, after the erase transaction committed, that the key is destroyed,
    /// so no reader serves it from a stale snapshot.
    pub fn confirm_destroyed(&self, subject: ObjectId, generation: i64) {
        let mut st = self.state();
        st.live.remove(&(subject.raw(), generation));
        st.destroyed.insert((subject.raw(), generation));
    }

    /// Forgets every cached key, live or destroyed (used when a transaction is
    /// rolled back after keys were created in it).
    pub fn clear_cache(&self) {
        let mut st = self.state();
        st.live.clear();
        st.destroyed.clear();
    }

    /// Seals `v`, a literal, for `subject` under `predicate` in the running
    /// transaction `t`, and returns the lexical form of the `SEALED` term.
    ///
    /// # Errors
    ///
    /// `InvalidTerm` when `v` is not a literal; `KeyUnavailable` and
    /// `MissingCapability("sealing")` as for the key and the build.
    pub fn seal(
        &self,
        rows: &mut dyn KeyRows,
        subject: ObjectId,
        predicate: ObjectId,
        v: &Value,
        t: i64,
    ) -> Result<String> {
        let plain = plain_bytes(v)?;
        let (generation, key) = self.current(rows, subject, t)?;
        let ct = encrypt(key.bytes(), predicate, &plain.0)?;
        Ok(format!(
            "{}.{generation}.{}:{}",
            subject.raw(),
            predicate.raw(),
            base64_encode(&ct)
        ))
    }

    /// Decrypts the lexical form of a `SEALED` term: the value, or
    /// [`Value::Erased`] when its key was destroyed.
    ///
    /// # Errors
    ///
    /// `KeyUnavailable` when the key cannot be obtained, and `InvalidTerm` for a
    /// malformed term or one that does not authenticate.
    pub fn unseal(&self, rows: &mut dyn KeyRows, lex: &str) -> Result<Value> {
        let parsed = parse_lex(lex)?;
        match self.key(rows, parsed.subject, parsed.generation)? {
            KeyState::Destroyed => Ok(Value::Erased),
            KeyState::Live(key) => {
                let plain = decrypt(
                    key.bytes(),
                    ObjectId::from_raw(parsed.predicate),
                    &parsed.ct,
                )?;
                value_from_bytes(&plain.0)
            }
        }
    }
}

impl Default for SealKeys {
    fn default() -> Self {
        SealKeys::new()
    }
}

/// The parts of a sealed term's lexical form.
pub struct SealedLex {
    /// Raw ObjectId of the data subject.
    pub subject: i64,
    /// Key generation.
    pub generation: i64,
    /// Raw ObjectId of the predicate (the associated data).
    pub predicate: i64,
    ct: Vec<u8>,
}

/// Splits the lexical form of a `SEALED` term.
///
/// # Errors
///
/// `InvalidTerm` when it is not `<subject>.<generation>.<predicate>:<base64>`.
pub fn parse_lex(lex: &str) -> Result<SealedLex> {
    let bad = || Error::InvalidTerm {
        position: Position::Value,
        reason: "malformed sealed term".to_string(),
    };
    let (head, body) = lex.split_once(':').ok_or_else(bad)?;
    let mut it = head.split('.');
    let mut next = || {
        it.next()
            .and_then(|x| x.parse::<i64>().ok())
            .ok_or_else(bad)
    };
    let (subject, generation, predicate) = (next()?, next()?, next()?);
    Ok(SealedLex {
        subject,
        generation,
        predicate,
        ct: base64_decode(body).ok_or_else(bad)?,
    })
}

/// Whether the value can be sealed: a literal, not a node, statement or IRI.
pub fn is_sealable(v: &Value) -> bool {
    !matches!(
        v,
        Value::Iri(_)
            | Value::Node(_)
            | Value::BNode(_)
            | Value::Stmt(_)
            | Value::Tx(_)
            | Value::Erased
    )
}

/// Plaintext bytes that are wiped when dropped.
struct Plain(Vec<u8>);

impl Drop for Plain {
    fn drop(&mut self) {
        #[cfg(feature = "sealing")]
        zeroize::Zeroize::zeroize(&mut self.0);
        #[cfg(not(feature = "sealing"))]
        self.0.fill(0);
    }
}

const K_INT: u8 = 1;
const K_BOOL: u8 = 2;
const K_DATETIME: u8 = 3;
const K_DATE: u8 = 4;
const K_STR: u8 = 5;
const K_LANG: u8 = 6;
const K_TYPED: u8 = 7;
const K_DOUBLE: u8 = 8;
const K_DECIMAL: u8 = 9;

fn put_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

/// The canonical plaintext of a literal: one kind byte, then its fields.
fn plain_bytes(v: &Value) -> Result<Plain> {
    let mut out = Vec::new();
    match v.canonical() {
        Value::Int(i) => {
            out.push(K_INT);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Value::Bool(b) => out.extend_from_slice(&[K_BOOL, b as u8]),
        Value::DateTime { ms, tz } => {
            out.push(K_DATETIME);
            out.extend_from_slice(&ms.to_le_bytes());
            match tz {
                None => out.push(0),
                Some(m) => {
                    out.push(1);
                    out.extend_from_slice(&m.to_le_bytes());
                }
            }
        }
        Value::Date(d) => {
            out.push(K_DATE);
            out.extend_from_slice(&d.to_le_bytes());
        }
        Value::Str(s) => {
            out.push(K_STR);
            put_str(&mut out, &s);
        }
        Value::LangStr { lex, lang } => {
            out.push(K_LANG);
            put_str(&mut out, &lex);
            put_str(&mut out, &lang);
        }
        Value::Typed { lex, datatype } => {
            out.push(K_TYPED);
            put_str(&mut out, &lex);
            put_str(&mut out, &datatype);
        }
        Value::Double(x) => {
            out.push(K_DOUBLE);
            put_str(&mut out, &value::canonical_double(x));
        }
        Value::Decimal(s) => {
            out.push(K_DECIMAL);
            put_str(&mut out, &s);
        }
        other => {
            return Err(Error::InvalidTerm {
                position: Position::Value,
                reason: format!("{other:?} is not a literal and cannot be sealed"),
            })
        }
    }
    Ok(Plain(out))
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.0.len() < n {
            return Err(corrupt());
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_le_bytes(
            self.take(8)?.try_into().map_err(|_| corrupt())?,
        ))
    }
    fn string(&mut self) -> Result<String> {
        let n = u32::from_le_bytes(self.take(4)?.try_into().map_err(|_| corrupt())?) as usize;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| corrupt())
    }
}

fn corrupt() -> Error {
    Error::InvalidTerm {
        position: Position::Value,
        reason: "a sealed value does not decode".to_string(),
    }
}

fn value_from_bytes(b: &[u8]) -> Result<Value> {
    let mut r = Reader(b);
    let kind = r.take(1)?[0];
    Ok(match kind {
        K_INT => Value::Int(r.i64()?),
        K_BOOL => Value::Bool(r.take(1)?[0] != 0),
        K_DATETIME => {
            let ms = r.i64()?;
            let tz = match r.take(1)?[0] {
                0 => None,
                _ => Some(i16::from_le_bytes(
                    r.take(2)?.try_into().map_err(|_| corrupt())?,
                )),
            };
            Value::DateTime { ms, tz }
        }
        K_DATE => Value::Date(r.i64()?),
        K_STR => Value::Str(r.string()?),
        K_LANG => Value::LangStr {
            lex: r.string()?,
            lang: r.string()?,
        },
        K_TYPED => Value::Typed {
            lex: r.string()?,
            datatype: r.string()?,
        },
        K_DOUBLE => Value::Double(value::parse_double(&r.string()?).unwrap_or(f64::NAN)),
        K_DECIMAL => Value::Decimal(r.string()?),
        _ => return Err(corrupt()),
    })
}

/// 64 random bytes from the database's own CSPRNG (`randomblob`).
fn random_key(exec: &mut dyn Executor) -> Result<Vec<u8>> {
    let r = exec
        .first_row("SELECT randomblob(64)", &[])?
        .and_then(|r| r[0].as_blob().map(<[u8]>::to_vec));
    match r {
        Some(b) if b.len() == KEY_LEN => Ok(b),
        _ => Err(unavailable("the host produced no random bytes")),
    }
}

#[cfg(feature = "sealing")]
fn encrypt(key: &[u8], predicate: ObjectId, plain: &[u8]) -> Result<Vec<u8>> {
    use aes_siv::aead::generic_array::GenericArray;
    use aes_siv::siv::Aes256Siv;
    use aes_siv::KeyInit;
    let mut c = Aes256Siv::new(GenericArray::from_slice(key));
    c.encrypt([predicate.raw().to_le_bytes()], plain)
        .map_err(|_| unavailable("encryption failed"))
}

#[cfg(feature = "sealing")]
fn decrypt(key: &[u8], predicate: ObjectId, ct: &[u8]) -> Result<Plain> {
    use aes_siv::aead::generic_array::GenericArray;
    use aes_siv::siv::Aes256Siv;
    use aes_siv::KeyInit;
    let mut c = Aes256Siv::new(GenericArray::from_slice(key));
    c.decrypt([predicate.raw().to_le_bytes()], ct)
        .map(Plain)
        .map_err(|_| Error::InvalidTerm {
            position: Position::Value,
            reason: "a sealed value does not authenticate".to_string(),
        })
}

#[cfg(feature = "sealing")]
fn wrap_key(kek: &[u8], key: &[u8]) -> Result<Vec<u8>> {
    use aes_kw::KwAes256;
    let kw = <KwAes256 as aes_kw::KeyInit>::new_from_slice(kek)
        .map_err(|_| unavailable("the key-encryption key is not a valid AES-256 key"))?;
    let mut buf = vec![0u8; key.len() + 8];
    kw.wrap_key(key, &mut buf)
        .map_err(|_| unavailable("the key could not be wrapped"))?;
    Ok(buf)
}

#[cfg(feature = "sealing")]
fn unwrap_key(kek: &[u8], wrapped: &[u8]) -> Result<Vec<u8>> {
    use aes_kw::KwAes256;
    let kw = <KwAes256 as aes_kw::KeyInit>::new_from_slice(kek)
        .map_err(|_| unavailable("the key-encryption key is not a valid AES-256 key"))?;
    let mut buf = vec![0u8; wrapped.len()];
    let n = kw
        .unwrap_key(wrapped, &mut buf)
        .map_err(|_| unavailable("the key-encryption key does not open this key"))?
        .len();
    buf.truncate(n);
    Ok(buf)
}

#[cfg(not(feature = "sealing"))]
fn missing() -> Error {
    Error::MissingCapability {
        capability: "sealing".to_string(),
    }
}

#[cfg(not(feature = "sealing"))]
fn encrypt(_: &[u8], _: ObjectId, _: &[u8]) -> Result<Vec<u8>> {
    Err(missing())
}

#[cfg(not(feature = "sealing"))]
fn decrypt(_: &[u8], _: ObjectId, _: &[u8]) -> Result<Plain> {
    Err(missing())
}

#[cfg(not(feature = "sealing"))]
fn wrap_key(_: &[u8], _: &[u8]) -> Result<Vec<u8>> {
    Err(missing())
}

#[cfg(not(feature = "sealing"))]
fn unwrap_key(_: &[u8], _: &[u8]) -> Result<Vec<u8>> {
    Err(missing())
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.as_bytes();
    if !s.len().is_multiple_of(4) {
        return None;
    }
    let val = |c: u8| B64.iter().position(|&x| x == c).map(|p| p as u32);
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    for c in s.chunks(4) {
        let pad = c.iter().rev().take_while(|&&x| x == b'=').count();
        if pad > 2 {
            return None;
        }
        let mut n = 0u32;
        for &x in &c[..4 - pad] {
            n = n << 6 | val(x)?;
        }
        n <<= 6 * pad as u32;
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(all(test, feature = "sealing"))]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for n in 0..40 {
            let b: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(base64_decode(&base64_encode(&b)).unwrap(), b, "{n}");
        }
        assert!(base64_decode("abc").is_none());
    }

    #[test]
    fn plaintext_round_trips_every_literal_kind() {
        for v in [
            Value::Int(-5),
            Value::Bool(true),
            Value::DateTime {
                ms: 1_700_000_000_000,
                tz: Some(120),
            },
            Value::DateTime { ms: 0, tz: None },
            Value::Date(-3),
            Value::str("a@x.org"),
            Value::LangStr {
                lex: "hej".into(),
                lang: "sv".into(),
            },
            Value::Typed {
                lex: "9".repeat(30),
                datatype: "http://www.w3.org/2001/XMLSchema#integer".into(),
            },
            Value::Double(2.5),
            Value::Decimal("1.50".into()),
        ] {
            let b = plain_bytes(&v).unwrap();
            assert_eq!(value_from_bytes(&b.0).unwrap(), v.canonical(), "{v:?}");
        }
        assert!(plain_bytes(&Value::iri("urn:x")).is_err());
    }

    #[test]
    fn siv_is_deterministic_and_bound_to_the_predicate() {
        let key = [7u8; KEY_LEN];
        let p = ObjectId::from_unsigned(crate::id::Tag::Iri, 5);
        let q = ObjectId::from_unsigned(crate::id::Tag::Iri, 6);
        let a = encrypt(&key, p, b"hello").unwrap();
        assert_eq!(a, encrypt(&key, p, b"hello").unwrap());
        assert_ne!(a, encrypt(&key, q, b"hello").unwrap());
        assert_eq!(decrypt(&key, p, &a).unwrap().0, b"hello");
        assert!(decrypt(&key, q, &a).is_err());
        assert!(decrypt(&[8u8; KEY_LEN], p, &a).is_err());
    }

    #[test]
    fn key_wrap_round_trips_and_needs_the_kek() {
        let kek = [3u8; KEK_LEN];
        let key = vec![9u8; KEY_LEN];
        let w = wrap_key(&kek, &key).unwrap();
        assert_eq!(w.len(), WRAPPED_KEY_LEN);
        assert_eq!(unwrap_key(&kek, &w).unwrap(), key);
        assert!(unwrap_key(&[4u8; KEK_LEN], &w).is_err());
    }

    #[test]
    fn lex_parses() {
        let l = parse_lex("12.3.40:AAAA").unwrap();
        assert_eq!((l.subject, l.generation, l.predicate), (12, 3, 40));
        assert!(parse_lex("12.3:AAAA").is_err());
        assert!(parse_lex("nope").is_err());
    }
}
