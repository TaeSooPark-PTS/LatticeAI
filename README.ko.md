[![English](https://img.shields.io/badge/English-Switch-475569?style=for-the-badge)](README.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=for-the-badge)](README.ko.md)

# Lattice AI

**내 파일에 질문하고, 답변의 근거를 원문에서 확인하세요.**

[![PyPI Version](https://img.shields.io/pypi/v/ltcai?label=PyPI)](https://pypi.org/project/ltcai/)
[![npm Version](https://img.shields.io/npm/v/ltcai?label=npm)](https://www.npmjs.com/package/ltcai)
[![VS Code Marketplace Version](https://vsmarketplacebadges.dev/version-short/parktaesoo.ltcai.svg)](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)
[![Open VSX Version](https://img.shields.io/open-vsx/v/parktaesoo/ltcai?label=Open%20VSX)](https://open-vsx.org/extension/parktaesoo/ltcai)
[![CI Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml)
[![CD Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml/badge.svg)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml)
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

## 앱 써보기

가져오기에서 **분기별 견적서 예제 가져오기**를 선택하세요. 견적서 A와 정정 PDF는 현재 공간에 공유하고 B는 개인 전용으로 저장합니다. 모델 없이 파일 이름으로 검색해 추출 결과와 표 위치를 확인할 수 있습니다. 정정 파일은 별도 자료입니다. 계산하기 전에 최신 금액과 출처를 직접 확인하세요.

[**Lattice AI_15.9.0_aarch64.dmg 다운로드**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v15.9.0/Lattice.AI_15.9.0_aarch64.dmg) (Apple Silicon) · [**Windows NSIS (.exe)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v15.9.0/Lattice.AI_15.9.0_x64-setup.exe) · [**Windows MSI (.msi)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v15.9.0/Lattice.AI_15.9.0_x64_en-US.msi) · [설치 안내](docs/ko/ONBOARDING.md)

[화면 둘러보기](output/release/v15.9.0/SCREENSHOT_INDEX.md)

## 로컬에서 실행하는 기능

Rust 호스트가 ONNX Runtime으로 인덱싱, 텍스트·이미지 임베딩, 재랭킹, 이미지 캡셔닝, 이미지 생성을 처리합니다. 전용 모델을 명시적으로 설치(SHA-256 검증)하고 기존 인덱스를 다시 만들어야 네이티브 벡터 검색을 쓸 수 있습니다. 텍스트 모델이 없어도 키워드 검색은 가능하며, 필요한 모델이 없을 때는 `ActionableErrorDialog`에서 원클릭 다운로드·검증·자동 재시도를 안내합니다.

이제 기본 활성화된 Rust 하네스(`ExecContext`, `InferenceGateway`, 봉인 `HarnessRouter`)가 모델 백엔드, 검색·메모리, 샌드박스 실행, macOS 조작, IPC·승인과 평가를 조율하며, 비상 복구 시에만 `LATTICEAI_LEGACY_INFERENCE=1`을 사용합니다. 로컬 추론은 `llama.cpp` 1.1.1(빌드 12977), 하드웨어 실측 기반 `FitPlanner`, `ngram-simple` 투기 디코딩, 멀티모달 **Qwen4 35B A3B**(Engram SSD 지연 오프로드·분할 GGUF 샤드 필터·동반 `--lora` 자동 감지), Apple Silicon MLX 프롬프트 캐시(`mlx_lm`·`mlx_vlm` APC)를 지원합니다. 코드는 운영체제 샌드박스가 강제될 때만 실행됩니다. macOS는 Seatbelt, Linux는 bubblewrap과 seccomp, Windows는 Job Object와 AppContainer를 사용하며, 호스트가 샌드박스를 강제할 수 없으면 실행을 거부합니다([코드 샌드박스](docs/ko/SANDBOX.md)). Python 워커는 Apple Silicon의 MLX 추론에만 쓰이며 `LATTICEAI_ENABLE_MLX=1`일 때만 시작합니다. 그 밖의 플랫폼에서는 Python 프로세스가 하나도 뜨지 않습니다. llama.cpp나 vLLM의 마지막 모델을 내리면 호스트가 직접 띄운 서버 프로세스도 종료해 메모리를 시스템에 돌려줍니다.

## 예시로 업무 가르치기

담당자와 기한이 들어간 회의록처럼 잘 된 예시 하나를 보여 주고, **작업 → 레시피 → 가르친 업무** 스튜디오에서 바로 새 업무 초안을 만들고 틀린 칸을 표시하세요. 고친 내용은 버전이 붙은 업무 명세(`/api/brain/task-specs`)에 일반화된 규칙(수치 단위 정규화·ISO 날짜·호칭 제거·근거 단서)으로 쌓이며, 문서 내 프롬프트 인젝션 시도는 한/영 구조 탐지기로 차단합니다. 규칙은 시험 사례를 통과해야만 활성화되고, 실행은 항상 사용한 판을 고정하므로 언제든 이전 활성 판으로 되돌릴 수 있습니다. 근거 문장이 없는 칸은 지어내지 않고 ‘미정’으로 표시하며, 활성 규칙은 에이전트·하네스·MCP에서 `skill.*` 도구로도 쓰입니다.

숫자는 숫자로 대조합니다. `1,200,000`, `120만`, `(50,000)`은 근거 확인 전에 같은 정확한 십진수로 정규화되며, 내장 **만약에(What-If)** 손익분기점 시뮬레이터(`/api/brain/whatif`)가 교차점 계산, 수량별 순위, 단위·통화 불일치 보류, 시나리오 저장·불러오기를 지원합니다. 네이티브 문서 수집기는 기존 50,000자 절단 없이 PDF·DOCX·XLSX·PPTX·HTML·`.hwpx`·`.hwp`(5.0) 전문을 추출하며, 스프레드시트 내보내기는 정확한 고정소수점 값과 근거(Evidence) 시트를 함께 담습니다.

## Developer Quick Start

macOS 또는 Linux에서 Git, Rust와 Cargo, 플랫폼 빌드 도구를 준비합니다. 첫 터미널에서 호스트를 실행하세요.

```bash
git clone --branch v15.9.0 https://github.com/TaeSooPark-PTS/LatticeAI.git
cd LatticeAI
cargo build --locked --manifest-path rust/Cargo.toml -p lattice-host &&
  LATTICEAI_DATA_DIR="$(mktemp -d)" ./rust/target/debug/lattice-host serve \
    --bind 127.0.0.1 --port 14825 --worker-mode disabled --no-jobs
```

두 번째 터미널의 같은 저장소에서 샘플 파일을 수집하고 검색하세요. 결과에 `meeting-notes.md`가 표시됩니다.

```bash
sample_dir="$(mktemp -d)"
printf '# Release meeting\n\nThe Aurora launch is on May 12.\n' > "$sample_dir/meeting-notes.md"
./rust/target/debug/lattice-host ingest --port 14825 "$sample_dir/meeting-notes.md" &&
  ./rust/target/debug/lattice-host search --port 14825 --mode keyword Aurora
```

## 문서 모음

[첫 30분 개발자 안내서](docs/ko/MINIMAL_MENTAL_MODEL.md) · [개발 가이드](docs/ko/DEVELOPMENT.md) · [전체 문서](docs/ko/README.md) · [릴리스 노트](docs/ko/releases/RELEASE_NOTES_v15.9.0.md) · [기여 안내](docs/ko/CONTRIBUTING.md)

[멀티 에이전트 실행기](docs/ko/MULTI_AGENT_RUNTIME.md)는 로컬 모델이 로드되면 실제 역할별 LLM 추론을 실행합니다. 모델이 없으면 각 역할이 `unavailable`을 표시하고 결과를 흉내 내지 않고 실행을 멈춥니다. 모의 실행은 명시적으로 요청해야 하며 검증 완료로 표시될 수 없습니다.

## 현재 릴리스

현재 릴리스: **15.9.0 — Lean 28-Crate Core & Native Engine**. [GitHub 릴리스](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest) · [릴리스 노트](docs/ko/releases/RELEASE_NOTES_v15.9.0.md) · [변경 이력](docs/ko/CHANGELOG.md)

## 15.9.0 변경 사항

Rust 워크스페이스는 책임을 명시한 28개 크레이트로 구성됩니다. `lattice-engine`은 네이티브 모델 실행, `lattice-backends`는 모델 수명 주기와 라우팅, `lattice-harness`는 정책에 따른 실행 조정을 담당합니다. Studio, CLI, 데스크톱과 확장은 Rust 호스트를 사용하며 Python은 선택적인 MLX 연산 워커로 유지됩니다. 모델은 명시적으로 설치하고 SHA-256을 검증해야 하며 조회 중에는 다운로드하지 않습니다.

이번 릴리스는 모든 소스 언어를 점검하고 미사용 프런트엔드 내보내기와 이전 CSS, 워커 래퍼, 편집기 쓰기 헬퍼, 사용하지 않는 벤더 번들과 Cargo 의존성을 제거합니다. 등록된 브라우저 핸들러, 운영자 벤치마크, 복구 경로와 네이티브 엔진 API는 유지합니다. 이 정리로 기존 Brain 데이터의 새 마이그레이션은 필요하지 않습니다. 업그레이드 전에 호스트를 종료하고 전체 데이터 디렉터리를 백업하며 롤백을 위해 이전 설치 파일과 백업을 보관하세요.
