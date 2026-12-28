[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../CI_AND_RELEASE_GATES.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./CI_AND_RELEASE_GATES.md)

# CI 및 릴리스 게이트

> **상태: 정본** — 2026-12-20 갱신. 현재 릴리스: **16.1.1 — Trusted Local Workspace**.

`main` 브랜치와 릴리스를 보호하는 GitHub Actions 워크플로우, 공급망 하드닝(액션 SHA 고정), CI 통과 강제형 자동 CD 파이프라인, 권장 브랜치 보호 설정을 정리한 문서입니다. 관련 문서: [`SECURITY_AUDIT.md`](../SECURITY_AUDIT.md), [`BENCHMARKS.md`](../BENCHMARKS.md).

## 워크플로우 개요

| 워크플로우 | 파일 | 트리거 | 역할 |
| --- | --- | --- | --- |
| CI | `.github/workflows/ci.yml` | `main` 대상 PR, 수동 실행, 매일(시각 검사만) | 검사 20개 및 체크아웃 증거: Frontend/i18n/문서/언어 분리/확장/Vitest 100%, Python 3.11/3.14 Ubuntu 매트릭스, 패키지 빌드·휠 스모크, Ubuntu 2분할 Rust `nextest`(`rust-core` + `rust-runtime`), Windows Rust `nextest`(`rust-windows`), macOS Tauri 테스트(`rust-macos`), 다이제스트 고정 Docker 스모크(`docker-smoke`), Playwright 시각 스모크(`visual`). `rust-windows`와 `linux-desktop`은 실제 화면을 읽고 창을 조작하며, `editor-and-browser`는 JetBrains 플러그인과 Firefox 확장을 실행합니다 |
| Release | `.github/workflows/release.yml` | `main` 푸시, 버전 태그, 수동 실행 | 머지된 PR의 전체 CI 통과와 테스트 트리 일치를 확인, `[skip release]` 제외, 버전·문서 검증, 아티팩트 빌드, 그 뒤 태깅과 GitHub Release 게시, CD 연결 |
| CD | `.github/workflows/publish.yml` | `workflow_call`, GitHub Release `published`, 수동 실행 | 정확한 태그 트리의 CI를 독립 검증, GitHub Release의 SHA-256 검증 산출물 재사용 및 멱등 배포 |
| Sidecar E2E | `.github/workflows/e2e-sidecar.yml` | 태그, 관련 PR 경로, 야간 크론, 수동 실행 | 15초 APT 미러 페일오버가 적용된 실제 사이드카 Playwright E2E 검증 |
| Retry jobs without a runner | `.github/workflows/retry-lost-jobs.yml` | CI, Sidecar E2E, Release, CD가 성공하지 못하고 끝난 뒤 | 러너를 받지 못한 작업만 같은 실행에서 간격을 늘려 가며 최대 다섯 번 다시 실행 |
| Keep the C++ libraries of the packs ready | `.github/workflows/warm-pack-libraries.yml` | 해당 소스가 바뀐 `main` 푸시, 사흘마다, 수동 실행 | Z3와 OpenCASCADE 캐시를 읽거나 새로 빌드 |
| Nightly RAG Eval | `.github/workflows/nightly-rag-eval.yml` | 야간 크론, 수동 실행 | 결정적 검색 보고서가 필요하며, 워크스페이스 누출, 가짜 인용, 잘못된 지표 또는 설정된 모델 평가 실패가 있으면 실패합니다. 두 엔드포인트가 모두 비어 있으면 경고합니다. |
| Dependency Audit | `.github/workflows/dependency-audit.yml` | 릴리스와 CD 호출, 태그, 주간 크론, 수동 실행 | `pip-audit` + `npm audit` + `rust`, `rust/fuzz`, `src-tauri`, `plugins`의 `cargo-audit` + CycloneDX SBOM 생성. 관리가 끝났거나 unsound로 분류된 크레이트는 목록에만 적고 실패로 치지 않습니다 |
| PostgreSQL 계획 검증 | `.github/workflows/postgres-integration.yml` | 수동 실행 | Rust 테스트에서 동의와 모의 실행, 기존 파일 보호를 확인합니다. SQLite만 쓰기를 담당하며 컨테이너를 시작하지 않습니다. |

