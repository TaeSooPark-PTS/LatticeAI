[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../SECURITY.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./SECURITY.md)

# 보안 정책 (Security Policy)

> **상태: 정본(canonical)** — 현재 릴리스와 동기화된 최신 보안 모델입니다.

현재 릴리스: **16.2.0 — Trusted Local Workspace**.

## 16.2.0 구현 경계

외부 로컬 모델 디렉터리(관리 폴더·Hugging Face 캐시·LM Studio·`local_model_discovery.json`/`LATTICEAI_MODEL_DIRS` 사용자 폴더·명시적 옵트인 `~/Downloads`)는 `latticeai/worker_app.py`, `rust/lattice-base/src/sandbox_cmd.rs`, `rust/lattice-sandbox/src/seatbelt.rs`(`file-read*` + 범위 제한 `file-read-metadata`, 쓰기·실행 금지), `rust/lattice-sandbox/src/linux_bwrap.rs` (`--ro-bind` 전용)에서 정규화 검증 후 읽기 전용으로만 허용합니다. 허용 외 경로, `..` 순회, 심볼릭 링크 탈출, `/`, 미허용 `~/Downloads`는 거부합니다. 옵트인 Anthropic Resumable Messages Beta(`resumption-2026-10-08`)는 기본값과 일반 채팅에서 꺼져 있으며 재개·토큰·선택적 비용 상한을 강제합니다.

Linux 데스크톱의 단일 인스턴스 플러그인은 `zbus`와 `zbus_macros`를 5.19.0에서 5.19.1로 올려 RUSTSEC-2026-0724를 해결합니다. 네이티브 Linux 데스크톱과 비밀 저장소는 이미 수정된 `zbus` 6.9.0을 사용합니다. 두 경로 모두 유지합니다.

모델에 전송하기 전과 결과 공개 전에 동의와 범위를 재확인합니다. 변경 제안 조회·승인권은 호출자와 확인된 작업공간에 연결하고 쓰기 전에 전체 원본 해시를 비교해 변경되거나 사라진 원본을 거부합니다. 데스크톱 권한은 선택한 주소에만 등록합니다. 복구 저널은 중단된 DB 교체를 보호합니다. 전체 백업을 보관하고 소스 검사를 모든 운영체제의 경쟁 조건 검증으로 간주하지 마세요.

폴더 연결은 명시적 승인이 필요합니다. 감시 목록, 폴더 상태, 정리와 가져오기 작업은 계정 및 작업공간별로 구분합니다. 로그인이 필요한 환경에서 소유자를 확인할 수 없는 예전 작업은 관리자만 볼 수 있습니다.

Rust 워크스페이스는 책임을 명시한 41개 크레이트로 구성됩니다([`docs/ko/CRATE_MAP.md`](CRATE_MAP.md)). `lattice-engine`은 네이티브 모델 실행, `lattice-backends`는 모델 수명 주기·`POST /models/fit`·DFlash-2·`MmprojCompatCache`, `lattice-harness`는 정책 기반 실행 조정을 담당합니다. 옵트인 Blender 5.3.1 `.blend` 내보내기는 소유자의 SHA-256 TOFU 바이너리 고정, 상수 시간 승인 토큰, 그리고 `GovernedSandbox`(macOS Seatbelt, Linux bubblewrap + seccomp-bpf, Windows Job Object + AppContainer) OS 강제 격리를 요구하며 네트워크·쓰기·하위 프로세스 위반 시 fail-closed로 즉시 실패합니다. 모델 자산은 명시적 설치와 SHA-256 검증이 필요하며 조회 중 다운로드하지 않습니다. 업그레이드 전에 호스트를 종료하고 전체 데이터 디렉터리를 백업하며 롤백을 위해 이전 설치 파일과 백업을 보관하세요.

## 지원 버전

공개 Git 트리는 **13.0.0부터 16.2.0까지**의 릴리스 이력을 유지합니다(최신 Rust 호스트 및 도메인 그룹 아키텍처 세대). 보안 지원 역시 동일한 제품 세대를 따르며 **16.x, 15.x, 14.x 및 13.x 라인이 보안 수정을 받습니다.**

| 버전 | 지원 여부 |
| --- | --- |
| 16.2.x (최신) | 지원 |
| 16.1.x | 지원 |
| 16.0.x | 지원 |
| 15.9.x | 지원 |
| 15.6.x | 지원 |
| 15.5.x | 지원 |
| 15.4.x | 지원 |
| 15.3.x | 지원 |
| 15.1.x | 지원 |
| 14.9.x | 지원 |
| 14.8.x | 지원 |
| 14.6.x | 지원 |
| 14.5.x | 지원 |
| 14.4.x | 지원 |
| 14.3.x | 지원 |
| 14.2.x | 지원 |
| 14.1.x | 지원 |
| 14.0.x | 지원 |
| 13.9.x | 지원 |
| 13.8.x | 지원 |
| 13.7.x | 지원 |
| 13.6.x | 지원 |
| 13.5.x | 지원 |
| 13.4.x | 지원 |
| 13.0.x | 지원 |
| 13.0.0 미만 | 미지원 |

## 보안 취약점 제보

보안 이슈는 공개 이슈로 등록하지 말고 아래 주소로 비공개 제보해 주세요.

**rnlgnquvk@gmail.com**

제보 시 포함할 내용:

- 취약점 유형 및 영향 범위
- 재현 절차 또는 개념 증명(PoC)
- 영향을 받는 버전
- 크레딧 표기를 원할 경우 연락처 정보

최초 응답 목표 시간은 48시간입니다.

## 보안 모델

Lattice AI는 로컬 우선(local-first) Digital Brain입니다. 사용자 지식, 대화 컨텍스트, 지식 그래프 데이터, 아카이브를 기본값으로 로컬에 보관하며 모든 외부 통신 경로는 명시적 옵트인을 통해서만 활성화됩니다.

