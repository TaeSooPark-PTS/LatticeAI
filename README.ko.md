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

[**Lattice AI_15.3.1_aarch64.dmg 다운로드**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v15.3.1/Lattice.AI_15.3.1_aarch64.dmg) (Apple Silicon) · [**Windows NSIS (.exe)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v15.3.1/Lattice.AI_15.3.1_x64-setup.exe) · [**Windows MSI (.msi)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v15.3.1/Lattice.AI_15.3.1_x64_en-US.msi) · [설치 안내](docs/ko/ONBOARDING.md)

[화면 둘러보기](output/release/v15.3.1/SCREENSHOT_INDEX.md)

## 로컬에서 실행하는 기능

Rust 호스트가 ONNX Runtime으로 인덱싱, 텍스트·이미지 임베딩, 재랭킹, 이미지 캡셔닝, 이미지 생성을 처리합니다. 전용 모델을 명시적으로 설치(SHA-256 검증)하고 기존 인덱스를 다시 만들어야 네이티브 벡터 검색을 쓸 수 있습니다. 텍스트 모델이 없어도 키워드 검색은 가능하며, 필요한 모델이 없을 때는 `ActionableErrorDialog`에서 원클릭 다운로드·검증·자동 재시도를 안내합니다.

선택 기능인 Rust 하네스가 모델 백엔드, 검색·메모리, 샌드박스 실행, macOS 조작, IPC·승인과 평가를 조율합니다. 코드는 운영체제 샌드박스가 강제될 때만 실행됩니다. macOS는 Seatbelt, Linux는 bubblewrap과 seccomp, Windows는 Job Object와 AppContainer를 사용하며, 호스트가 샌드박스를 강제할 수 없으면 실행을 거부합니다([코드 샌드박스](docs/ko/SANDBOX.md)). Python 워커는 모델 로딩과 일부 연산을 맡고, 검색과 네이티브 ONNX 미디어 경로는 Rust 호스트에서 독립적으로 동작합니다.

## Developer Quick Start

macOS 또는 Linux에서 Git, Rust와 Cargo, 플랫폼 빌드 도구를 준비합니다. 첫 터미널에서 호스트를 실행하세요.

```bash
git clone --branch v15.3.1 https://github.com/TaeSooPark-PTS/LatticeAI.git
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

[첫 30분 개발자 안내서](docs/ko/MINIMAL_MENTAL_MODEL.md) · [개발 가이드](docs/ko/DEVELOPMENT.md) · [전체 문서](docs/ko/README.md) · [릴리스 노트](docs/ko/releases/RELEASE_NOTES_v15.3.1.md) · [기여 안내](docs/ko/CONTRIBUTING.md)

기본 [멀티 에이전트 실행기](docs/ko/MULTI_AGENT_RUNTIME.md)는 정해진 규칙으로 동작하며 모델을 호출하지 않습니다.

## 현재 릴리스

현재 릴리스: **15.3.1 — Native Runtime, Living Studio**. [GitHub 릴리스](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest) · [릴리스 노트](docs/ko/releases/RELEASE_NOTES_v15.3.1.md) · [변경 이력](docs/ko/CHANGELOG.md)