릴리스와 CD는 각 실행을 직렬화합니다. 재사용하는 의존성 감사는 릴리스, CD, 독립 실행의 동시 실행 그룹과 산출물 이름을 분리합니다. 두 호출자는 체크아웃 네 곳에 검증한 커밋을 전달합니다. 감사가 실패하거나 생략되면 `always()` 경로를 포함해 태그 생성과 발행을 차단합니다. 릴리스는 빌드 전에 `cargo xtask bump-version --check`를 실행합니다. `ci.yml`은 최상위 권한을 `permissions: contents: read`로 제한합니다.

## CI 잡 구조 (`ci.yml`)

### 0. 범위 (`scope`)
테스트한 트리를 기록하고 `scripts/ci_scope.mjs`로 이 변경에 `rust-windows`, `rust-macos`, `formal-proofs`가 필요한지 정합니다:
- 버전이 바뀌었거나, 현재 버전의 태그가 아직 없거나, 수동 실행이거나, `ci.yml`·`.github/actions/`·범위 계산에 쓰는 스크립트가 바뀌었거나, 바뀐 파일을 알 수 없으면 모두 실행합니다.
- 그 밖에는 Windows와 macOS 작업의 빌드나 시험이 읽는 파일이 바뀌었을 때 해당 작업을 실행합니다. Kani 증명은 그 크레이트나 의존하는 워크스페이스 크레이트가 바뀌었을 때 각각 실행합니다. 시험이 이 목록을 Rust 소스가 포함하는 파일과 대조합니다.
- 나머지 작업은 항상 실행합니다.

### 1. 단일 실행 Frontend, 확장 및 문서 (`frontend`)
Python 매트릭스마다 반복 실행하지 않고 `ubuntu-latest`에서 한 번만 실행합니다:
- `npm run lint:visual`, `npm run lint:frontend`, `npm run typecheck`(TypeScript 7.0.2 + `"noUncheckedIndexedAccess": true`)
- `node scripts/check_i18n_literals.mjs`, `npm run check:i18n-namespaces`, `npm run check:bundle`, `npm run check:server-i18n`
- `node scripts/check_release_evidence_bound.mjs`, `npm run check:max-file-lines`
- `npm run docs:check-current`, `npm run docs:check-links`, `npm run docs:check-languages`
- `node scripts/check_ubuntu_runner_compat.mjs --diagnostic`
- `node --test …`: 릴리스 도구 시험. PyPI에 wheel과 tar.gz가 모두 있을 때만 업로드를 건너뛰는지 보는 `tests/pypi-release.test.mjs`도 포함
- `node --test tests/ltcai-launcher.test.cjs && npm run test:browser-extension && npm run test:vscode-extension`
- `npm run test:frontend:coverage`(전체 프론트엔드 테스트 스위트 4개 지표 모두 100% 하한)

### 2. Python 매트릭스 (`test`)
Ubuntu 2개 레그(`Test (Python <ver> on ubuntu-latest)`)로 실행하며, macOS Python 3.11은 중복 macOS 러너 대기를 없애기 위해 통합 `rust-macos` 잡 안에서 함께 실행합니다:

| 레그 | OpenAPI 동기화 | Python 린트 (`ruff` + `mypy`) | 단위 테스트 | 커버리지 하한 (90% 이상) | 제품 준비 게이트 |
| --- | --- | --- | --- | --- | --- |
| 3.11 + ubuntu-latest | 실행 | 실행(`ruff format --check .`, `BLE`, 전역 McCabe <= 20·`C901` 예외 0건, Bandit `S608` + 최소 예외) | `pytest tests/unit/` | 미실행 | 실행 |
| 3.14 + ubuntu-latest | 미실행 | 미실행 | `--cov` 실행에 통합 | 실행 (`fail_under = 90`) | 미실행 |

### 3. 호스트 테스트와 패키지 빌드
`frontend`와 `test`가 통과하면 두 잡이 동시에 실행됩니다:
- **`rust-runtime`**: `cargo nextest`로 네이티브 `lattice-host` 통합 테스트(`binary_frontdoor`, `gateway_onedoor`, `harness_gateway`, `roadmap_section16_suite`)를 실행합니다. 로컬의 `npm run test:integration`은 실제 호스트와 Python 워커를 띄워 프런트 도어가 정상 응답하는지 확인한 뒤 같은 테스트를 실행합니다.
- **`Build package` (`build`)**: wheel/sdist 빌드(`python -m build`), `twine check`, 저장소 밖의 새 가상환경에서 설치된 휠을 가져와 `latticeai.__version__`을 확인합니다.