Rust 제품 서버(`lattice-host`)가 인증, 워크스페이스 범위와 제품 라우팅을 담당하고, 루프백 전용 Python AI 연산 워커(`latticeai.worker_app`)는 **6개** 허용 목록 MLX 추론·상태 라우트(`rust/fixtures/worker_allowlist.json`, Python·Rust 양측 고정; 목록 외 비네이티브 경로는 `404`)로 엄격히 제한됩니다. 보안 책임은 명확한 도메인 주소에 매핑됩니다:

- `rust/lattice-auth/src/` — 버전화 `$scrypt$` 비밀번호 해싱, 상한 메모리 레이트 리미팅, 세션 관리, 구조화된 CSRF Origin 강제(`CsrfReason` + `messages.rs`).
- `rust/lattice-agent/src/kernel/` — 권한 게이트, 모드 불변 서킷 브레이커, fail-closed `NEEDS_REVIEW` 검증, 내구성 워크플로 승인.
- `rust/lattice-text/src/parse/` 및 `rust/lattice-text/src/sanitize/` — 신뢰할 수 없는 모델 출력 파싱 및 쓰기 전 바이트 정제.
- `rust/lattice-agent/src/tools/safe_io.rs` — OS 수준 TOCTOU 방지 워크스페이스 I/O(Unix `openat` + `O_NOFOLLOW` + `fstat` 루트 고정; Windows 컴포넌트별 핸들 고정 `CreateFileW` + `FILE_FLAG_OPEN_REPARSE_POINT` + `GetFinalPathNameByHandleW`).
- `rust/lattice-knowledge/src/{graph_write/,graph_integrity/}`, `rust/lattice-base/src/redact.rs` — 단일 라이터 SQLite 풀(`Store::write_conn`), 워크스페이스 범위 무결성 검사·복구, 컴파일된 `OnceLock` PII/비밀 마스킹.

- `rust/lattice-ipc/src/` — Unix에서는 피어 인증 비공개 소켓, Windows에서는 프로세스 내부 프레임 스트림을 사용합니다. 역할별 운영체제 프로세스를 보장하지 않습니다.
- `rust/lattice-sandbox/src/`와 `rust/lattice-harness/src/sandbox.rs` — macOS는 Seatbelt, Linux는 봉인된 `memfd`로 전달하는 seccomp-bpf 필터와 bubblewrap, Windows는 일시 중지 생성·결과를 확인하는 작업 할당·실행별 AppContainer를 갖춘 Job Object에서 코드를 실행합니다. `GovernedSandbox`는 파일 시스템·네트워크·프로세스 제한 격리를 강제할 수 없는 실행을 거부하고, 적용된 격리와 분류된 위반을 보고합니다. macOS에서는 메타데이터 읽기(`stat`)도 실행 자신의 루트와 그 상위 디렉터리로 제한됩니다(15.8.0). [코드 샌드박스](SANDBOX.md)를 참고하세요.

### 기본 보안 설정

