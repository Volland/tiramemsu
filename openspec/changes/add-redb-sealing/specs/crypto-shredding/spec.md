## ADDED Requirements

### Requirement: Sealing on redb
A redb file SHALL accept `sys:sensitive`, seal the literals of sensitive predicates under per-subject keys, read them back, and erase a subject by destroying its key, with the same behaviour as a SQLite file. After the erase commit, a scan of the redb file SHALL find neither the key nor any plaintext of the subject's values.

#### Scenario: Sealed value on redb
- **WHEN** `v:email` is marked sensitive on a redb file and `(v:alice v:email "a@x.org")` is asserted
- **THEN** a query returns the value, the file holds no plaintext of it, and `?s v:email "a@x.org"` matches `v:alice`

#### Scenario: Erasure leaves no key or plaintext
- **WHEN** `v:alice` is erased on a redb file and the file is scanned byte by byte
- **THEN** neither the key nor the plaintext is found, the statements and history remain, and the value reads as `sys:Erased`

#### Scenario: Conversion keeps sealed values
- **WHEN** a SQLite file with sealed values and an erased subject is converted to redb and back
- **THEN** sealed values read the same, the erased subject still reads as `sys:Erased`, and no plaintext appears in either file