### 4. Ubuntu 2분할 병렬 Rust 워크스페이스 (`rust-core` & `rust-runtime`)
두 잡 모두 `Swatinem/rust-cache`와 SHA 고정 `taiki-e/install-action`으로 설치한 **`cargo-nextest`**를 사용합니다:
`rust-core`는 형식, Clippy, 계층 검사와 `node scripts/check_rust_ci.mjs`를 실행합니다. 앱이 쓰는 PDF 엔진을 받아 SHA-256을 확인하고, 예제 PDF의 글과 표를 기준 자료와 비교합니다. 이 스크립트는 두 작업의 실제 명령을 Cargo 메타데이터와 비교합니다. `rust-core`와 `rust-runtime`의 합집합에서 39개 패키지는 nextest를 한 번씩 실행하고, 문서 테스트 대상이 없는 `lattice-xtask`를 제외한 38개 패키지는 문서 테스트도 한 번씩 실행합니다. 같은 스크립트는 `macos-latest`에서 `lattice-sandbox`, `lattice-computer`, `lattice-desktop-macos`, `lattice-sys`, `lattice-ipc`의 nextest를 실행하는 `rust-macos` 잡도 요구합니다. 따라서 실제 Seatbelt, 손쉬운 사용(Accessibility), sysctl, Unix 소켓 코드 경로가 Linux뿐 아니라 macOS에서도 실행됩니다.

`rust-runtime`은 먼저 **레드팀 회귀 사례집**을 별도 단계로 실행하고, 이어서 나머지 시험을 실행하므로 같은 시험이 두 번 돌지 않습니다. 두 단계가 같은 패키지 목록을 써서 다시 빌드하지 않습니다. 마지막으로 이미 빌드된 호스트로 `tests/ltcai-search.test.cjs`를 실행합니다. 버전이 붙은 사례는 `rust/fixtures/redteam/corpus.json`에 있으며 프롬프트 주입, 위장된 창, 클립보드 유출, 권한 상승, SQL·경로 탈출을 다룹니다. `rust/lattice-host/tests/red_team.rs`가 모든 권한 모드에서 실제 제품의 보호 장치를 상대로 실행하며, 모델과 데스크톱만 대본을 따릅니다. 이 단계가 없거나, 건너뛰거나 실패를 무시할 수 있거나, 사례가 없는 분류가 있으면 `check_rust_ci.mjs`가 실패합니다. 사례가 실패하면 사례가 아니라 보호 장치를 고칩니다. 사례를 더할 때는 `version`과 테스트의 최소 개수를 함께 올립니다. 사례집은 Linux와 macOS에서 실행되며 Windows에서는 실행되지 않습니다.

### 5. 크로스플랫폼 Rust, 데스크톱 및 컨테이너 잡 (`rust-macos`, `rust-windows`, `linux-desktop`, `editor-and-browser`, `pack-cpp`, `plugin-packs`, `formal-proofs`, `tauri-linux-gtk`, `docker-smoke`)
- **`Rust (macOS platform crates, Python & Tauri)` (`rust-macos`)**: 단일 `macos-latest` 러너에서 하나의 Cargo 캐시를 공유하며 Python 3.11 MLX 워커 계약 테스트, 다섯 개의 macOS 플랫폼 크레이트(`lattice-sandbox`, `lattice-computer`, `lattice-desktop-macos`, `lattice-sys`, `lattice-ipc`) nextest, `cargo test --manifest-path src-tauri/Cargo.toml`을 순차 실행합니다.
- **`Rust (Windows workspace tests)` (`rust-windows`)**: `windows-latest`에서 `CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0`으로 PDB I/O 오버헤드를 줄인 상태로 `cargo nextest run --workspace --no-fail-fast`와 `cargo test --doc --workspace`를 별도 `pwsh` 단계에서 실행합니다. 각 단계는 `$ErrorActionPreference = 'Stop'` 및 `$PSNativeCommandUseErrorActionPreference = $true`로 시작합니다.
  같은 작업의 뒤 단계는 앞의 빌드를 그대로 써서 러너의 화면을 읽고 실제 마우스와 키 입력으로 창을 조작합니다. 여러 화면 배율에서의 클릭, 클립보드, Windows Graphics Capture, 관리자 창, 시작한 프로그램을 이 컴퓨터 안에 묶는 설치 규칙을 확인합니다. 앞 단계가 실패해도 각각 실행합니다.