| 설정 | 기본값 | 비고 |
| --- | --- | --- |
| 바인드 주소 | `127.0.0.1` | 명시적 변경 없이는 로컬 전용; 비루프백 바인딩은 `LATTICEAI_REQUIRE_AUTH=true` 없이 기동 거부 |
| 인증 (Auth) | 루프백 로컬 모드 꺼짐 | 공개 또는 비루프백 바인딩 시 강제 활성화 |
| CORS | localhost 전용 | 네트워크 CORS는 명시적 옵트인 필요 |
| 세션 TTL | 24시간 슬라이딩 | 비활성 세션 자동 만료 |
| 비밀번호 해싱 | 버전화 `$scrypt$` | `Result` 반환 `hash_password`(`$scrypt$n=14,r=8,p=1$...`), 레거시 `{salt}:{key}` 검증 호환 유지 |
| 레이트 리미팅 | 상한 인메모리(`10,000` 키) | 만료 우선·최고령 축출, 뮤텍스 포이즈닝 복구, `check_ip`/`enforce` 통합 HTTP `429` + `Retry-After` |
| Host 헤더 | 모든 경로에서 허용 목록 검사 | 봉인된 라우터는 `localhost`, IP 리터럴, 바인드 이름, 신뢰 Origin의 호스트, `LATTICEAI_ALLOWED_HOSTS`만 응답합니다. 그 밖의 `Host`는 `421 host_not_allowed`로 거부되어 DNS 리바인딩을 막습니다 |
| 설치별 토큰 | 로컬 소유자 모드의 데스크톱 앱과 `ltcai serve`에서 필수 | `<data_dir>/install_token`(`0600`)의 256비트 토큰을 포트와 함께 `~/.ltcai/host.json`에 게시합니다. 앱 셸, 정적 자산, 헬스 프로브를 제외한 모든 경로는 `Authorization: Bearer`, `X-Lattice-Token`, 또는 `SameSite=Strict` 페어링 쿠키가 필요합니다. `LATTICEAI_LOCAL_TOKEN=off`는 신뢰할 수 있는 단일 사용자 환경에서만 사용하세요 |
| CSRF 보호 | 단순 요청 + Origin 가드 | Bearer 인증이 없는 모든 `POST`/`PUT`/`PATCH`/`DELETE`는 JSON이거나, `X-Lattice-Client` 헤더가 있거나, 신뢰된 동일 사이트 `Origin`에서 와야 합니다. 쿠키 기반 요청은 그다음 Origin 검사도 통과해야 합니다. 구조화된 `CsrfReason` 열거형(`csrf.rs`)과 중앙 영문 오류 상수(`messages.rs`) |
| MLX 워커 | 토큰 필수, 루프백 포트 `4826` | 슈퍼바이저가 실행마다 `LATTICEAI_WORKER_TOKEN`을 생성합니다. 워커는 토큰 없는 모든 호출을 거부하며(`LATTICEAI_WORKER_ALLOW_NO_TOKEN=1`은 개발 전용 해제 옵션), Lattice/Hugging Face/LM Studio 캐시, `LATTICEAI_MODEL_DIRS`, 실시간 `local_model_discovery.json` 사용자 폴더 및 옵트인 `~/Downloads` 기준으로 경로를 정규화 검증해 순회와 심볼릭 링크 탈출을 차단합니다 |
| 데스크톱 Tauri 포트 & CSP | 제한된 루프백 범위 (`127.0.0.1:4825..=4834`) | 프로덕션 빌드는 `4825`를 우선 사용하되 충돌 시 `4825..=4834` 10개 명시 오리진(`tauri.conf.json` CSP, `'unsafe-inline'`·와일드카드 없음) 내에서만 폴백. `capabilities/default.json`은 로컬 전용이며 실행 시 선택한 오리진의 기본 창에만 원격 IPC를 허용합니다. 화면에서 트레이, 메뉴, 창을 변경할 수 없습니다. |
| 관리형 llama.cpp 엔진 | 루프백, 무작위 포트, 실행별 키 | 호스트는 `llama-server`를 `127.0.0.1`의 빈 포트에서 시작하고, 256비트 무작위 키를 명령행이 아닌 `LLAMA_API_KEY`로 넘긴다. 매니페스트나 SHA-256이 맞지 않는 고정 빌드는 실행하지 않는다. `--api-key`를 지원하지 않는 빌드도 실행하지 않는다 |
| API 키 저장 | OS 키링(`KeychainSecretStore`) 및 `0600` 원자적 폴백 | 인증 가드된 `POST/DELETE /api/cloud/config`로 관리하며, 비밀 원문은 로그나 API 응답에 절대 노출하지 않음 |
| 인스톨러 & `/setup/install` | 확인 토큰 및 허용 목록 게이트 | 마스킹된 명령 계획, 로컬 프로세스 감사, 서버 도출 `brew`/`pip`/`uv` 허용 목록만 실행 |
| 폴더 정리(삭제 파일 정리) | Dry-run | `POST /api/ingestion/folder/prune`은 명시적 `confirm` 시 그래프 서브트리만 제거(디스크 미수정) |
| Brain 저장소 | SQLite WAL | 단일 라이터 `GraphWriter`; PostgreSQL은 `Planned` |
| 채팅 자동 파일 읽기 | 비활성 | 임의 경로 읽기는 명시적 승인 필요 |
| 레거시 전역 그래프 읽기 | 비활성 | 호환성 옵션(`include_legacy_global`) 명시 시에만 허용 |
| 초대(Invitation) 인증 | 서명 및 만료 적용 | 정적 인증 쿠키 및 내장 기본 초대 코드 거부 |

### 인증, 세션 및 CSRF

- 비밀번호는 `lattice-auth::password`의 버전화 `$scrypt$` 해싱을 사용하며 패닉 `.expect()` 없이 `Result<String, PasswordError>`를 반환하고, 레거시 `{salt}:{key}` 해시와의 검증 호환성을 유지합니다.
- 세션 쿠키는 `HttpOnly`와 `SameSite=Lax`이며, 비루프백/공개 배포에서는 `Secure`를 함께 설정합니다.
- 세션 토큰은 로컬에 SHA-256 해시로만 저장되며 삭제·비활성화된 계정은 다음 요청에서 즉시 세션이 무효화됩니다.
- `sessions.json`의 유일한 쓰기 주체는 `lattice-auth`이며, Python 워커는 `mtime_ns`/`size` 변경 시(초당 1회 스로틀링) 재조회하여 부팅 후 로그인도 안전하게 인식합니다.
- POSIX 파일시스템에서 로컬 데이터 디렉터리는 `0700`, 원자적 JSON/세션 파일은 `0600` 권한으로 생성됩니다.
- `rust/lattice-auth/src/csrf.rs`는 구조화된 `CsrfReason` 열거형과 `rust/lattice-auth/src/messages.rs`의 상수(`CSRF_DENIED_DETAIL`, `CSRF_ERROR_CODE`)로 바이트 단위 일관된 HTTP `403` 응답을 반환합니다.
- 15.8.0부터 가드는 **쿠키 없는** 교차 사이트 "단순" 요청(`X-Lattice-Client` 헤더도 신뢰 `Origin`도 없는 `text/plain`, 폼, multipart 본문)을 `unmarked-simple-request` 사유로 거부합니다. 이전 릴리스는 로컬 소유자 모드에서 위조할 세션 쿠키가 없다는 이유로 이런 요청을 통과시켰습니다. 그래서 어떤 사이트의 페이지든 `fetch(..., {mode: "no-cors"})`로 `/api/cloud/config`에 `POST`해 클라우드 송신 대상을 공격자 엔드포인트로 바꿀 수 있었습니다. 저장된 키는 새 엔드포인트로 다시 전송되지 않았지만(`lattice-chat/src/cloud/keyref.rs`), 이후 클라우드 턴의 프롬프트는 전송될 수 있었습니다. 이제 클라우드 `base_url`은 루프백 서버가 아니면 `https://`여야 하며, 자격 증명이나 프래그먼트를 포함할 수 없습니다.

### 로컬 프런트 도어 (15.8.0)

루프백 호스트는 이 컴퓨터의 모든 프로세스와 모든 브라우저 탭이 접근할 수 있으므로, 더 이상 "localhost만 연결할 수 있다"는 가정에 의존하지 않습니다.

