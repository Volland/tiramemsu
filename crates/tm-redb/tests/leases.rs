//! The `lease` table in the redb layout (OpenSpec change `add-volatile-leases`).

use redb::{Database, ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition};
use tm_redb::{RedbOptions, RedbStore, LAYOUT};

const INFO: TableDefinition<&str, &str> = TableDefinition::new("info");
const META: TableDefinition<&str, i64> = TableDefinition::new("meta");
const LEASE: TableDefinition<&[u8], &[u8; 24]> = TableDefinition::new("lease");

// A layout-4 file (format 9, before leases) is upgraded on open: it gains the
// `lease` table, the logical format moves to 10 and the layout marker to 5.
// @tg: verifies:: [[openspec:storage-format#Format 10 adds the lease table#Layout 4 redb file upgrades]]
#[test]
fn layout_four_gains_the_lease_table() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("old.redb");
    drop(RedbStore::create(&p, RedbOptions::default()).unwrap());
    {
        let db = Database::create(&p).unwrap();
        let w = db.begin_write().unwrap();
        w.delete_table(LEASE).unwrap();
        w.open_table(INFO).unwrap().insert("layout", "4").unwrap();
        w.open_table(META)
            .unwrap()
            .insert("format_version", 9)
            .unwrap();
        w.commit().unwrap();
    }
    drop(RedbStore::open(&p, RedbOptions::default()).unwrap());
    let db = Database::open(&p).unwrap();
    let r = db.begin_read().unwrap();
    assert_eq!(
        r.open_table(INFO)
            .unwrap()
            .get("layout")
            .unwrap()
            .unwrap()
            .value(),
        LAYOUT
    );
    assert_eq!(LAYOUT, "5");
    assert_eq!(
        r.open_table(META)
            .unwrap()
            .get("format_version")
            .unwrap()
            .unwrap()
            .value(),
        tm_core::storage::FORMAT_VERSION
    );
    assert!(r.open_table(LEASE).unwrap().is_empty().unwrap());
}
