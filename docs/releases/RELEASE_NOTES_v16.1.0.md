[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](RELEASE_NOTES_v16.1.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v16.1.0.md)

# v16.1.0 — Trusted Local Workspace

2026-12-27

Lattice AI 16.1.0 makes what the app stores, runs and sends easier to check. This page is the overview. The [changelog](../CHANGELOG.md) describes every change.

## Highlights

- **Agent runs that can be taken back**: the earlier bytes of a file are kept before a run writes it. A run that fails, is stopped or dies with the app is put back in full. A finished run can be put back for 14 days. Each step that changes something is proven in the audit chain with what allowed it.
- **47 signed packs**: the Library offers packs for documents, media, data, development and business. Each one shows its rights, stays off until an admin agrees, and runs in a sandbox on macOS and Linux.
- **Voice and meetings on the computer**: people can talk with the app, and meetings are written down with action items. Listening, reading aloud and the models run in a sandboxed process without a network, on macOS and Linux.
- **Decisions and the past**: a ledger keeps what was decided and the evidence as it was. Chronicle answers from what held on a chosen day. What-if branches compare two worlds without changing the graph.
- **Documents**: tables keep merged cells and header paths. Clauses, formulas and references become part of the graph. Changes to Word and HWPX files are proposals first. Korean PDF and old Korean text files are read correctly.
- **Data lock**: the data folder can be encrypted with a key in the security chip of the computer. Backups can be encrypted, a passkey can be required for risky requests, and a workspace can be erased for good.
- **My devices**: two of your own computers can be paired and keep a workspace the same on both, encrypted.
- **Desktop control in a process of its own**: a light shows when the screen, the mouse, the keyboard or the microphone is used, and one press stops all of it.
- **Organizations**: a signed policy binds every account of a machine, and machines without a network take models, packs and data from signed folders.
- **Calmer screens**: only the page scrolls, the tabs of every menu stay at the top, and Settings shows one group at a time.

| Settings before | Settings after |
| --- | --- |
| ![Settings with every group stacked in one long page](../images/settings-16.1.0/before.jpg) | ![Settings with one group and pinned tabs](../images/settings-16.1.0/after.jpg) |

## Measured

| What | Test | Result |
| --- | --- | --- |
| Handwritten formulas (`ocr-math-handwriting`) | 400 formulas of the MathWriting test set, not used to tune it | 6.7 % of the signs wrong, 303 formulas exactly right |
| Telling speakers apart (`audio-diarization`) | 22 VoxConverse recordings, not used to tune it | 6.2 % of the time assigned wrongly, 12.9 % before |
| Korean speech to text | 60 FLEURS recordings | 7.8 % of the letters wrong with `whisper-small`, 13.6 % with `whisper-base` |
| Word search | 100,000 passages, 95th percentile | About 0.05 s, 0.3 s before |

## Not finished or not measured

These parts work as described above, or are left out of the release, but their own targets are not met or could not be checked yet.

- **Spoken approvals and commands**: 84 % of 270 commands spoken by computer voices are understood the first time. No other speech was taken for an approval in 704 pieces. Real speakers and a real speaker with a microphone in one room have not been measured.
- **Experimental packs**: they are in the source and in no release. Cutting a subject out of a video, reading printed music and guessing words ahead are below their targets. The packs for headsets, gestures, attention, lab machines and relays have not been tried with the real devices or people. [`plugins/labs/README.md`](../../plugins/labs/README.md) lists each target and result.
- **Desktop control**: KDE, two monitors of different scale and a person's own Windows PC are not checked.
- **Signing**: the packs are not signed with a shared release key yet, so an app trusts only the packs of its own build and of publishers that you add. The macOS app has an ad-hoc signature, and the Windows installers are not signed.
- **Not on Windows**: packs, speech and the kept prompts of an encrypted folder. The Docker image does not run packs.
- **Older macOS**: the rule checker pack (`smt-z3`) needs macOS 13.3 or newer. The app is built for macOS 11 and newer.

## Data Compatibility & Rollback

- The Brain store moves to `KG_DB_FORMAT_VERSION = 5`. The host stores a verified copy in `backups/pre-upgrade/` before it upgrades a store and keeps the newest three. It does not open the store without that copy.
- Format 5 is fixed as 16.1.0 writes it. Any later change needs a higher number.
- 16.0.0 cannot open an upgraded store. To go back, install 16.0.0 again and restore the copy. `ltcai doctor` lists the copies and restores one.
- Backups that 16.0.0 wrote can be restored. A backup of a newer version is refused before anything changes.
- Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

## Building from Source & Verification

Building from source requires Python 3.11+, Node.js 22.12+, Rust 1.100.0 with the target `wasm32-unknown-unknown`, and platform native build tools. Run `npm ci`, `npm run frontend:openapi`, and `npm run build:assets` in the checkout.

CI checks the 41-crate Rust workspace on Linux, macOS and Windows, the plugin packs, real desktops, formal models and proofs, the frontend, the extensions and the Python worker. Release tags only the tree proven by a green PR, and CD independently verifies the tagged tree before publishing.