1. **Host 허용 목록**(`rust/lattice-host/src/gateway/host_guard.rs`)은 봉인된 `HarnessRouter`의 가장 바깥 계층입니다. `Host`가 이 컴퓨터가 아닌 요청은 어떤 핸들러, 메트릭 수집, 워커 프록시보다 먼저 `421`로 거부됩니다. 외부 접근이 가능한 배포(비루프백 바인드 또는 `LATTICEAI_MODE=public`)는 이미 인증을 요구하므로, `LATTICEAI_ALLOWED_HOSTS`로 목록을 고정하지 않는 한 모든 호스트 이름을 받습니다.
2. **설치별 토큰**(`rust/lattice-auth/src/install_token.rs`). 데스크톱 앱과 `ltcai serve`는 `LATTICEAI_LOCAL_TOKEN`의 기본값을 `required`로 둡니다. 토큰은 `O_EXCL` 방식으로 한 번 생성되어 `0600`으로 저장되고 상수 시간으로 비교됩니다. `~/.ltcai/host.json`(`lattice.host.v1`, `0600`)은 CLI와 VS Code 확장을 위해 포트와 함께 토큰을 게시하며, 정상 종료 시 파일을 제거합니다. 브라우저는 `/app?lattice_token=…`으로 페어링합니다. 이 요청은 `HttpOnly`, `SameSite=Strict` 쿠키와 `Cache-Control: no-store`, `Referrer-Policy: no-referrer`를 담아 `/app`으로 `303` 응답합니다. `ltcai open`은 토큰을 프로세스 인자에 두지 않고 비공개 리디렉션 파일로 이 과정을 수행합니다.
3. **포스처** — 제품 표면이 마운트되면 네이티브 `/host/*`, `/rust/*` 레인은 호스트 자체의 인증 상태로 열림/닫힘을 판단합니다. MLX 워커의 `/health`는 연산 프로세스를 설명할 뿐, 누가 호스트에 접근할 수 있는지를 말하지 않습니다. 15.8.0 이전에는 워커가 실행 중이면 이 레인들이 `401`을 반환했습니다.
- 초대 인증은 HMAC 서명, 만료 시간 제한, 서버 바인딩을 적용합니다.

### 파일, 워크스페이스 및 아카이브 안전성

- **사용자별 `AGENT_ROOT` 격리**: `IsolatedRootSpec`과 `resolve_isolated_agent_root`가 서버 측에서 `(user_id, tenant_id, workspace_id)` 단위로 작업 디렉터리를 분리하며, 공유 워크스페이스 멤버십이 검증되지 않으면 fail-closed(`workspace_access_denied`)합니다.
- **TOCTOU 방지 워크스페이스 I/O**: `rust/lattice-agent/src/tools/safe_io.rs`가 Unix에서는 `openat` + `O_NOFOLLOW` + `fstat`, Windows에서는 컴포넌트별 핸들 고정 `CreateFileW` + `GetFinalPathNameByHandleW`로 심볼릭 링크 탈출과 경로 경합을 차단합니다.
- **워크스페이스 소유권 강제**: 무결성 복구, 엔티티 병합·롤백, 지식 교정은 모든 대상의 워크스페이스 소유권을 검증해 교차 워크스페이스 요청을 HTTP `403`으로 차단하며, 전역 복구는 명시적 `require_admin` 권한이 필요합니다.
- **`.latticebrain` 아카이브 암호화**: Rust(`lattice-platform::portability::{archive, crypto}`)에서 RFC 7914 `scrypt` 암호문구 또는 X25519 + HKDF-SHA256 수신자 봉인, 상수 시간 MAC 검증(`ct_eq`)이 포함된 Encrypt-then-MAC(`SHA256-CTR` + `HMAC-SHA256`), ZIP 경로 탐색 차단(`validate_zip_entries`)을 수행합니다. 복원 시 세대 에폭을 올려 재시작 없이 즉시 반영됩니다.
- **아카이브 가져오기 및 복원**: 암호화 아카이브의 기본 가져오기 모드는 병합입니다. 기존 행과 첨부 파일의 내용은 보존되며 충돌은 병합 보고서에 표시됩니다. 교체 적용에는 `confirm: true`가 필요합니다. 미리보기는 현재 저장소 기준의 예상 결과입니다. ZIP 읽기와 쓰기에는 크기 제한이 적용됩니다. 새 파일은 `workspace_exports` 또는 플랫폼 경로 목록 `LATTICEAI_ARCHIVE_EXPORT_ROOTS`에 지정한 기존 디렉터리에 저장됩니다. 복원할 그래프와 첨부 파일은 적용 전에 준비되며 복원 전 백업은 보존됩니다.
- **데스크톱 및 확장 보안** Tauri 프로덕션 빌드는 `127.0.0.1:4825`를 우선 사용하며 충돌 시 `4825..=4834` 내에서 빈 포트를 선택합니다. `tauri.conf.json`의 CSP에는 오리진 10개를 명시하며 와일드카드와 `unsafe-inline`을 금지합니다. 모든 포트가 점유되면 `gateway_error`로 중단합니다. 셸은 게이트웨이 상태 전환을 직렬화하고 원격 탐색과 IPC를 선택한 오리진으로 한정합니다. 재시작과 종료는 트레이에서 처리합니다. `vscode-extension`은 오리진 변경 시 기존 인증 정보와 일회용 승인을 지우고 늦게 도착한 이전 연결 결과를 버립니다. `browser-extension`은 포트 `4825`에만 호스트 권한을 부여하고 승인 결정을 노출하지 않습니다. 자동 수집 직전에 양식 요약과 별도로 비밀번호 필드를 검사합니다.
- **정적 보안 분석 및 공급망 게이트**: Python CI는 Ruff `"BLE"`(포괄적 `except Exception` 금지), McCabe `max-complexity <= 20`, 프로덕션 `S608` SQL 규칙, 최소 범위 Bandit 파일별 예외(`S603`, `S105`, `S108`)를 강제합니다. 모든 GitHub Actions `uses:`는 불변 커밋 SHA로 고정되고, 멀티스테이지 `Dockerfile`은 모든 베이스 이미지를 SHA256 다이제스트로 고정합니다.
- **신뢰할 수 없는 모델 헤더**: GGUF, safetensors, `config.json` 헤더는 의존성이 가벼운 `lattice-model-manifest` 크레이트가 파싱합니다. 이 크레이트는 할당하기 전에 키·텐서·문자열·배열·헤더 길이를 제한하고 층 수를 1,024개로 묶습니다. 파서는 `cargo-fuzz` 대상(`rust/fuzz`: `gguf_header`, `safetensors_header`, `model_config`)이며, CI가 AddressSanitizer와 디버그 단언을 켜고 대상마다 60초씩 돌립니다. 안정 툴체인의 변이 시험은 풀 리퀘스트마다 모든 잘린 입력과 시드 변이 18,000개를 다시 돌립니다.

