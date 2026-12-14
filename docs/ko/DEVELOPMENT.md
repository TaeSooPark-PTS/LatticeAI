[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../DEVELOPMENT.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./DEVELOPMENT.md)

# Lattice AI 개발 가이드

[첫 30분 개발자 안내서](MINIMAL_MENTAL_MODEL.md)

[Developer Quick Start](../../README.ko.md#developer-quick-start)에서 파일 등록과 검색을 먼저 확인하세요. 앱을 이미 띄웠다면 [아키텍처의 코드 지도](ARCHITECTURE.md#수정할-코드-찾기)에서 수정하려는 기능이 어디에 있는지 찾을 수 있습니다.

## 크레이트 이동 검증

수집 코드를 바꿀 때는 `rust/`에서 `cargo nextest run -p lattice-ingest-core -p lattice-ingest -p lattice-code-grammar -p lattice-rag`를 실행합니다. 코어 시험은 파싱과 변경 사항 대조를, 라우트 시험은 기존 공개 경로와 권한 검사, 그래프 쓰기를 검증합니다. 수집과 RAG는 `lattice_code_grammar::ast`에서 코드 분할을 공유합니다. CI에서 `cargo xtask layers`로 수집 의존성을 검사합니다. 수집 크레이트 중 하나를 RAG의 의존성에 다시 추가하면 검사가 실패합니다.

검색 코드를 바꿀 때는 `rust/`에서 `cargo nextest run -p lattice-search -p lattice-retrieval -p lattice-rag -p lattice-chat`를 실행합니다. `lattice-search`(L2)가 BM25F, 네이티브 HNSW, 벡터, 하이브리드, 시간 순위, 재순위, 근거 검증, 문맥 조립 엔진을 가집니다. 검색 상태(`lattice_search::state`)와 네이티브 HNSW 색인(`lattice_search::hnsw`), `eval` Cargo 기능 뒤의 RAG 평가 도구(`lattice_search::eval`)도 함께 담으며 HTTP 의존성은 없습니다. `lattice-retrieval`(L3)은 기억·브레인·연대기·명령 센터·컬렉션·근거·정원·지식 그래프·검색 라우트와 RAG 평가 게이트를 유지하며, 호출자는 엔진 모듈을 `lattice_search::`에서 직접 임포트합니다. `lattice-platform-agent`, `lattice-chat`, `lattice-rag`, `lattice-bench`는 엔진에 직접 의존하므로 라우트를 고쳐도 다시 컴파일되지 않습니다. `lattice-rag`는 엔진을 조합하고 호스트만 쓰는 L3 기능 크레이트이며, 재현율 시험은 `eval`을 켠 개발 의존성으로 `lattice_search::eval::rag_eval`을 씁니다. `cargo xtask layers`는 새로운 크레이트 간 `pub use lattice_*` 재수출도 거부하므로, 옮긴 모듈은 예전 경로에 남기지 않고 소유 크레이트에서 임포트합니다.

엔진은 `lattice_engine::sys`에서 llama.cpp 바인딩을 관리합니다. `include/llama.h`와 `lib/`가 있는 디렉터리로 `LATTICEAI_LLAMA_CPP_DIR`를 설정하고 `rust/`에서 `cargo check -p lattice-engine --features native-llama`를 실행합니다. 기본 빌드는 스텁을 사용합니다. `perf_bench`와 `harness_bench`는 모두 `cargo run -p lattice-bench --example <name> -- <args>`로 실행합니다. 스케줄러와 인덱스 라우트는 `lattice_ingest::jobs`에서 가져옵니다. 큐 데이터 이전은 필요하지 않습니다.

플랫폼 코드를 바꿀 때는 `rust/`에서 `cargo nextest run -p lattice-platform-state -p lattice-platform-knowledge -p lattice-platform-core -p lattice-platform-agent -p lattice-host`를 실행합니다. `lattice-platform-state`에서 워크스페이스 작성자와 검토 원장을 확인합니다. 호스트는 지식 라우트를 직접 등록하고 동등성 시험은 기존 공개 경로를 사용합니다. `lattice-platform-core`가 나머지 에이전트 독립 라우트를 가지고, `lattice-platform-agent`은 도구 표면과 에이전트 커널을 호출하는 거버넌스 처리기를 유지합니다. 어느 도메인이 어디에 있는지는 [`lattice-platform-agent` 구조](crates/lattice-platform-agent-ARCHITECTURE.md)에 있습니다.

지식과 상태를 분리한 커밋의 이동 증명 명령은 다음과 같습니다. `cargo xtask move-proof 25d3fa9b --map crate::knowledge=crate --map crate::http_reply=lattice_auth::http_reply --map crate::adminops::admin=crate::org_policy --map crate::workspaceos::workspace=lattice_platform_state::workspace --map crate::governance::review_queue=lattice_platform_state::review_queue --map super::audit=lattice_audit::audit --map lattice_auth::workspace_scope_from_request=crate::workspace_scope_from_request --allow rust/lattice-xtask/move_proofs/platform_knowledge.json -- rust/lattice-platform-core/src rust/lattice-platform-knowledge/src rust/lattice-platform-state/src rust/lattice-auth/src rust/lattice-host/src/gateway/product.rs`.

수집과 검색 이동에는 기록된 증명이 있습니다. `cargo xtask move-proof 680dfe59 --map lattice_ingest=lattice_ingest_core --map lattice_core::tokens=lattice_base::tokens --allow rust/lattice-xtask/move_proofs/ingest_core.json -- …`와 `cargo xtask move-proof 369859c3 --map lattice_retrieval=lattice_retrieval_engine -- rust/lattice-retrieval/src rust/lattice-retrieval-engine/src`입니다. 플랫폼 이동은 `cargo xtask move-proof 24679d5c --map lattice_platform=lattice_platform_core -- rust/lattice-platform/src rust/lattice-platform-core/src rust/lattice-agent/src/kernel/workflow`입니다. 워커 시임 이동은 `cargo xtask move-proof cd6889d2 --map lattice_core::worker=lattice_inference::worker --map lattice_core::llm_http=lattice_inference::llm_http --map lattice_core::embedding_contract=lattice_inference::embedding_contract --map lattice_core::sha256_bytes=lattice_base::runtime::sha256_bytes --map lattice_core::graph_write::pyaux::hex_lower=lattice_base::runtime::hex_lower --map crate::embeddings::EmbeddingIndexContract=crate::embedding_contract::EmbeddingIndexContract --map crate::chat_layout=lattice_base::chat_layout --map crate::db=lattice_store --map crate::sha256_bytes=lattice_base::runtime::sha256_bytes -- rust/lattice-core/src rust/lattice-base/src rust/lattice-inference/src rust/lattice-agent/src`입니다. 연결·마스킹 이동은 `cargo xtask move-proof 2ee122e6 --map lattice_core::redact_pii_and_secrets_value=lattice_base::redact::redact_pii_and_secrets_value --map lattice_core::redact_pii_and_secrets=lattice_base::redact::redact_pii_and_secrets --map lattice_core::messages=lattice_base::messages --map lattice_core::db::open_read_write=lattice_store::open_read_write --map lattice_core::redact=lattice_base::redact --map lattice_core::chat_layout=lattice_base::chat_layout --map lattice_core::db=lattice_store --allow rust/lattice-xtask/move_proofs/store_base.json -- rust/lattice-core/src rust/lattice-base/src rust/lattice-store/src rust/lattice-agent/src`입니다.

저장소 루트에서 `cargo xtask move-proof BASE -- OLD_PATH NEW_PATH`를 실행합니다. 메서드를 옮긴 원본 파일과 대상 크레이트를 모두 지정합니다. 기준 커밋과 미추적 Rust 파일을 포함한 현재 트리에서 함수 이름 및 토큰화한 본문의 SHA-256별 개수를 비교합니다. 메서드와 트레이트 기본 구현도 대상입니다. Rust 경로의 모듈 접두사가 바뀌면 `--map old::module=new::module`을 지정하고, 다시 내보낸 항목을 전체 경로로 부르면 `--map old::item=new::module::item`으로 맞춥니다. `json!` 같은 매크로 본문 안의 경로는 정규화하지 않으므로 그 안에서 바뀐 호출은 `--allow`로 기록할 차이로 나타납니다. 본문을 의도적으로 변경한 경우 `--allow FILE`로 각 차이와 사유를 연결한 JSON 객체를 제공할 수 있습니다. 쓰이지 않은 예외도 검사 실패로 처리합니다.

## 소스에서 웹 스튜디오 실행

macOS나 Linux의 저장소 루트에서 Python 3.11 이상, Node.js 22.12 이상(또는 지원되는 최신 Node 버전), CI와 동일한 Rust 1.100.0, Developer Quick Start에 나온 빌드 도구를 준비합니다. 각 명령을 순서대로 실행하세요.

```bash
python3 -m venv .venv
.venv/bin/python -m pip install -e ".[dev]"
npm ci
cargo build --locked --manifest-path rust/Cargo.toml -p lattice-host
LATTICEAI_HOST_BIN="$PWD/rust/target/debug/lattice-host" \
  LATTICEAI_WORKER_PYTHON="$PWD/.venv/bin/python" node bin/ltcai.js
```

[웹 스튜디오](http://127.0.0.1:4825/app)를 엽니다. `4825`가 사용 중이었다면 호스트가 출력한 포트로 접속하세요. Apple Silicon의 MLX로 대화를 시험하려면 `.venv/bin/python -m pip install -e ".[local]"`로 로컬 모델 의존성을 추가합니다.

화면을 수정할 때는 다른 터미널에서 `npm run frontend:dev`를 실행하세요. 워커만 수정할 때는 `LATTICEAI_PORT=4835 npm run dev`로 실행하면 Python 연산 워커가 변경 시 다시 시작합니다.

## 변경 사항에 맞는 검사

작업 중에는 영향 범위가 가장 작은 게이트부터 실행하고, 넓은 범위의 런타임·API·UI·릴리스 커밋 전에는 아래 전체를 통과시키세요.

```bash
npm run lint
npm run typecheck
npm run test:frontend
npm run test:unit
npm run docs:check-links
npm run rust:lint          # fmt --check + clippy -D warnings
npm run rust:test
```

해당 표면을 수정했을 때 추가로 실행하는 명령어:

```bash
npm run test:integration
npm run test:visual
npm run test:coverage
npm run test:frontend:coverage
npm run desktop:tauri:check
npm run release:evidence
npm run release:artifacts
npm run release:validate
```

### `npm run lint` — 10개 항목 실행 순서

1. `lint:python` — `ruff format --check .` 및 `ruff check .`(`"BLE"` 광범위 예외 탐지, `C901` 예외 없는 전역 McCabe `max-complexity <= 20`, 프로덕션 `S608`, 최소 Bandit 파일별 예외 포함) 후 `mypy`.
2. `lint:visual` — 모든 `tests/visual/*.js`, `*.cjs`, `tests/visual/mock_server/*.cjs`에 `node --check`.
3. `lint:frontend` — `scripts/lint_frontend.mjs`(TypeScript 7.0.2 `"noUncheckedIndexedAccess": true` `tsc --noEmit` + 정적 검사).
4. `frontend:openapi:check` — 저장소에서 `npm ci`를 실행하면 Rust 계약 조각에서 OpenAPI 명세와 타입을 만듭니다. 계약을 수정한 뒤 `npm run frontend:openapi`를 실행하세요. 패키징과 화면 검사 전에 `npm run build:assets`를 실행합니다. 생성 파일은 커밋하지 않습니다.
5. `scripts/check_i18n_literals.mjs` — `frontend/src` TS/TSX 내 사용자 노출 리터럴 금지.
6. `check:i18n-namespaces` — 지연 로드 청크는 자신이 임포트한 i18n 네임스페이스 키만 참조 가능.
7. `check:bundle` — 초기 JS gzip 번들 150 KiB 미만 유지(`React.lazy` 활용).
8. `check:server-i18n` — `scripts/check_server_i18n.mjs`의 `LOCALIZED` 라우터 5개 모두 `http_error` / `translate` 사용을 강제하고 비라우터 헬퍼(`worker_resilience.py`)를 `NON_ROUTER_HELPERS`에 명시 등록해 미분류 `latticeai/api/*.py` 모듈 추가 시 즉시 실패(`exit 1`, `0 unclaimed`).
9. `scripts/check_release_evidence_bound.mjs` — 릴리스 증거 바인딩 검사.
10. `check:max-file-lines` — 파일당 최대 1,000줄 제한 검사.

11.8.0에서 로컬 체인에서 제거된 세 항목(`check:python`, `check:legacy-debt`, 로컬 확장 테스트)은 CI에서 직접 처리되므로 다시 추가하지 않습니다. 자세한 내용은 [CI_AND_RELEASE_GATES.md](../CI_AND_RELEASE_GATES.md)를 참고하세요.

### 커버리지 하한

Python(`[tool.coverage.report] fail_under = 90`, `pyproject.toml`)은 **라인 커버리지** 하한입니다(`npm run test:coverage`). 프론트엔드(`vitest.config.mts`)는 `all: true`로 **구문·분기·함수·라인 모두 100%**를 요구합니다(`npm run test:frontend:coverage`). `frontend/src/i18n/**`, `frontend/src/api/openapi.ts`, `frontend/src/main.tsx`는 의도적으로 제외됩니다.

### 최대 파일 줄 수 (1,000줄)

`scripts/check_max_file_lines.mjs`는 테스트를 포함해 git으로 추적되는 모든 `*.py`, `*.ts`, `*.tsx`, `*.js`, `*.mjs`, `*.cjs`, `*.css`, `*.rs` 파일이 1,000줄을 넘으면 실패합니다. 응집도 기준으로 모듈을 나누세요. 생성 산출물(`frontend/src/api/openapi.ts`, `static/app/`, `static/vendor/`, `src-tauri/gen/`)만 예외입니다.

### Clippy `-D warnings` 및 병렬 `cargo nextest`

`npm run rust:lint`는 `rust/`에서 `cargo fmt --all -- --check`와 `cargo clippy --workspace --all-targets -- -D warnings`를 실행합니다. `npm run rust:test`(`scripts/run_rust_tests.mjs`)는 `cargo-nextest`가 설치되어 있으면 병렬 실행(+ doctests)하고, 없으면 `cargo test --workspace`로 폴백합니다.

### 모델 헤더 퍼징

`lattice-model-manifest`의 GGUF·safetensors·`config.json` 파서는 `rust/fuzz`에 `cargo-fuzz` 대상이 있습니다. 이 디렉터리는 별도 워크스페이스이며 nightly 툴체인이 필요합니다. 시드 말뭉치를 내보낸 뒤 원하는 만큼 퍼징합니다.

```sh
cd rust
cargo test -p lattice-model-manifest --test mutation export_fuzz_seed_corpus -- --ignored
cd fuzz
cargo +nightly fuzz run gguf_header -- -max_total_time=600
```

나머지 대상은 `safetensors_header`와 `model_config`입니다. CI는 대상마다 60초씩 돌립니다. 풀 리퀘스트마다 `rust/lattice-model-manifest/tests/mutation.rs`의 안정 툴체인 변이 시험도 돕니다. 충돌 입력은 `rust/fuzz/artifacts/<대상>/`에 남습니다. 파서를 고치기 전에 그 입력을 이 시험의 사례로 옮기세요.

### 문서 검사

영문과 한국어 문서를 함께 수정한 뒤 `npm run docs:check-links`와 `npm run docs:check-languages`를 실행합니다. 릴리스 노트와 배포 파일, README 스크린샷과 GIF는 `npm run docs:check-current`로 확인합니다.

### 릴리스 증거 바인딩

`scripts/check_release_evidence_bound.mjs`는 `output/release/vX.Y.Z/SCREENSHOT_INDEX.md`가 현재 `static/app/asset-manifest.json` 다이제스트와 비주얼 목 서버 지문과 일치하는지 확인합니다. 수정하려면 `npm run build:assets` 후 `npm run release:evidence`를 실행하세요.

## 내부 원칙

- **정직성**: 스텁은 스텁으로 표시합니다. 완료할 수 없는 기능은 가짜 성공이나 점수 대신 `unavailable` / `skipped` / `simulation` / `awaiting_approval`과 사유를 반환합니다. [FEATURE_STATUS.md](../../FEATURE_STATUS.md)와 [SURFACE_PARITY.md](./SURFACE_PARITY.md)의 `—`는 설계 경계와 이유를 명시합니다. [PROJECT_PRINCIPLES.md](../PROJECT_PRINCIPLES.md) 참고.
- **fail-closed 검증**: 검증 불가능한 에이전트 결과는 `NEEDS_REVIEW`, 알 수 없는 권한 사례는 거부, 기준 SHA가 달라진 변경 제안 승인은 병합이나 덮어쓰기 없이 **409**입니다.
- **한국어 UX 우선**: 제품 문구는 한국어로 먼저 작성하고 같은 `registerCopy` 테이블에 영어를 함께 넣습니다(`t()`는 `COPY.ko` 폴백).
- **토큰 전용 CSS**: 색상은 `frontend/src/styles/tokens.css`의 `hsl(var(--token))`만 사용합니다.
- **워크스페이스 `null` = personal**: `DEFAULT_WORKSPACE_ID`는 `"personal"`이며, 헤더와 쿼리/본문의 워크스페이스가 충돌하면 403을 반환합니다.

## 문서 동기화

변경과 관련된 영문·한국어 가이드를 함께 갱신합니다. [README](../../README.ko.md)에는 첫 실행 흐름을, [아키텍처](ARCHITECTURE.md)에는 코드를 찾는 지도를 유지합니다. 배포 파일명은 [릴리스 가이드](RELEASE.md), 버전별 변경 내용은 [변경 이력](CHANGELOG.md)을 참고하세요.

### 릴리스 CI와 npm 호스트 설치

CI는 체크아웃한 PR 병합 커밋의 두 번째 부모가 PR 헤드와 일치하는지 확인하고 트리를 기록합니다. 릴리스와 CD는 이 트리를 대상 커밋과 비교하고 최신 CI 시도의 모든 작업이 성공했는지 확인합니다. 작업 이름이나 Python 행렬을 바꾸면 `scripts/verify_release_ci.mjs`의 `requiredJobs`도 갱신합니다. 증거가 없으면 정확한 main 커밋에서 전체 CI를 수동 실행한 뒤 릴리스를 수동 실행합니다. 수동 허용 경로에서만 이 증거를 인정합니다.

워크스페이스 구성을 바꾼 뒤 `node scripts/check_rust_ci.mjs`를 실행합니다. Linux에서 각 패키지는 한 번씩 nextest를 실행하며 문서 테스트가 가능한 패키지는 문서 테스트도 한 번씩 실행합니다. Windows는 전체 워크스페이스를 별도로 검사합니다. Dependabot 워크플로만 조건을 충족하는 마이너 및 패치 변경의 자동 병합을 예약합니다. PR 코드를 체크아웃하지 않고 현재 헤드와 봇 신원을 확인합니다.

릴리스 전에 오프라인에서 Ed25519 키 쌍을 생성합니다. 저장소 변수 `HOST_PUBLIC_KEY`에는 PEM 형식 SPKI 공개 키를, 비밀값 `HOST_PRIVATE_KEY`에는 PKCS#8 개인 키를 등록합니다. 키 교체 시 새 버전을 패키징하기 전에 두 설정을 함께 바꾸고 이전 버전 검증용 공개 키를 보관합니다. 기존 버전의 목록을 다른 키로 다시 서명하지 않습니다. npm 패키지의 `scripts/host-public.pem`에 공개 키를 고정합니다. 릴리스 작업은 버전, 대상 이름, 호스트와 핵심 패키지의 바이트 크기 및 SHA-256 해시를 서명합니다. CD는 파일이 누락되거나 변조된 묶음을 거부합니다.

`scripts/host_assets.cjs`에서 두 실행기 행렬과 설치기의 대상을 관리합니다. 모든 실행기에서 호스트를 빌드하고 임시 홈에서 실제 npm 패키지를 설치한 뒤 버전, 로컬 상태 응답과 종료를 확인해야 배포할 수 있습니다. 한 대상이라도 실패하면 릴리스를 중단합니다. 지원을 철회하려면 해당 항목을 제거하고 다시 빌드합니다. 오프라인에서는 검증된 `bin/native/<대상>/<버전>` 캐시를 재사용합니다. 손상된 캐시는 다른 위치에 옮긴 뒤 `npm rebuild ltcai`를 실행합니다. `LATTICEAI_HOST_BIN`, `LTCAI_HOST` 및 `~/.ltcai/bin`의 사용자 지정 호스트는 사용자가 관리합니다.
