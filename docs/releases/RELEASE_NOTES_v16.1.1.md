[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](RELEASE_NOTES_v16.1.1.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v16.1.1.md)

# v16.1.1 — Trusted Local Workspace

2026-12-27

Lattice AI 16.1.1 is a security release. It moves the libraries for signatures, JSON and fonts to versions without known vulnerabilities. It also keeps the records of several accounts on one computer apart. Everything of 16.1.0 is still in the app; see its [release notes](RELEASE_NOTES_v16.1.0.md). The [changelog](../CHANGELOG.md) describes every change.

## Security

- **Separate accounts**: when several people sign in on one computer, one account could read what another one kept in the personal workspace: workflows, agent runs, snapshots, the timeline, presence, and the text of memories through the graph and search. It could also change or run a workflow, and open, approve or dismiss a review item or a proposed file change, by its id. All of this now belongs to the account that made it. A test reads every parameterless route as a second account.
- **Workspace membership**: a request that names an organization workspace in its header, address or JSON body is refused with 403 `workspace_access_denied` when the caller is not a member. `POST /knowledge-graph/ingest` stores a note in the workspace that the request names. Before, it went to the personal workspace. Members of an organization workspace can use its Brain routes, such as decisions and task specs, which refused them by mistake.
- **Signatures**: `ed25519-dalek` 3 and `curve25519-dalek` 5.1.1 replace versions 2 and 4 for paired devices and for the experimental relay and shared statistics (RUSTSEC-2026-0620). Keys, signatures and sealed messages made with the old version were recorded, and tests check that the new version makes the same bytes and accepts the old ones.
- **JSON**: `serde_json` 1.0.157 closes RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659. One of them could stop the program with a specially made message.
- **PDF packs**: `pdf-acroform` and `vector-prepress` use lopdf 0.47 on every target. A deeply nested PDF file no longer runs out of stack; the packs answer `invalid_input`.
- **Unmaintained libraries**: our own code no longer uses `ttf-parser`, `chrono`, `chrono-tz`, `zvariant` or `zbus_names`. What came out before and after was compared:
  - Fonts (`skrifa`): a PDF with Korean text came out byte for byte the same. In 370 font files every letter that was found before is found as the same glyph.
  - Dates and time zones (`jiff`): the local day is the same for every tested moment and time zone. The calendar pack gave the same events for 139,000 random calendars up to the year 2100. It has two corrections: a rule for a time that the clock skips no longer gets events after 2100, and a rule for a week that a month does not have (`BYDAY=-53TU` with `BYMONTH`) gives none. The pack now holds the time zone rules of 2026, so zones whose rules changed, such as Vancouver and Casablanca, show the new times.
  - Linux keyring and desktop (`zbus` 6): the keyring and the portal get the same bytes. A key stored by the old version is read by the new one and the other way round. CI now also stores and reads a key in a real GNOME keyring.
  - PDF reading (`pdfium-render` 0.9.8): it needs the same functions of the PDF engine, whose version did not change. CI now compares the text and tables of the sample files with the real engine.
- **Weekly check**: `cargo-audit` checks all four Rust lockfiles every week, and Dependabot also updates the packs. No finding is excluded.
- **What accounts share**: the security documents said that uploads can never be private inside a workspace. In fact an upload or a note can be marked `visibility: "private"` when it is added, and then only the account that added it sees it. Unmarked documents and garden notes stay shared by all accounts of the personal workspace. [SECURITY.md](../../SECURITY.md) now says this. The app itself did not change here.

## Library updates

Screens, the VS Code extension and the host use newer versions of their libraries, such as TypeScript 7.1, three 0.188, `tokio` 1.55 and `cpp_demangle` 0.6 in the crash report pack and `num-bigint` 0.5 in the proof pack (`smt-z3`). The proof pack gives the same answers as before in all its test cases. The host stays on `http` 1.5, because version 1.6 refuses header values with letters outside ASCII, such as `é`, that 1.5 passes on.

## Not finished

No library in the lockfiles has a known vulnerability, and our own code uses none that is no longer maintained. The audit still names these. Each one is needed by another library whose newest version still uses it, so this release keeps them.

| Library | Needed by |
| --- | --- |
| `chrono` | Arrow and Parquet (the packs for data files) and IronCalc (spreadsheets) |
| `chrono-tz` | IronCalc 0.9.1 and Arrow |
| `paste` | `tokenizers` 0.23. Version 1.0 brings another library that is not maintained (`fxhash`) |
| `zvariant`, `zbus_names` | zbus 5, which the single-window plugin of Tauri (2.5.5) still needs on Linux |
| `ttf-parser` | the diagram and chart packs, through `fontdb`, `fontdue` and `mermaid-rs-renderer` |

What [16.1.0 lists as not finished or not measured](RELEASE_NOTES_v16.1.0.md#not-finished-or-not-measured) is unchanged.

## Data Compatibility & Rollback

- The Brain store stays on `KG_DB_FORMAT_VERSION = 5`. 16.1.0 and 16.1.1 open the same store, so you can go back to 16.1.0 by installing it again.
- Coming from 16.0.0 or earlier, the host stores a verified copy in `backups/pre-upgrade/` before it upgrades the store. 16.0.0 cannot open an upgraded store. To go back, install 16.0.0 again and restore the copy. `ltcai doctor` lists the copies and restores one.
- Packs that you installed are updated to those of this version. They keep their records and your choices.
- Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

## Building from Source & Verification

Building from source requires Python 3.11+, Node.js 22.12+, Rust 1.100.0 with the target `wasm32-unknown-unknown`, and platform native build tools. Run `npm ci`, `npm run frontend:openapi`, and `npm run build:assets` in the checkout.

CI checks the 41-crate Rust workspace on Linux, macOS and Windows, the plugin packs, real desktops, formal models and proofs, the frontend, the extensions and the Python worker. The version tag is made only after every build has passed, and CD independently verifies the tagged tree before publishing.