### 에이전트 및 도구 안전성

- `AgentRuntime` 미리보기/준비 점검은 도구를 실행하지 않으며, 자동 승인 대상이 아닌 계획은 명시적 사람 승인이 필요합니다.
- 모든 상태 변경 도구는 `MUTATING_TOOL_INVENTORY`로 추적됩니다. 기존 파일 수정·삭제는 원본 콘텐츠 SHA를 기록하는 `change_proposal`로 스테이징되며 동시 수정 충돌 시 `409`로 fail-closed 합니다.
- 검증기는 `standard`/`compact`/`guided` 모든 프로필에서 검증 불가·실패 결과를 `NEEDS_REVIEW`로 fail-closed 처리합니다.
- `guided` 프로필은 JSON 포맷 요구만 제거할 뿐 권한 게이트·루프 가드·쓰기 전 스냅샷·`sanitize_write_content`를 동일하게 유지하며 예시 프롬프트 복사(`COPIED_EXAMPLE`)를 거부합니다.
- 명령 실행 도구는 고정된 실행 파일 허용 목록과 정제된 환경을 사용하며 인터프리터·경로 탐색·심볼릭 링크 탈출·위험 `find`/ripgrep 옵션을 거부합니다.
- `POST /mcp`는 OpenAPI 계약 내부에 마운트되어 에이전트 카탈로그와 동일한 `check_governance`를 공유하며, MCP·플러그인은 전용 승인 토큰 없이 로컬 파일/문서 도구를 호출할 수 없습니다.
- 비밀 값과 PII는 로그, 감사 페이로드, `LoopTrace`, 클라우드 이그레스, 포스처 게이트된 `GET /host/diagnostics` 출력 전에 `lattice-base::redact`에서 중앙 마스킹됩니다.
- 가르친 업무 명세(15.4.0)는 소유자 전용입니다. 모델은 규칙을 제안만 할 수 있고, 활성화하려면 시험 사례를 통과해야 하며, 실행은 리비전을 고정합니다. 필드 판정기는 원문 문서 속 지시를 규칙으로 채택하지 않고(간접 프롬프트 주입 방어), 일치하는 원문 문장이 없는 값은 미정으로 보고합니다. 가르친 `skill.*` 패키지는 에이전트 카탈로그·하네스 레지스트리·MCP에서 설치 스킬을 가릴 수 없습니다.
- `/harness/run`은 검색 전에 호출자의 워크스페이스와 조회자를 해석하고, 구조 오버레이 노드는 `private`을 상속하므로 비공개 업로드가 다른 사용자의 하네스 문맥에 들어가지 않습니다. 하네스 카탈로그에 투영된 `skill.*`, `mcp.*` 도구는 읽기 전용입니다.
- 모델 교대 체크포인트는 SHA-256으로 결속되며, `load_scoped` 격리를 거쳐 같은 워크플로·워크스페이스에서만 수락됩니다.

### 외부 통신

기본 텔레메트리는 없습니다. 클라우드 모델 호출, 모델 다운로드, Brain Network 피어 교환, 업데이트 확인, 마켓플레이스 새로고침, 동의된 `/setup/install` 패키지 설치는 모두 명시적 설정과 사용자·관리자 실행이 필요합니다.

