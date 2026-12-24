[![English](https://img.shields.io/badge/English-Switch-475569?style=for-the-badge)](README.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=for-the-badge)](README.ko.md)

# Lattice AI

**내 파일에 질문하고, 3D 공간에서 지식을 탐색하며, 답변의 근거를 원문에서 확인하세요.**

[![PyPI Version](https://img.shields.io/pypi/v/ltcai?label=PyPI)](https://pypi.org/project/ltcai/)
[![npm Version](https://img.shields.io/npm/v/ltcai?label=npm)](https://www.npmjs.com/package/ltcai)
[![VS Code Marketplace Version](https://vsmarketplacebadges.dev/version-short/parktaesoo.ltcai.svg)](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)
[![Open VSX Version](https://img.shields.io/open-vsx/v/parktaesoo/ltcai?label=Open%20VSX)](https://open-vsx.org/extension/parktaesoo/ltcai)
[![CI Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml)
[![CD Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml/badge.svg)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml)
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

## 앱 써보기

가져오기에서 **분기별 견적서 예제 가져오기**를 선택하세요. 견적서 A와 정정 PDF는 현재 공간에 공유하고 B는 개인 전용으로 저장합니다. 모델 없이 파일 이름으로 검색해 추출 결과와 표 위치를 확인하거나 **3D 공간 탐색기**에서 지식 커뮤니티를 입체적으로 탐색하고 카메라 북마크와 `.glb`·Blender 5.3.1 `.blend` 장면을 내보낼 수 있습니다.

[**Lattice AI_16.0.0_aarch64.dmg 다운로드**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v16.0.0/Lattice.AI_16.0.0_aarch64.dmg) (Apple Silicon) · [**Windows NSIS (.exe)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v16.0.0/Lattice.AI_16.0.0_x64-setup.exe) · [**Windows MSI (.msi)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v16.0.0/Lattice.AI_16.0.0_x64_en-US.msi) · [설치 안내](docs/ko/ONBOARDING.md)

[화면 둘러보기](output/release/v16.0.0/SCREENSHOT_INDEX.md)

## 로컬에서 실행하는 기능

Rust 호스트가 인덱싱, 3D 공간 레이아웃 및 순수 Rust `.glb` 내보내기(`lattice-render::spatial::glb`), ONNX Runtime 기반 텍스트·이미지 임베딩, 재랭킹, 이미지 캡셔닝, 이미지 생성을 처리합니다. 전용 모델을 명시적으로 설치(SHA-256 검증)하고 기존 인덱스를 다시 만들어야 네이티브 벡터 검색을 쓸 수 있습니다. 텍스트 모델이 없어도 키워드 검색은 가능하며, 필요한 모델이 없을 때는 `ActionableErrorDialog`에서 원클릭 다운로드·검증·자동 재시도를 안내합니다.

기본 활성화된 Rust 하네스(`ExecContext`, `InferenceGateway`, 봉인 `HarnessRouter`)가 모델 백엔드, 검색·메모리, 샌드박스 실행, macOS 조작, IPC·승인과 평가를 조율하며, 비상 복구 시에만 `LATTICEAI_LEGACY_INFERENCE=1`을 사용합니다. 로컬 추론은 `llama.cpp` 1.1.1(빌드 12977), 하드웨어 실측 기반 `FitPlanner`(`POST /models/fit`), **Muse Glimmer 1.5 (30B, Apache 2.0)** + **DFlash-2** 투기 디코딩(실행 중인 `llama-server`가 `--spec-type draft-dflash2`를 제공할 때) 및 자동 `mmproj` 호환성 가드(`MmprojCompatCache`), `ngram-simple` 투기 디코딩, 멀티모달 **Qwen4 35B A3B**(Engram SSD 지연 오프로드·분할 GGUF 샤드 필터·동반 `--lora` 자동 감지), Apple Silicon MLX 프롬프트 캐시(`mlx_lm`·`mlx_vlm` APC)를 지원합니다. 코드 실행과 옵트인 Blender 5.3.1 `.blend` 내보내기는 운영체제 샌드박스가 강제될 때만 실행됩니다. macOS는 Seatbelt, Linux는 bubblewrap과 seccomp, Windows는 Job Object와 AppContainer를 사용하며, 호스트가 샌드박스를 강제할 수 없으면 실행을 거부합니다([코드 샌드박스](docs/ko/SANDBOX.md)). Python 워커는 Apple Silicon의 MLX 추론에만 쓰이며 `LATTICEAI_ENABLE_MLX=1`일 때만 시작합니다. llama.cpp나 vLLM의 마지막 모델을 내리거나 호스트를 종료하면 호스트가 띄운 서버 프로세스도 함께 종료해 메모리를 즉시 시스템에 반환합니다.

## Spatial Intelligence Studio 및 업무 가르치기

- **3D 공간 탐색기 및 Blender 5.3.1 파이프라인**: Blender 5.3.1로 제작한 7종의 PBR `.glb` 자산, 6종 카메라 프리셋, 실시간 채팅 검색 빔(`event: retrieval_edges` SSE), 영구 공간 북마크, 네이티브 `.glb` 내보내기, SHA-256 TOFU 고정 Blender 5.3.1 `.blend` 내보내기(`/api/spatial/*`)를 제공합니다.
- **예시로 업무 가르치기**: **작업 → 레시피 → 가르친 업무**(`/api/brain/task-specs`)에서 예시와 교정 규칙을 등록하세요. 규칙은 시험 사례를 통과해야 활성화되며, 실행은 리비전을 고정하고 활성 규칙을 에이전트·하네스·MCP에서 `skill.*` 도구로 노출합니다. 근거 없는 필드는 ‘미정’으로 보고하고 문서 내 한/영 프롬프트 주입 지시를 차단합니다.
- **정확한 수치 및 만약에(What-If)**: 근거 검증 전에 천 단위 쉼표·한글 단위(`만`·`억`)·회계 음수를 정확한 십진수로 정규화하며, **만약에(What-If)**(`/api/brain/whatif`)가 손익분기점과 순위를 계산하고 단위·통화 불일치를 보류합니다. 네이티브 수집기는 최대 4,000,000자까지 PDF·DOCX·XLSX·PPTX·HTML·`.hwpx`·`.hwp`(5.0) 전문을 추출하고, 스프레드시트 내보내기는 고정소수점 값과 근거 시트를 함께 담습니다.

## Developer Quick Start

macOS 또는 Linux에서 Git, Rust와 Cargo, 플랫폼 빌드 도구를 준비합니다. 첫 터미널에서 호스트를 실행하세요.

```bash
git clone --branch v16.0.0 https://github.com/TaeSooPark-PTS/LatticeAI.git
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

[첫 30분 개발자 안내서](docs/ko/MINIMAL_MENTAL_MODEL.md) · [33개 크레이트 역할 및 변경 영향도 지도](docs/ko/CRATE_MAP.md) · [개발 가이드](docs/ko/DEVELOPMENT.md) · [전체 문서](docs/ko/README.md) · [릴리스 노트](docs/ko/releases/RELEASE_NOTES_v16.0.0.md) · [기여 안내](docs/ko/CONTRIBUTING.md)

[멀티 에이전트 실행기](docs/ko/MULTI_AGENT_RUNTIME.md)는 로컬 모델이 로드되면 실제 역할별 LLM 추론을 실행합니다. 모델이 없으면 각 역할이 `unavailable`을 표시하고 결과를 흉내 내지 않고 실행을 멈춥니다. 모의 실행은 명시적으로 요청해야 하며 검증 완료로 표시될 수 없습니다.

## 현재 릴리스

현재 릴리스: **16.0.0 — Spatial Intelligence Studio**. [GitHub 릴리스](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest) · [릴리스 노트](docs/ko/releases/RELEASE_NOTES_v16.0.0.md) · [변경 이력](docs/ko/CHANGELOG.md) · [16.0.0 설계·진행 계획](docs/ko/V16_0_0_PLAN.md)

## 16.0.0 변경 사항

Lattice AI 16.0.0은 **Spatial Intelligence Studio**를 도입합니다. 10개 웹 스튜디오 전 화면 UI/UX 전면 개편, Blender 5.3.1 프로시저럴 `.glb` 7종 기반 Three.js PBR 3D 지식 탐색기, 실시간 채팅 `event: retrieval_edges` SSE 검색 빔 시각화, 순수 Rust `.glb` 및 OS 강제 샌드박스 Blender 5.3.1 `.blend` 내보내기(`/api/spatial/*` 12개 엔드포인트), **Muse Glimmer 1.5 (30B, Apache 2.0)** + **DFlash-2** 투기 디코딩 및 `POST /models/fit`·`MmprojCompatCache`, 그리고 33개 크레이트 역할·영향도 문서([`docs/ko/CRATE_MAP.md`](docs/ko/CRATE_MAP.md))를 제공합니다. 기존 Brain 데이터는 `KG_DB_FORMAT_VERSION = 4`를 유지하며 트리거 없는 추가형 공간 테이블만 더합니다. 업그레이드 전에 호스트를 종료하고 전체 데이터 디렉터리를 백업하며 롤백을 위해 이전 설치 파일과 백업을 보관하세요.
