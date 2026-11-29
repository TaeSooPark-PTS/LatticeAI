[![English](https://img.shields.io/badge/English-Switch-475569?style=for-the-badge)](README.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=for-the-badge)](README.ko.md)

# Lattice AI

**내 파일에 질문하고, 답변의 근거를 원문에서 확인하세요.**

회의록이나 PDF, 프로젝트 폴더를 추가하면 필요한 내용을 검색할 수 있습니다. 자료는 기본적으로 내 컴퓨터에 저장되며, AI 모델을 바꿔도 계속 쓸 수 있습니다.

[앱 써보기](#앱-써보기) · [Developer Quick Start](#developer-quick-start)

[![PyPI Version](https://img.shields.io/pypi/v/ltcai?label=PyPI)](https://pypi.org/project/ltcai/)
[![npm Version](https://img.shields.io/npm/v/ltcai?label=npm)](https://www.npmjs.com/package/ltcai)
[![VS Code Marketplace Version](https://vsmarketplacebadges.dev/version-short/parktaesoo.ltcai.svg)](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)
[![Open VSX Version](https://img.shields.io/open-vsx/v/parktaesoo/ltcai?label=Open%20VSX)](https://open-vsx.org/extension/parktaesoo/ltcai)
[![CI Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml)
[![CD Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml/badge.svg)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml)
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

## 앱 써보기

[**Mac용 다운로드 (Apple Silicon)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest#assets) · [웹 스튜디오 및 설치 안내](docs/ko/ONBOARDING.md)

1. 앱을 열고 화면 안내에 따라 추천 로컬 모델을 다운로드해 불러옵니다. 최초 다운로드에는 인터넷 연결이 필요합니다.
2. **자료**에서 회의록을 하나 추가하고 대화창에 “지난 회의에서 출시일을 언제로 정했지?”라고 물어봅니다.
3. 답변에 달린 출처를 눌러 회의록에서 날짜가 적힌 부분을 확인합니다.

![질문 입력창, 소스 제안, 최근 대화가 표시된 Lattice AI 홈 화면](output/release/v15.0.0/screenshots/04-brain-chat-home.png)

<details>
<summary>앱 시연 보기</summary>

![Lattice AI 앱 둘러보기](output/release/v15.0.0/gifs/v15.0.0-living-brain-walkthrough.gif)

[스크린샷 더 보기](output/release/v15.0.0/SCREENSHOT_INDEX.md)

</details>

## Developer Quick Start

**준비물.** macOS 또는 Linux, Git, Cargo가 포함된 최신 Rust 도구 체인이 필요합니다. macOS는 Xcode Command Line Tools를, Linux는 C/C++ 컴파일러와 `pkg-config`, OpenSSL 개발 헤더를 설치하세요. 첫 빌드에서 의존성을 다운로드합니다. **이 키워드 검색 예제에는 AI 모델, API 키, Python 워커, 프런트엔드 빌드가 필요 없습니다.**

호스트를 빌드하고 임시 데이터 디렉터리로 실행합니다.

```bash
git clone https://github.com/TaeSooPark-PTS/LatticeAI.git
cd LatticeAI
cargo build --locked --manifest-path rust/Cargo.toml -p lattice-host &&
  LATTICEAI_DATA_DIR="$(mktemp -d)" ./rust/target/debug/lattice-host serve \
    --bind 127.0.0.1 --port 14825 --worker-mode disabled --no-jobs
```

두 번째 터미널에서 같은 저장소 폴더를 엽니다. 서버가 다른 포트를 출력했다면 아래 두 명령에 그 번호를 사용하세요.

```bash
sample_dir="$(mktemp -d)"
printf '# Release meeting\n\nThe Aurora launch is on May 12.\n' > "$sample_dir/meeting-notes.md"
./rust/target/debug/lattice-host ingest --port 14825 "$sample_dir/meeting-notes.md" &&
  ./rust/target/debug/lattice-host search --port 14825 --mode keyword Aurora
```

**예상 결과.** 검색 목록에 `meeting-notes.md`와 “The Aurora launch is on May 12.”가 표시됩니다. 이 예제에서는 의미 기반 임베딩을 건너뛰므로 등록 결과의 상태는 `partial`입니다. 첫 번째 터미널에서 Ctrl+C를 누르면 서버가 종료됩니다.

[전체 앱 개발하기](docs/ko/DEVELOPMENT.md) · [코드 구조 보기](docs/ko/ARCHITECTURE.md)

## 필요할 때 더 보기

<details>
<summary>웹 스튜디오, CLI, 확장 프로그램</summary>

- [웹 스튜디오 또는 CLI 설치 및 실행](docs/ko/ONBOARDING.md#웹-스튜디오와-cli)
- [VS Code 확장](docs/ko/VSCODE_EXTENSION.md) · [브라우저 캡처](docs/ko/BROWSER_EXTENSION.md)

</details>

<details>
<summary>고급 검색, 에이전트, 워크플로우</summary>

- [검색과 지식 그래프](docs/ko/ARCHITECTURE.md#파일이-검색-결과가-되기까지)
- [에이전트 런타임](docs/ko/MULTI_AGENT_RUNTIME.md)에서 모델 호출 없이 정해진 규칙으로 동작하는 기본 멀티 에이전트 실행 방식을 확인할 수 있습니다. 흐름을 만들고 실행 기록을 살펴보는 방법은 [워크플로우 스튜디오 가이드](docs/ko/WORKFLOW_DESIGNER.md)를 참고하세요.

</details>

[문서 모음](docs/ko/README.md) · [기여 안내](docs/ko/CONTRIBUTING.md) · [MIT 라이선스](LICENSE)