- **`Linux desktop (x11, sway & gnome)` (`linux-desktop`)**: 시험을 한 번 빌드한 뒤 openbox가 있는 실제 X 서버, 화면 없는 sway와 GNOME을 차례로 띄우고 각각 별도 단계에서 `scripts/linux_desktops.sh`를 실행합니다. GNOME에서는 시험이 사람처럼 공유 창에 답합니다. 다른 단계는 암호화한 데이터 폴더의 키를 실제 GNOME 키링에 넣고 다시 읽으며, `secret-tool`과 키를 주고받습니다. KDE의 창은 확인하지 않습니다.
- **`JetBrains plugin & Firefox extension` (`editor-and-browser`)**: 플러그인을 IntelliJ IDEA 안에서 시험하고 빌드하며, 브라우저 확장을 Firefox에 넣어 시험합니다.
- **`C++ libraries for plugin packs` (`pack-cpp`)**: `scripts/pack_cpp.mjs`로 Z3와 OpenCASCADE를 한 번 빌드합니다. `plugin-packs`와 `rust-pack-cases`는 `.github/actions/pack-cpp`를 거쳐 저장된 빌드를 연결합니다. 캐시 키에는 잠긴 소스, 빌드 프로필, 컴파일러가 들어갑니다. `warm-pack-libraries.yml`은 모든 PR이 읽을 수 있는 `main`의 캐시를 유지합니다. 캐시가 없으면 각 작업이 직접 빌드합니다.
- **`Rust (plugin packs)` (`plugin-packs`)**: `plugins/`에서 형식 검사와 Clippy를 실행하고 팩 워크스페이스 전체를 테스트합니다. 이어서 Linux 커널이 `uhid`로 보여 주는 점자 단말기에 글을 쓰고 쪽을 넘깁니다. 커널이 `usbip`로 꽂는 USB 시리얼 장치와도 주고받습니다. 장치 역할은 커널 가젯이 하고, 포트는 실제 어댑터용 드라이버인 `cdc_acm`이 맡습니다. `rust-pack-cases`는 `cargo pack check`로 모든 팩을 배포용으로 빌드하고 배포 사례를 다시 실행합니다.
- **`Formal proofs (Kani)` (`formal-proofs`)**: Kani를 한 번 설치하고 `lattice-control-core`, `lattice-chat`, `lattice-agent`를 별도 단계로 증명합니다.
- **`Docker image build smoke` (`docker-smoke`)**: SHA256 다이제스트로 고정된 멀티스테이지 `Dockerfile`을 빌드하고, `lattice-host`의 링크 상태와 이미지에 Python 인터프리터가 없는지 확인한 뒤, 기본 컨테이너를 `-p 4825:4825`로 실행합니다. `/health`는 `access.require_auth: true`를 보고해야 하고, 익명 `GET /api/network-boundary`는 `401`을 반환해야 합니다.

### 6. Playwright 시각 검사 (`visual`)
- `main` 대상 PR, 수동 실행 및 매일 03:17 UTC에 `ubuntu-24.04`에서 실행합니다. 예약 실행에서는 `visual`만 실행합니다.
- 두 워크플로는 `.github/actions/setup-chromium`을 공유합니다. 사이드카만 AppIndicator와 WebKitGTK를 요청합니다.
- `ldconfig -p`로 Chromium 필수 공유 라이브러리 8종을 먼저 확인해 `ubuntu-24.04` 러너에 이미 존재하면 `apt-get` 전체를 건너뜁니다.
- `actions/cache@v6.1.0`으로 `~/.cache/ms-playwright` 브라우저 캐시를 재사용합니다.

## 공급망 하드닝: 액션 SHA 고정

모든 워크플로우의 서드파티 `uses:`는 변경 불가능한 커밋 SHA에 100% 고정되어 있습니다:

| 액션 | 태그 / 참조 | 고정된 커밋 SHA |
| --- | --- | --- |
| `actions/checkout` | `v7.0.1` | `3d3c42e5aac5ba805825da76410c181273ba90b1` |
| `actions/setup-python` | `v7.1.0` | `6d4fd22b20465ccc0f7354476588e8df7c9ca0e0` |
| `actions/setup-node` | `v7.1.0` | `949feb2413d6458794dcd2491c4babbbce0c15c1` |
| `actions/cache` | `v6.1.0` | `55cc8345863c7cc4c66a329aec7e433d2d1c52a9` |
| `actions/upload-artifact` | `v7.0.2` | `cf430e030ddbb5b0abf93d22962f4752f3646cd9` |
| `actions/download-artifact` | `v7.0.0` | `37930b1c2abaa49bbe596cd826c3c89aef350131` |
| `Swatinem/rust-cache` | `v2.9.3` | `d1527c8f67ef9af357290475d4af4b0fab8f12e0` |
| `dtolnay/rust-toolchain` | `stable` | `b725eda525362e7cf34af9a7243cac1e3f01a7ec` |
| `taiki-e/install-action` | `v2.90.11` | `073e1fd0bc889c9aee68dbaaa927cde1b5653a83` |

