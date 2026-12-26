[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./THIRD_PARTY_LICENSES.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/THIRD_PARTY_LICENSES.md)

# Third-party licenses

Most Rust dependencies are under permissive licenses such as MIT, Apache-2.0, BSD, ISC or Zlib.
This page lists the locked crates that ask for more, read from `cargo metadata` for the three
lockfiles `rust/Cargo.lock`, `src-tauri/Cargo.lock` and `plugins/Cargo.lock`.

| Crates | Version | License | Used by |
| --- | --- | --- | --- |
| `symphonia` and its `symphonia-*` crates | 0.6.1 | MPL-2.0 | Host speech recognition, desktop shell, audio and video packs |
| `cssparser`, `cssparser-macros`, `selectors`, `dtoa-short` | see `src-tauri/Cargo.lock` | MPL-2.0 | Desktop shell, through Tauri |
| `option-ext` | 0.2.0 | MPL-2.0 | Desktop shell, through `dirs` |
| `webpki-roots`, `webpki-root-certs` | see the lockfiles | CDLA-Permissive-2.0 | Certificate roots for TLS |
| `sqlcipher-src` with SQLCipher Community Edition | 4.20.0 | BSD-3-Clause, Copyright (c) 2025, ZETETIC LLC. A binary distribution must carry its notice | Every SQLite database of the host |
| `occt-sys` with Open CASCADE Technology | 7.8.1 | LGPL-2.1 with the Open CASCADE exception. It is built from source and linked into the `cad-step` pack program only, which runs as its own process | Experimental `cad-step` pack, not in any release |
| `hanja_hangul` | 0.3 | MIT, with tables under the Unicode License and KOGL Type 1. Source: National Institute of Korean Language, survey of word frequency in modern Korean (2002) | Korean readings of Chinese characters in search |

MPL-2.0 applies file by file. The crates are used unmodified from crates.io, so their source is
available there at the locked version. A change to one of their files must be published under MPL-2.0.

The weekly dependency audit writes a CycloneDX inventory of every crate in all three lockfiles.
Update this page when a merge adds a crate whose license is not permissive.
