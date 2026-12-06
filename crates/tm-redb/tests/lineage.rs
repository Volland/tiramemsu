//! File identity in the redb layout (OpenSpec change `add-memory-fork`, task 1.2).

use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use tm_core::Role;
use tm_redb::{RedbOptions, RedbStore, LAYOUT};

const INFO: TableDefinition<&str, &str> = TableDefinition::new("info");
const META: TableDefinition<&str, i64> = TableDefinition::new("meta");
const LINEAGE: TableDefinition<&str, &[u8]> = TableDefinition::new("lineage");

fn layout(path: &std::path::Path) -> String {
    let db = Database::open(path).unwrap();
    let r = db.begin_read().unwrap();
    let t = r.open_table(INFO).unwrap();
    let v = t.get("layout").unwrap().unwrap().value().to_string();
    v
}

// A new redb file is layout 2 and has a `self` identity and no parent record.
// @tg: verifies:: [[openspec:memory-fork#Every file has an identity]] {level: integration}
#[test]
fn new_file_has_an_identity() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("a.redb");
    let a = RedbStore::create(&p, RedbOptions::default()).unwrap();
    let id = a.lineage(Role::SelfRow).unwrap().expect("self row");
    assert_eq!(id.uuid.len(), 36);
    assert_eq!(id.uuid.as_bytes()[14], b'4');
    assert!(a.lineage(Role::Parent).unwrap().is_none());
    drop(a);
    assert_eq!(layout(&p), LAYOUT);
    // two files, two identities
    let b = RedbStore::create(&d.path().join("b.redb"), RedbOptions::default()).unwrap();
    assert_ne!(b.lineage(Role::SelfRow).unwrap().unwrap().uuid, id.uuid);
    // the identity survives a reopen
    let again = RedbStore::open(&p, RedbOptions::default()).unwrap();
    assert_eq!(again.lineage(Role::SelfRow).unwrap().unwrap().uuid, id.uuid);
}

// A layout-1 file is upgraded on open: it gains an identity, the logical format
// moves to the current one, and the layout marker says 2.
// @tg: verifies:: [[openspec:memory-fork#Every file has an identity]] {level: integration}
#[test]
fn layout_one_is_upgraded_on_open() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("old.redb");
    drop(RedbStore::create(&p, RedbOptions::default()).unwrap());
    // make it look like a layout-1 file written by an earlier release
    {
        let db = Database::create(&p).unwrap();
        let w = db.begin_write().unwrap();
        w.delete_table(LINEAGE).unwrap();
        w.open_table(INFO).unwrap().insert("layout", "1").unwrap();
        w.open_table(META)
            .unwrap()
            .insert("format_version", 5)
            .unwrap();
        w.commit().unwrap();
    }
    assert_eq!(layout(&p), "1");
    let s = RedbStore::open(&p, RedbOptions::default()).unwrap();
    assert!(s.lineage(Role::SelfRow).unwrap().is_some());
    drop(s);
    assert_eq!(layout(&p), LAYOUT);
    let db = Database::open(&p).unwrap();
    let r = db.begin_read().unwrap();
    let v = r
        .open_table(META)
        .unwrap()
        .get("format_version")
        .unwrap()
        .unwrap()
        .value();
    assert_eq!(v, tm_core::storage::FORMAT_VERSION);
}

// An unknown layout is refused, not guessed at.
#[test]
fn unknown_layout_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("new.redb");
    drop(RedbStore::create(&p, RedbOptions::default()).unwrap());
    {
        let db = Database::create(&p).unwrap();
        let w = db.begin_write().unwrap();
        w.open_table(INFO).unwrap().insert("layout", "9").unwrap();
        w.commit().unwrap();
    }
    let e = RedbStore::open(&p, RedbOptions::default()).err().unwrap();
    assert!(
        matches!(e, tm_core::Error::FormatVersion { found: 9, .. }),
        "{e}"
    );
}
