# FROZEN — files of earlier releases

Tests open these files the way a person would after an update. Never regenerate, edit or delete
one: add a new file when a release changes a format.

| File | Written by | Holds |
| --- | --- | --- |
| `brain-16.0.0.latticebrain` | the archive route of tag `v16.0.0` | `../parity_store.sqlite` and one attachment, passphrase `fixture password` |
| `brain-16.1.0.latticebrain` | the archive route of 16.1.0 | the restored `brain-16.0.0.latticebrain` and one note written by 16.1.0, same passphrase |
| `graph-format-5.sql` | the first start of 16.1.0 | every table, index and trigger of graph format 5 |
| `pack-3.0.latticepack` | the pack tools at pack protocol 3.0 | the pack in `lattice-plugin-host/tests/fixtures`, signed with the test key made from 32 bytes of `1` |
