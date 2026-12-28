[![English](https://img.shields.io/badge/English-Switch-475569?style=for-the-badge)](README.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=for-the-badge)](README.ko.md)

# Lattice AI

**내 파일에 질문하고, 출처가 달린 답을 받으세요. 모든 자료는 내 컴퓨터에 남습니다.**

[![PyPI Version](https://img.shields.io/pypi/v/ltcai?label=PyPI)](https://pypi.org/project/ltcai/)
[![npm Version](https://img.shields.io/npm/v/ltcai?label=npm)](https://www.npmjs.com/package/ltcai)
[![VS Code Marketplace Version](https://vsmarketplacebadges.dev/version-short/parktaesoo.ltcai.svg)](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)
[![Open VSX Version](https://img.shields.io/open-vsx/v/parktaesoo/ltcai?label=Open%20VSX)](https://open-vsx.org/extension/parktaesoo/ltcai)
[![CI Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml)
[![CD Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml/badge.svg)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml)
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

![질문 칸이 있는 Lattice AI 첫 화면](https://raw.githubusercontent.com/TaeSooPark-PTS/LatticeAI/main/docs/images/readme/ko/home.jpg)

## 내려받기

| Apple Silicon Mac | Windows x64 | 명령줄 |
| --- | --- | --- |
| [**DMG**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v16.1.2/Lattice.AI_16.1.2_aarch64.dmg) | [**설치 파일**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v16.1.2/Lattice.AI_16.1.2_x64-setup.exe) · [MSI](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v16.1.2/Lattice.AI_16.1.2_x64_en-US.msi) | `npm install -g ltcai` |
| `Lattice AI_16.1.2_aarch64.dmg` | `Lattice AI_16.1.2_x64-setup.exe` · `Lattice AI_16.1.2_x64_en-US.msi` | Node.js로 여는 같은 앱 |

처음이라면 5분짜리 [시작하기](docs/ko/ONBOARDING.md)를 보세요.

## 할 수 있는 일

| | |
| --- | --- |
| **묻기** | 내 문서를 놓고 대화하고, 인용마다 원문을 확인합니다 |
| **찾기** | PDF, Word, Excel, PowerPoint, HWP, 코드를 모델 없이도 검색합니다 |
| **둘러보기** | 지식을 3D로 살펴보고, 지난 날짜에는 무엇이 맞았는지 봅니다 |
| **가르치기** | 잘된 예시 하나를 보여 주면 같은 일을 반복합니다 |
| **말하기** | 네트워크 없이 음성으로 대화하고 회의를 기록합니다 |
| **넓히기** | 권한을 미리 보여 주고 샌드박스에서 도는 서명된 팩을 더합니다 |
| **믿고 쓰기** | 에이전트 실행을 되돌리고, 데이터 폴더를 암호화하고, 한 번에 모두 멈춥니다 |

| 3D로 둘러보기 | 지난 시간 보기 | 변경 승인하기 |
| --- | --- | --- |
| ![3D 지식 탐색기](https://raw.githubusercontent.com/TaeSooPark-PTS/LatticeAI/main/docs/images/readme/ko/explorer.jpg) | ![연대기 화면](https://raw.githubusercontent.com/TaeSooPark-PTS/LatticeAI/main/docs/images/readme/ko/chronicle.jpg) | ![검토 센터](https://raw.githubusercontent.com/TaeSooPark-PTS/LatticeAI/main/docs/images/readme/ko/review.jpg) |

운영체제별로 되는 기능은 [기능 현황](docs/ko/FEATURE_STATUS.md)에 있습니다. [전체 화면 보기](output/release/v16.1.2/SCREENSHOT_INDEX.md)

## Developer Quick Start

macOS나 Linux에서 Git, Rust 1.100.0, 플랫폼 빌드 도구가 필요합니다.

**1. 호스트 실행**

```bash
git clone --branch v16.1.2 https://github.com/TaeSooPark-PTS/LatticeAI.git
cd LatticeAI
cargo build --locked --manifest-path rust/Cargo.toml -p lattice-host &&
  LATTICEAI_DATA_DIR="$(mktemp -d)" ./rust/target/debug/lattice-host serve \
    --bind 127.0.0.1 --port 14825 --worker-mode disabled --no-jobs
```

**2. 두 번째 터미널에서 파일을 넣고 찾기**

```bash
sample_dir="$(mktemp -d)"
printf '# Release meeting\n\nThe Aurora launch is on May 12.\n' > "$sample_dir/meeting-notes.md"
./rust/target/debug/lattice-host ingest --port 14825 "$sample_dir/meeting-notes.md" &&
  ./rust/target/debug/lattice-host search --port 14825 --mode keyword Aurora
```

결과에 `meeting-notes.md`가 나옵니다. 다음은 [첫 30분 안내서](docs/ko/MINIMAL_MENTAL_MODEL.md)입니다.

npm 실행기는 현재 프로젝트의 `.env`를 읽지 않습니다. 호스트를 직접 지정하려면 실행하는 셸에서 `LATTICEAI_HOST_BIN`에 절대 경로를 설정하세요. 데스크톱 폴더 선택 창으로 감시할 디렉터리를 지정할 수 있습니다. 편집을 승인하기 전에 제안된 파일 전체를 확인하세요.

## 문서 모음

| 쓰기 | 만들기 | 운영하기 | 믿고 쓰기 |
| --- | --- | --- | --- |
| [시작하기](docs/ko/ONBOARDING.md) | [첫 30분](docs/ko/MINIMAL_MENTAL_MODEL.md) | [운영 가이드](docs/ko/OPERATIONS.md) | [보안](docs/ko/SECURITY.md) |
| [기능 현황](docs/ko/FEATURE_STATUS.md) | [개발 가이드](docs/ko/DEVELOPMENT.md) | [공개 배포](docs/ko/public-deploy.md) | [개인정보 보호](docs/ko/PRIVACY.md) |
| [모델](docs/ko/MODEL_POLICY.md) | [아키텍처](docs/ko/ARCHITECTURE.md) | [조직 정책](docs/ko/ENTERPRISE.md) | [신뢰 모델](docs/ko/TRUST_MODEL.md) |
| [워크플로](docs/ko/WORKFLOW_DESIGNER.md) | [41개 크레이트의 역할](docs/ko/CRATE_MAP.md) | [성능](docs/ko/PERFORMANCE.md) | [코드 샌드박스](docs/ko/SANDBOX.md) |
| [VS Code 확장](docs/ko/VSCODE_EXTENSION.md) | [팩 만들기](plugins/PACKS.md) | [변경 이력](docs/ko/CHANGELOG.md) | [권한 모드](docs/ko/PERMISSION_MODE.md) |
| [로드맵](docs/ko/ROADMAP.md) | [기여 안내](docs/ko/CONTRIBUTING.md) | [릴리스 가이드](docs/ko/RELEASE.md) | [외부 라이선스](docs/ko/THIRD_PARTY_LICENSES.md) |

[모든 문서](docs/ko/README.md)

## 현재 릴리스

현재 릴리스: **16.1.2 — Trusted Local Workspace** · [새로운 점](docs/ko/releases/RELEASE_NOTES_v16.1.2.md) · [GitHub 릴리스](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest)

Lattice AI 16.1.2는 로컬 작업공간의 보호와 메모리 사용량을 개선합니다. 작업공간 상태를 SQLite의 개별 레코드로 읽고 쓰고, 검토 건수는 한 스냅샷을 사용하며 검색의 중복 점수 버퍼를 줄입니다. 파일 제안은 정확한 원본과 작업공간 소유권을 확인하고, 클라우드 요청은 저장된 로컬 전용 정책을 완화할 수 없으며, 중단된 복원은 복구 자료를 보존합니다. 한국어 키워드 분석, 모델 수명 주기, 채팅 문맥 제한과 데스크톱 입력·트레이 동작도 개선했습니다. Brain 저장소 형식 5는 유지합니다. 업그레이드 전에 전체 데이터 디렉터리를 백업하세요. 32 GiB Apple M5 Mac에서 모델 없이 200,000바이트 변경 제안 40건을 넣은 합성 벤치마크를 실행했습니다. 검색 3초 뒤 호스트 물리 메모리 중앙값이 552.9 M에서 61.9 M으로 88.8% 감소했습니다. 각 빌드 세 번을 측정했으며 빈 대조군은 27.2 M과 26.8 M이었습니다. 전체 앱, GPU 또는 저용량 기기의 측정값은 아닙니다.

> **16.0.0에서 올리나요?** 먼저 데이터 폴더를 백업하세요. 앱은 Brain 저장소를 복사한 뒤 올리며, 올린 저장소는 16.0.0에서 열리지 않습니다. [되돌리는 방법](docs/ko/releases/RELEASE_NOTES_v16.1.2.md#데이터-호환성과-되돌리기)
