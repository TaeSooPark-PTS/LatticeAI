[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../MINIMAL_MENTAL_MODEL.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](MINIMAL_MENTAL_MODEL.md)

# 첫 30분에 이해하는 Lattice AI

현재 릴리스: **16.1.0 — Trusted Local Workspace**.

**목표.** 30분 뒤에는 내 파일을 찾는 호스트, 브라우저에 뜬 웹 스튜디오, 통과한 테스트 하나, 코드 지도를 갖게 됩니다. 첫 Rust 빌드가 가장 오래 걸리니 먼저 시작해 두고 그동안 [다섯 가지 개념](#알아-둘-다섯-가지)을 읽으세요.

| 시간 | 할 일 | 보이는 것 |
| --- | --- | --- |
| 0~5분 | [도구 확인](#0-5분-도구-확인) | 버전 번호 네 개 |
| 5~15분 | [호스트 빌드와 실행](#5-15분-호스트-빌드와-실행) | 검색 결과에 나온 내 파일 |
| 15~20분 | [웹 스튜디오 열기](#15-20분-웹-스튜디오-열기) | 브라우저에 뜬 앱 |
| 20~30분 | [고치고 테스트하기](#20-30분-고치고-테스트하기) | 통과한 테스트 |

## 0-5분: 도구 확인

| 도구 | 버전 | 쓰는 곳 |
| --- | --- | --- |
| Git과 C/C++ 컴파일러(Xcode Command Line Tools, 또는 `build-essential`과 CMake) | 최신이면 됨 | 전부 |
| Rust | CI와 같은 1.100.0 | 호스트 |
| Node.js | 22.12 이상 | 웹 스튜디오와 검사 |
| Python | 3.11 이상 | Python 검사와 선택 사항인 MLX 워커 |

```bash
git --version && rustc --version && node --version && python3 --version
```

## 5-15분: 호스트 빌드와 실행

```bash
git clone https://github.com/TaeSooPark-PTS/LatticeAI.git
cd LatticeAI
cargo build --locked --manifest-path rust/Cargo.toml -p lattice-host
LATTICEAI_DATA_DIR="$(mktemp -d)" ./rust/target/debug/lattice-host serve \
  --bind 127.0.0.1 --port 14825 --worker-mode disabled --no-jobs
```

임시 데이터 폴더를 쓰므로 원래 쓰던 자료는 건드리지 않습니다. 같은 폴더에서 두 번째 터미널을 엽니다.

```bash
printf '# Release meeting\n\nThe Aurora launch is on May 12.\n' > /tmp/meeting-notes.md
./rust/target/debug/lattice-host ingest --port 14825 /tmp/meeting-notes.md
./rust/target/debug/lattice-host search --port 14825 --mode keyword Aurora
```

검색 결과에 `meeting-notes.md`가 나옵니다. 모델도 Python도 필요 없습니다.

## 15-20분: 웹 스튜디오 열기

Ctrl+C로 호스트를 멈추고 화면을 빌드한 뒤 다시 시작합니다.

```bash
npm ci
npm run build:assets
LATTICEAI_DATA_DIR="$(mktemp -d)" ./rust/target/debug/lattice-host serve \
  --bind 127.0.0.1 --port 14825 --worker-mode disabled --no-jobs
```

호스트는 이 컴퓨터의 접근 링크가 있는 브라우저만 들여보냅니다. 두 번째 터미널에서 그 링크로 앱을 엽니다.

```bash
./rust/target/debug/lattice-host open
```

그 전에 `http://127.0.0.1:14825/app`을 직접 입력하면 `401`이 나옵니다. 고친 화면을 바로 보거나 모델까지 쓰려면 [소스에서 웹 스튜디오 실행](DEVELOPMENT.md#소스에서-웹-스튜디오-실행)을 따르세요.

## 20-30분: 고치고 테스트하기

1. [수정할 코드 찾기](ARCHITECTURE.md#수정할-코드-찾기)에서 코드 위치를 찾습니다.
2. [크레이트 지도](CRATE_MAP.md)에서 그 크레이트를 봅니다. 맡은 일, 의존하는 크레이트, 돌릴 테스트가 있습니다.
3. 그 테스트와 가장 자주 실패하는 검사를 돌립니다.

```bash
cd rust
cargo test -p lattice-search
cargo fmt --all -- --check
cargo xtask layers
cd ..
npm run check:no-comments
npm run docs:check-links
```

| 이런 일이 생기면 | 이렇게 하세요 |
| --- | --- |
| 포트를 이미 쓰고 있음 | 모든 `--port`에 다른 번호를 씁니다 |
| `/app`에 화면이 없음 | `npm run build:assets`를 돌리고 호스트를 다시 시작합니다 |
| `lattice-host`가 서버를 찾지 못함 | 명령마다 `serve`와 같은 `--port`를 줍니다 |
| `cargo xtask layers` 실패 | 위 계층의 크레이트를 가져다 쓴 것입니다. 코드를 옮기거나 값을 넘겨받으세요 |
| `check:no-comments` 실패 | 주석으로 설명하지 말고 이름을 바꾸거나 코드를 나눕니다 |

풀 리퀘스트 전에는 [개발 가이드](DEVELOPMENT.md)의 검사 목록과 [기여 안내](CONTRIBUTING.md)를 읽어 주세요.

## 알아 둘 다섯 가지

### 1. 네이티브 Rust 호스트, 엔진 및 선택적 MLX 워커

41개 크레이트 Rust 워크스페이스의 진입점인 `lattice-host`부터 살펴보세요. Rust 호스트는 제품 API와 웹 스튜디오를 제공하고, 요청 정책을 적용하며, 작업 공간 상태를 소유합니다. 또한 ONNX Runtime 텍스트·이미지 임베딩 및 재랭킹과 네이티브 Whisper 음성 전사를 직접 실행하고, `lattice-backends`를 통해 `llama-server` 또는 opt-in 네이티브 `lattice-engine` 사이드카(`LATTICEAI_NATIVE_ENGINE=1`)로 로컬 GGUF 모델을 기동합니다. Apple Silicon에서는 MLX 추론에 한해 선택적 Python `latticeai.worker_app` 사이드카를 루프백으로 호출합니다. Python 워커가 꺼져 있어도 호스트는 문서 수집과 하이브리드 검색을 모두 실행할 수 있습니다. [아키텍처](ARCHITECTURE.md)

### 2. 단일 쓰기 지식 그래프

그래프 변경은 `GraphWriter`를 통해 처리합니다. 호스트는 쓰기를 직렬화하고, 커밋된 그래프와 파생 뷰를 동기화합니다. 세대 에포크는 현재 활성 그래프 세대를 식별합니다. 복원이나 재투영으로 세대가 바뀌면 해당 세대에 묶인 상태를 다시 사용하기 전에 갱신하세요. [그래프 스키마](kg-schema.md) · [하위 시스템](architecture-overview.md)

### 3. PermissionMode와 NetworkBoundary

`PermissionMode`는 작업 공간에서 에이전트가 할 수 있는 일을 제어합니다. 기본값인 `strict`는 민감한 작업에 승인 절차를 적용하고, 기존 파일 편집을 검토 제안으로 등록합니다. `trusted`는 일반 편집을 자동으로 적용할 수 있고, 파괴적 작업에는 승인 절차를 유지합니다. `bypass`는 감사 로그를 기록하면서 작업 공간의 파괴적 작업을 허용합니다. `NetworkBoundary`는 외부 네트워크 접근을 별도로 제어합니다. 기본값은 `local_only`입니다. [권한 모드](PERMISSION_MODE.md) · [보안](SECURITY.md)

### 4. 제안 우선과 검토 센터

`strict` 모드에서는 기존 사용자 콘텐츠의 편집과 삭제를 제안으로 등록합니다. 사용자는 검토 센터에서 변경 내용을 확인하고 승인하거나 거절할 수 있습니다. 승인하면 검토한 변경이 적용됩니다. 검증할 수 없었던 에이전트 실행 결과도 검토 센터에서 확인할 수 있습니다. [신뢰 모델](TRUST_MODEL.md)

### 5. 적응형 에이전트 하네스

호스트는 선택한 모델이 동작 형식을 얼마나 잘 따르는지 시험하고, 그 결과에 따라 `standard`, `compact`, `guided` 중 하나를 고릅니다. 모든 프로필은 동일한 도구 권한과 결과 검증을 사용합니다. 루프 추적에는 모델 호출, 형식 교정, 도구 실행 결과, 재시도가 기록됩니다. [하위 시스템](architecture-overview.md) · [하네스 벤치마크](ADAPTIVE_HARNESS_BENCHMARK.md)