## CI 통과 강제 및 자동 CD 안전장치 (`release.yml` → `publish.yml`)

1. **실패 시 배포 완전 차단 (fail-closed):**
   - `release.yml`과 `publish.yml` 모두 `scripts/verify_release_ci.mjs`로 최신 시도의 필수 검사 20개와 체크아웃 증거, 머지된 PR의 헤드, 이전 `main` 커밋을 기준으로 테스트한 트리와 릴리스 트리의 일치를 확인합니다.
   - 필수 검사가 없거나 성공하지 않았거나, PR이 이전 `main`을 포함하지 않거나, 트리가 다르면 배포를 중단합니다. 수동 릴리스는 정확한 `main` SHA의 전체 수동 CI 성공 기록으로도 검증할 수 있습니다.
   - Windows, macOS, 증명 작업을 건너뛴 PR로는 릴리스할 수 없습니다. 확인 단계가 건너뛴 작업의 이름을 알려 줍니다.
   - `retry-lost-jobs.yml`은 CI, Sidecar E2E, Release, CD를 지켜봅니다. 러너를 받지 못한 작업만 같은 실행에서 5, 10, 20, 30, 30분 간격으로 6번째 시도까지 다시 돌립니다. 실제로 실패했거나 다른 이유로 취소된 작업이 있거나 더 새로운 실행이 시작됐으면 아무것도 하지 않습니다. 통과한 작업은 반복하지 않습니다. GitHub는 이 워크플로를 `main`에 있는 것으로만 시작합니다. 직접 할 때는 `gh run rerun <run-id> --failed`를 씁니다.
   - GitHub가 이미 통과한 작업도 새 시도로 함께 알려 주므로 검증은 하나의 완전한 시도로 확인합니다.
2. **CI 통과 시 자동 릴리스 & 조기 버전 범프 방지:**
   - `main` 푸시에서 전체 CI를 다시 돌리지 않고 `release.yml`이 바로 실행됩니다.
   - 커밋 메시지에 `[skip release]` 또는 `[no release]`가 포함되어 있으면 자동 태깅과 CD를 안전하게 건너뜁니다.
   - 이미 `origin`에 `v<version>` 태그가 있는 일반 커밋도 자동으로 스킵합니다.
   - `verify-ci`는 읽기만 합니다. 이미 있는 태그가 커밋과 맞는지 확인할 뿐 태그를 만들지 않습니다. `v<version>` 태그는 모든 빌드가 통과한 뒤 `github-release`가 GitHub Release를 게시하기 직전에 만들어 올립니다. 빌드가 실패한 릴리스는 태그를 남기지 않습니다.
   - 릴리스 노트의 상대 링크는 릴리스 페이지에서 열리지 않으므로 해당 태그의 전체 주소로 바꿉니다. 없는 파일을 가리키는 링크가 있으면 릴리스를 멈춥니다.
   - 빌드를 시작하기 전에 `verify-ci`가 다음 3개 게이트를 확인합니다:
     - `cargo xtask bump-version --check` (Python, npm, Cargo, Tauri, OpenAPI, VS Code 매니페스트 전체 일치 확인),
     - `node scripts/check_current_release_docs.mjs` (릴리스 문서·체인지로그·증적 일치 확인),
     - `node scripts/check_doc_languages.mjs` (영문/한국어 문서 언어 분리 순도 및 100% 양방향 패리티 확인).
3. **중복 빌드 없는 CD (`publish.yml`):**
   - `release.yml`이 GitHub Release에 정확한 버전 아티팩트와 `SHA256SUMS-<version>.txt`를 업로드한 뒤 `workflow_call`로 `publish.yml`을 자동 호출합니다.
   - `publish.yml`은 업로드된 아티팩트를 내려받아 SHA-256 검증 후 PyPI·npm·VS Code Marketplace·Open VSX에 배포하며, DMG가 이미 존재하면 추가 macOS 러너를 할당하지 않습니다.

전체 릴리스 체크리스트는 [`RELEASE.md`](./RELEASE.md)를 참고하세요.

