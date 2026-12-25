[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../THIRD_PARTY_LICENSES.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./THIRD_PARTY_LICENSES.md)

# 외부 라이선스

Rust 의존성은 대부분 MIT, Apache-2.0, BSD, ISC, Zlib 같은 허용적 라이선스입니다.
이 문서는 조건이 더 붙는 크레이트를 적습니다. `rust/Cargo.lock`, `src-tauri/Cargo.lock`,
`plugins/Cargo.lock` 세 잠금 파일에 대한 `cargo metadata` 결과에서 가져왔습니다.

| 크레이트 | 버전 | 라이선스 | 쓰는 곳 |
| --- | --- | --- | --- |
| `symphonia`와 `symphonia-*` 크레이트 | 0.6.1 | MPL-2.0 | 호스트 음성 인식, 데스크톱 셸, 오디오·비디오 팩 |
| `cssparser`, `cssparser-macros`, `selectors`, `dtoa-short` | `src-tauri/Cargo.lock` 참고 | MPL-2.0 | Tauri를 통한 데스크톱 셸 |
| `option-ext` | 0.2.0 | MPL-2.0 | `dirs`를 통한 데스크톱 셸 |
| `webpki-roots`, `webpki-root-certs` | 잠금 파일 참고 | CDLA-Permissive-2.0 | TLS 인증서 루트 |
| `sqlcipher-src`에 든 SQLCipher Community Edition | 4.20.0 | BSD-3-Clause, Copyright (c) 2025, ZETETIC LLC. 바이너리를 배포할 때 고지를 함께 넣어야 합니다 | 호스트의 모든 SQLite 데이터베이스 |
| `occt-sys`와 Open CASCADE Technology | 7.8.1 | LGPL-2.1과 Open CASCADE 예외. 소스에서 빌드해 별도 프로세스로 도는 `cad-step` 팩 프로그램에만 링크합니다 | 실험 팩 `cad-step`, 어느 릴리스에도 없음 |
| `hanja_hangul` | 0.3 | MIT, 표는 Unicode License와 공공누리 제1유형. 출처: 국립국어원 「현대 국어 사용 빈도 조사」(2002) | 검색에서 한자의 한글 독음 |

MPL-2.0은 파일 단위로 적용됩니다. 이 크레이트들은 crates.io의 원본을 고치지 않고 쓰므로 잠긴 버전의
소스를 그곳에서 받을 수 있습니다. 해당 파일을 고치면 고친 파일을 MPL-2.0으로 공개해야 합니다.

매주 도는 의존성 감사가 세 잠금 파일의 모든 크레이트를 CycloneDX 목록으로 만듭니다.
허용적이지 않은 라이선스의 크레이트가 병합으로 들어오면 이 문서를 고칩니다.