- `visibility: "private"` 문서는 소유자가 질문해도 클라우드로 보내지 않습니다. 조각·절·표·이미지를 보낼 때도 원본의 현재 설정을 확인합니다. 그래프를 열면 이전에 지정한 기기 전용 표시를 검색용 데이터에도 반영합니다. 업그레이드 전에는 해당 문서가 있다면 클라우드 대화를 끄고 이전에 전송된 내용은 제공자 기록에서 확인하세요.
- **감사 및 제안 기반 클라우드 턴**: 모든 클라우드 턴은 양 모드 모두에서 `sensitive`/`private`/`do_not_share` 노드와 비밀 파일을 차단하고 PII/비밀을 마스킹하며, 상한 토큰 예산과 형태 전용 `cloud_egress` 감사 기록을 남긴 뒤 추출 지식을 `kg_cloud_expansion` 검토함 제안으로 스테이징합니다(`auto_commit` 기본값 `false`). 요청 단위 `network_mode: "local_only"`가 항상 우선합니다.
- **용도별 규칙**: 모든 HTTP 클라이언트는 `lattice-egress`에 용도를 밝힙니다. 규칙을 벗어난 요청과 리디렉션은 연결 전에 거부하며, 리디렉션은 다른 출처로 본문을 옮기지 않습니다.
- **단일 외부 통로**: `lattice-host`와 데스크톱 앱은 시작할 때 외부 전송 프록시 하나를 설치합니다. 다른 컴퓨터로 가는 요청은 보내기 전에 감사 체인에 `egress_send`로 저장하며, 저장에 실패하면 보내지 않습니다. API 키는 프록시의 금고에 두고 해당 출처로 가는 요청에만 붙입니다. 실행 중 개인 문서와 함께 웹 페이지, 화면, MCP 응답을 읽었다면 도구의 외부 요청을 거부합니다. 권한, 네트워크 모드, 경계 정책을 바꾸면 새 정책 세대가 시작되어 열린 연결을 닫습니다. 빌드에 `lattice-egressd`의 SHA-256이 들어 있으면 그 프로그램이 연결을 맡고, 없으면 호스트가 직접 연결하며 시작 로그에 이를 남깁니다. 호스트가 시작하는 프로그램도 제한합니다. `git`, 빌드 스크립트, Python 워커, 모델 서버는 이 컴퓨터 안에서만 연결할 수 있습니다. 클라우드 CLI, `pip`, `uv`, `brew`, Ollama, 배포 스크립트에는 암호가 걸린 로컬 통로를 주며, 이 통로는 정해진 호스트만 열고 같은 프록시를 지납니다. 내용은 암호화되어 있어 기록하고 끊을 수는 있지만 비밀 값이 있는지 검사하지는 못합니다. macOS에서는 Seatbelt로 강제합니다. Linux에서는 seccomp와 Landlock으로 강제합니다. 프로그램과 그 프로그램이 시작한 모든 프로그램은 UDP, raw 등 특수 소켓을 쓸 수 없고, TCP 연결은 Lattice AI가 주소를 확인한 뒤 대신 엽니다. 이 기능에는 Landlock을 켠 Linux 5.19 이상, x86-64 또는 ARM64, 그리고 `pidfd_getfd`를 허용하는 컨테이너가 필요합니다. Docker 기본 프로필은 이를 허용하지 않습니다. 하나라도 없으면 프로그램이 프록시를 거치지 않고 연결할 수 있으며, `GET /admin/offline-bundle`의 `programs_confined`가 `false`로 나옵니다. 이 컴퓨터를 쓸 수 있는 프로그램은 다른 프록시를 포함해 같은 컴퓨터의 서비스에 연결할 수 있고, root로 실행한 프로그램은 막을 수 있다고 보장하지 않습니다. Windows에서는 설치 프로그램이 관리자 권한으로 한 번 넣는 규칙으로 강제합니다. `lattice-egressd`가 프로그램을 로컬 사용자 그룹(`S-1-2-0`) 없이 시작하고, Windows는 이 그룹이 없는 프로그램과 그 프로그램이 시작한 모든 프로그램을 이 컴퓨터 안에만 연결하게 합니다. 이런 프로그램도 이 컴퓨터의 서비스에는 모두 연결할 수 있고, 아무 데도 연결하면 안 되는 프로그램도 마찬가지입니다. 이름 조회는 여전히 시스템의 DNS 서비스가 합니다. 규칙이 없으면 `programs_confined`가 `false`이고, 프로그램은 프록시 설정으로만 안내됩니다. 자체 샌드박스를 쓰는 macOS의 `brew`는 프록시 설정을 무시할 수 있습니다. LM Studio 앱은 자체 연결을 그대로 씁니다.
- **팩의 외부 연결**: 연결을 계속 유지하는 팩도 같은 프록시를 씁니다. `lattice-egressd`가 연결을 암호화하고, 시스템의 인증서 목록으로 상대를 확인하며, IMAP·SMTP·MQTT에 로그인합니다. 팩이 보내는 조각마다 비밀 값이 있는지 검사하고 기록하며 허가에서 차감하고, 권한이 바뀌면 연결을 닫습니다. 관리자가 그 팩에 허용한 호스트에만 연결합니다. 로그인 정보는 한 사람, 한 팩, 최대 네 개의 주소에만 속하며 어떤 경로도 비밀 값을 돌려주지 않습니다. 비밀 값은 macOS 릴리스 빌드에서는 시스템 키체인에, 그 밖에는 해당 계정만 읽을 수 있는 파일에 둡니다(`LATTICEAI_DEVICE_KEY_STORE=file`로 파일을 강제할 수 있습니다). 암호화하지 않는 연결은 이 컴퓨터 안과 로컬 네트워크의 1883번 포트 브로커뿐이며, 후자에는 비밀번호를 보내지 않습니다.
- **연결된 기기**: 관리자가 켜기 전에는 꺼져 있으며, 그때까지 포트를 열지 않고 키도 만들지 않습니다. QUIC은 UDP를 쓰므로 외부 전송 프록시를 지날 수 없습니다. 그래서 `lattice-egress`가 전용 용도 `paired_device`로 이 소켓 하나만 직접 엽니다. 먼저 허가와 감사 기록이 있어야 하고, 루프백·사설·링크 로컬 주소에만 닿으며, 네트워크 모드나 권한이 바뀌면 닫습니다. 중계 서버는 다른 호스트처럼 외부 전송 프록시를 거칩니다.
  - 양쪽은 TLS에서 Ed25519 키를 증명합니다. 모르는 기기는 연결 코드가 보이는 동안에만 접속할 수 있습니다. 코드는 180초 동안 유효하고 다섯 번까지만 틀릴 수 있으며, 두 사람이 같은 숫자 6자리를 확인하기 전에는 아무것도 신뢰하지 않습니다. 해제하면 열린 연결을 닫고 작업 공간 키를 바꾸며 그 기기는 다시 연결할 수 없습니다.
  - 변경 내용은 작업 공간마다 다른 키로 봉인합니다. 중계 서버는 크기가 같은 프레임, 두 기기의 키와 주소, 시각, 전송량만 보고 내용이나 이름은 볼 수 없습니다.
  - 비공개와 `local_only` 지식은 동기화, 교환 파일, 다른 기기에 맡기는 작업 어디에도 넣지 않습니다. 화면, 허가 정보, 입력 보호 작업도 보내지 않습니다.
  - 기기 키는 macOS 릴리스 빌드에서는 시스템 키체인에, 그 밖에는 해당 계정만 읽을 수 있는 파일에 둡니다(`LATTICEAI_DEVICE_KEY_STORE=file`로 파일을 강제할 수 있습니다). 해제한 기기에도 이미 받은 내용은 남습니다.