## `main` 권장 브랜치 보호 규칙

PR과 최신 베이스 반영(`strict: true`)을 필수로 설정합니다. 아래 검사 20개는 관리자에게도 적용합니다. 변경과 관련이 없어 건너뛴 작업을 GitHub는 통과로 치지만, 릴리스 확인은 통과로 치지 않습니다. Merge Queue를 켜기 전에 `merge_group` CI와 해당 결과의 릴리스 검증을 추가합니다.

필수 통과 체크(차단):
- `Tested tree & scope`
- `Frontend, extensions & docs`
- `Test (Python 3.11 on ubuntu-latest)`
- `Test (Python 3.14 on ubuntu-latest)`
- `Build package`
- `Rust (lint & core crates)`
- `Rust (agent, platform, chat & host)`
- `Rust (macOS platform crates, Python & Tauri)`
- `C++ libraries for plugin packs`
- `Rust (plugin packs)`
- `Rust (plugin pack cases)`
- `Rust (model header fuzzing)`
- `Rust (Windows workspace tests)`
- `Linux desktop (x11, sway & gnome)`
- `JetBrains plugin & Firefox extension`
- `Formal models (TLA+)`
- `Formal proofs (Kani)`
- `Desktop shell (Linux GTK)`
- `Docker image build smoke`
- `Playwright visual smoke`

참고 / 예약 체크:
- `Python dependency audit (pip-audit)`
- `Rust dependency audit (cargo-audit)`
- `npm dependency audit`
- `Nightly Real-Model RAG Eval`

## 정직한 한계

- 브랜치 보호 규칙은 워크플로우 파일이 아닌 GitHub 저장소 설정에 저장됩니다.
- Apple 서명 및 공증 시크릿이 모두 비어 있으면 macOS 러너가 ad-hoc 서명을 사용합니다. 일부만 구성하면 빌드가 실패합니다. Developer ID 빌드는 DMG 서명, 마운트한 앱의 강화된 런타임, 첨부된 공증 티켓 및 Gatekeeper 평가를 검증합니다.
- 릴리스는 각 대상에서 실제 npm 패키지 설치와 기동을 검사합니다. CD는 서명된 호스트 및 핵심 패키지 목록과 모든 파일의 체크섬을 검증합니다. 누락되거나 변경된 파일이 있으면 배포를 중단합니다. 키 교체와 캐시 복구 방법은 [개발 안내서](DEVELOPMENT.md)를 참조하세요.
- 의존성 보안 감사는 상위 취약점 DB(OSV, npm 레지스트리)에 의존합니다.

CI는 Rust 1.100.0을 사용하며 Docker 빌더의 Rust 버전도 1.100으로 고정합니다. Tauri는 최소 1.92, 대화상자 플러그인 2.9.0은 최소 1.94가 필요합니다. CI의 Linux 데스크톱 검사는 GTK/WebKitGTK 빌드와 glib 해석 결과를 확인합니다. Windows nextest와 doctest는 별도 단계로 처리하며 nextest 실패를 숨기지 않습니다.

ONNX Runtime의 Linux 배포 바이너리와 호환되도록 Docker 빌더와 런타임 모두 Debian 13(Trixie) 이미지를 다이제스트로 고정합니다. 빌더에는 GCC 14 C++ 개발 라이브러리가 포함됩니다. Smoke 검사는 최종 이미지에서 호스트의 공유 라이브러리가 모두 해석되고 버전 명령이 실행되는지 확인합니다.

## 15.8.0 변경 사항

저장소에서 `npm ci`를 실행하면 Rust 계약 조각에서 OpenAPI 명세와 타입을 만듭니다. 계약을 수정한 뒤 `npm run frontend:openapi`를 실행하세요. 패키징과 화면 검사 전에 `npm run build:assets`를 실행합니다. 생성 파일은 커밋하지 않습니다.


네이티브 llama.cpp 동등성 검사는 공유 라이브러리와 completion 도구를 만들고 서버와 예제를 끄므로 업스트림 통합 앱도 `LLAMA_BUILD_APP=OFF`로 비활성화합니다. 통합 앱은 이 구성에서 빌드하지 않는 서버/CLI 구현 라이브러리를 링크하기 때문입니다. 이 구성에 맞춰 prefix 캐시 키도 변경합니다.

깊이 1 소스 체크아웃의 커밋 수가 1로 보고되지 않도록 저장소의 고정 빌드 번호와 커밋을 CMake에 명시적으로 전달합니다.
