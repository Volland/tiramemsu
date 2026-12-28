## ADDED Requirements

### Requirement: Format 10 adds the lease table
Format 10 SHALL add the `lease` table, a WITHOUT ROWID STRICT table keyed by `(s, key)` holding `holder`, `claimed_at` and `expires_at`, migrated forward from format 9 without reading or writing any graph row. The redb layout 5 SHALL hold the same rows in a `lease` table, and a layout-4 file SHALL be upgraded in place on open with `meta.format_version` moving to 10.

#### Scenario: Format 9 file migrates
- **WHEN** a format-9 SQLite file without a `lease` table is opened
- **THEN** it is migrated to format 10 and a lease can be claimed in it

#### Scenario: Layout 4 redb file upgrades
- **WHEN** a layout-4 redb file at format 9 without a `lease` table is opened
- **THEN** its layout becomes 5, its format version 10, and it has an empty `lease` table