- **음성**: 듣기, 읽어 주기, 회의 기록은 네트워크가 없고 음성 모델만 읽을 수 있는 샌드박스 프로세스 `lattice-inferd`에서 실행합니다. 소리는 저장하거나 외부로 보내지 않습니다. 실시간 소켓은 출처와 세션을 확인하고, 소리 조각을 보낼 때마다 그 사람이 답변을 들을 권한이 남아 있는지 다시 확인합니다. 회의록과 받아 적은 내용은 본인만 볼 수 있으며, 본인이 저장하기 전에는 그래프에 들어가지 않습니다. 모델은 관리자가 요청할 때만 내려받고 SHA-256을 확인합니다.
- **팩**: 신뢰하는 키로 서명한 번들만 설치하고, 바뀐 번들은 거부합니다. 관리자가 그 버전의 권한에 정확히 동의해야 실행되며, 권한이 달라지면 다시 동의를 받습니다. WASM 팩은 `lattice-pluginhostd`에서, 네이티브 팩은 Seatbelt나 bubblewrap 샌드박스에서 실행합니다. 네이티브 팩은 네트워크에 직접 연결할 수 없고 전용 폴더와 메모리·시간·출력 한도를 받습니다. 그래프, 문서, 모델, 네트워크 호출은 실행을 시작한 사람의 권한으로 호스트가 하나씩 허용 여부를 정합니다. 데이터를 보내거나 되돌릴 수 없는 작업은 매번 승인을 받습니다. 키를 신뢰한다는 것은 그 게시자의 프로그램을 신뢰한다는 뜻이며, 신뢰를 취소하면 해당 팩이 바로 멈춥니다. 샌드박스가 없으면 아무것도 실행하지 않습니다. 팩이 가져온 화면은 별도 루프백 포트(4845~4854)에서 제공하고, 네트워크·저장소·같은 출처·Tauri에 접근할 수 없는 샌드박스 프레임에 표시합니다. 화면은 자기 팩의 동작을 실행해 달라고 요청하는 일만 할 수 있습니다.
- **가까운 기기용 페이지**: 관리자가 팩 하나의 페이지를 최대 두 시간 동안 열기 전에는 꺼져 있습니다. 그때까지 포트를 열지 않고 인증서도 만들지 않습니다. 열면 사설 네트워크의 포트 하나(4855~4864)에서만 TLS로 기다립니다. 인증 기관은 이 컴퓨터에서 만들며 이 컴퓨터의 이름과 사설 주소에만 유효합니다. 주소에는 무작위 256비트가 들어갑니다. 기기가 남기는 내용은 링크 안에만 있는 비밀 값으로 봉인되므로, 서버는 읽을 수 없는 데이터를 정해진 한도 안에서 보관하거나 넘겨줄 뿐입니다. 페이지는 다른 곳과 통신할 수 없고, 앱 자체의 경로는 여기에 없습니다.
- **권한 토큰**: 에이전트 실행마다 사용자, 워크스페이스, 도구, 파일, 웹 포트, 예산을 정한 서명 토큰을 발급합니다. 수명은 15분이고 해당 실행만 갱신할 수 있습니다. 도구 호출, 카탈로그 호출, 웹 리다이렉트마다 이 토큰을 검사합니다. 실행을 대신하는 쪽에는 더 좁은 토큰만 줄 수 있고, 원래 실행이 끝나면 함께 끝납니다. 역할이나 정책이 바뀌면 토큰이 끝나므로 실행을 다시 시작해야 합니다. 서명 키는 메모리에만 있습니다.
- **이중 클라우드 자격 증명**: `api_key`(OpenAI 호환, 무과금 `GET /models` 라이브 프로브)와 `cli_oauth`(중립 임시 디렉터리·120초 타임아웃의 로컬 OAuth `agy`/`grok`)를 지원합니다.
- **웹 페이지 캡처**: 공인 IP를 해석·고정하고 사설/예약 대역을 거부하며 모든 리다이렉트를 재검사하고 프록시 환경 변수를 무시하며 텍스트 스트림을 4 MiB로 제한합니다.

### 보안 민감 환경 변수

| 변수 | 필수 여부 | 용도 |
| --- | --- | --- |
| `LATTICEAI_DEPLOY_HOSTS` | 선택, 기본 없음 | 배포 스크립트가 연결할 수 있는 호스트(쉼표로 구분, 점으로 시작하면 하위 이름 전체 포함) |
| `LATTICEAI_REQUIRE_AUTH` | 선택, 루프백 기본 꺼짐 | 로컬 모드에서도 인증 강제(공개 또는 비루프백 바인딩 시 필수) |
| `LATTICEAI_ENGINE_DIR` | 선택 | SHA-256으로 검증하는 고정 엔진 빌드 디렉터리(기본값 `<데이터 디렉터리>/engines`) |
| `LATTICEAI_INVITE_GATE_ENABLED` | 선택, 기본 꺼짐 | 무제한 회원가입을 열지 않고 서명 초대 온보딩 활성화 |
| `LATTICEAI_INVITE_CODE` | 초대 게이트 활성화 시 권장 | 운영자가 생성한 무작위 초대 코드(미지정 시 설치별 비공개 값 자동 생성, 공용 기본값 없음) |

## 다중 사용자 데이터 범위 (14.2.0)

- 인증이 필수인 환경에서 다른 사용자 소유의 대화 파생 그래프 노드는 그래프, 검색, 컨텍스트, 메모리, Brain, 연대기, 커맨드 센터 읽기에서 숨깁니다(`rust/lattice-graph-store/src/viewer_scope.rs`). 이전 버전에서는 로그인한 사용자가 다른 사용자의 대화 본문을 검색할 수 있었습니다.
- 문서, 업로드, 노트는 기본적으로 워크스페이스 전체에 공유됩니다. 넣을 때 `visibility: "private"`으로 표시하면(화면의 공개 범위 선택, `x-lattice-visibility: private` 헤더, `ltcai ingest --private`) 인증이 필수인 환경에서 그 항목과 거기서 읽어 낸 내용이 검색, 벡터, 그래프, 목록, 내보내기에서 넣은 계정에만 보입니다. 관리자가 만든 전체 백업에는 들어갑니다.
- 가든 노트(`POST /garden`)에는 소유자가 기록되지 않아 비공개로 표시할 수 없습니다. 한 컴퓨터의 모든 계정이 개인 워크스페이스를 함께 쓰므로 가든 노트와 비공개로 표시하지 않은 문서는 서로 읽을 수 있습니다. 읽을 사람을 제한하려면 조직 워크스페이스를 쓰세요.
- 16.1.1부터 개인 워크스페이스의 워크플로, 에이전트 실행, 스냅샷, 타임라인 이벤트, 접속 상태와 기억·워크플로·실행에서 생긴 그래프 노드는 만든 계정에만 보입니다. 조직 워크스페이스에서는 구성원이 봅니다. 검토 항목과 파일 변경 제안은 어느 워크스페이스에서나 대상 계정만 열 수 있습니다.
- 16.1.1부터 헤더, 쿼리, JSON 본문에서 조직 워크스페이스를 지정한 요청은 구성원이어야 합니다(`rust/lattice-host/src/gateway/isolation.rs`).
- 관리자 내보내기, 백업, 공유 라우트에는 뷰어 필터가 적용되지 않습니다.
- 15.4.0부터 `.latticebrain` 아카이브에는 내구 워크플로와 하네스 기억 데이터베이스도 들어갑니다. 아카이브에는 호스트의 모든 워크플로와 하네스 기억이 담긴다고 보고 다루세요. 복원 시 사이드카마다 SHA-256과 SQLite 무결성을 검증하고, 교체된 파일은 `sidecar_backups/`에 보관합니다.
- 컬렉션 실행 기록(`collection_runs`)과 ‘만약에’ 시나리오는 로컬 전용이며 소유자 범위로 제한됩니다.

## 공개 배포 가이드

Lattice AI를 `localhost` 외부에 노출할 경우:

1. `LATTICEAI_MODE=public` 및 `LATTICEAI_REQUIRE_AUTH=true`를 설정하세요.
2. 일반 회원가입을 닫아 두고 추가 사용자 온보딩이 필요할 때만 서명 초대 게이트를 사용하세요.
3. 리버스 프록시(nginx / Caddy) 앞단에서 HTTPS를 종단하고 `LATTICEAI_CSRF_TRUSTED_ORIGINS`를 구성하세요.
4. 영구 스토리지를 마운트하고 방화벽에서 포트 `4825` 접근을 프록시로 제한하세요.
5. 배포 전 `ALLOWED_COMMANDS`, CORS, 레이트 리미트, 그래프 노출 설정을 점검하세요.

## 알려진 제한 사항

- 유료 인증서가 없으면 macOS 패키지는 ad-hoc 서명이고 Windows 설치 파일은 서명이 없습니다.
- 호스트가 실행한 셸 명령과 클라우드 CLI는 스스로 연결을 열며, 위의 HTTP 규칙이 이를 보지 못합니다.
- 로컬 파일 보안은 사용자의 OS 계정, 디스크 암호화, 백업 정책에 의존합니다.
- 클라우드 모델 프롬프트는 사용자가 명시적으로 활성화한 뒤 해당 공급자의 정책을 따릅니다.
- 신뢰된 로컬 관리자는 Lattice AI 외부에서 로컬 파일과 프로세스 메모리를 검사할 수 있습니다.
- 네이티브 ONNX 모델 파일은 설치·로드 시 SHA-256으로 검증합니다. 질의 중에는 모델을 내려받지 않으며, 이미지 인덱스는 소유자 범위로 분리합니다.
- Linux 데스크톱의 Tauri 2.13과 대화상자 플러그인 2.9.0은 GTK 0.19 및 glib 0.22.11을 사용해 GHSA-wrw7-89jp-8q8g의 영향 범위를 벗어납니다.

## 15.8.0 변경 사항

Chrome에서 확장 ID를 확인한 뒤 macOS 또는 Linux에서 `ltcai pair-browser EXTENSION_ID`를 실행하세요. 이 명령은 해당 ID만 허용하는 Native Messaging 호스트를 등록합니다. 저장된 포트가 없으면 확장은 시작할 때마다 `~/.ltcai/host.json`에서 루프백 포트와 설치 토큰을 읽습니다. **연결 설정 저장**을 눌러 접근을 허용하세요. 자동 검색 토큰은 브라우저 저장소에 복사하지 않습니다. 수동으로 저장한 포트가 우선합니다.

사용자, 세션, 초대, 권한, 훅, 에이전트, MCP, SSO, VPC 및 퍼널 상태는 비공개 `local_state.sqlite`의 버전별 행에 저장됩니다. 기존 JSON은 최초 읽기에서 가져오고 쓰기 시 호환용 복사본을 유지합니다. 세션 토큰은 해시 처리 후 저장합니다. 이 데이터베이스에는 인증 정보가 있어 공유용 Brain 내보내기에 포함하지 않습니다. 복구하려면 호스트를 종료한 뒤 데이터 디렉터리 전체를 백업하고 함께 복원하세요.
