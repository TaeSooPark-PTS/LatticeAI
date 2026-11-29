[![English](https://img.shields.io/badge/English-Switch-475569?style=for-the-badge)](README.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=for-the-badge)](README.ko.md)

# Lattice AI

**내 컴퓨터에 저장한 문서와 메모에 질문하고, 답변의 근거가 된 원문을 확인하는 AI 앱입니다.** 자료는 기본적으로 내 기기에 저장되며, AI 모델을 바꿔도 같은 자료를 계속 쓸 수 있습니다.

[앱 써보기](#앱-써보기) · [Developer Quick Start](#developer-quick-start)

## 앱 써보기

[**macOS용 다운로드 (Apple Silicon)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest)

1. Lattice AI를 열고 화면 안내에 따라 추천 로컬 모델을 불러옵니다.
2. 회의록 하나를 추가하고 “지난 회의에서 출시일을 언제로 정했지?”라고 물어봅니다.
3. 답변에 표시된 출처를 열어 회의록 원문에서 결정 내용을 확인합니다.

[첫 실행 가이드](docs/ko/ONBOARDING.md)

<details>
<summary>앱 시연 보기</summary>

![v15.0.0 Living Brain 둘러보기](output/release/v15.0.0/gifs/v15.0.0-living-brain-walkthrough.gif)

[전체 화면 모음](output/release/v15.0.0/SCREENSHOT_INDEX.md)

</details>

## Developer Quick Start

소스에서 로컬 서버를 띄우고, 마크다운 파일 하나를 등록한 뒤 본문에 있는 단어로 찾아봅니다. **이 키워드 검색에는 AI 모델, API 키, Python 워커, 프런트엔드 빌드가 필요 없습니다.** 첫 빌드에는 최신 Rust 도구 체인(Cargo), Git, 의존성을 내려받을 네트워크 연결이 필요합니다. Linux에서는 `pkg-config`와 OpenSSL 개발 헤더도 설치하세요.

macOS 또는 Linux 터미널에서 빌드한 뒤 새 임시 데이터 디렉터리로 서버를 실행합니다. 예제 포트는 `14825`입니다. 서버를 켜 둔 상태에서, 해당 포트가 사용 중이면 서버가 출력한 포트 번호를 다음 명령에 사용하세요.

```bash
git clone https://github.com/TaeSooPark-PTS/LatticeAI.git
cd LatticeAI
cargo build --locked --manifest-path rust/Cargo.toml -p lattice-host &&
  LATTICEAI_DATA_DIR="$(mktemp -d)" \
  ./rust/target/debug/lattice-host serve --port 14825 --worker-mode disabled
```

두 번째 터미널에서 같은 저장소 폴더로 이동해 샘플 파일을 등록하고 검색합니다.

```bash
sample_dir="$(mktemp -d)"
printf '# Release meeting\n\nThe Aurora launch is on May 12.\n' > "$sample_dir/meeting-notes.md"
./rust/target/debug/lattice-host ingest --port 14825 "$sample_dir/meeting-notes.md" &&
  ./rust/target/debug/lattice-host search --port 14825 --mode keyword "Aurora"
```

**기대 결과** — 검색 목록에 `meeting-notes.md`가 표시됩니다. 확인이 끝나면 Ctrl+C로 서버를 종료합니다.

코드를 수정하거나 소스에서 전체 앱을 실행할 때는 [개발 가이드](docs/ko/DEVELOPMENT.md)부터 보세요.

## 더 알아보기

<details>
<summary>웹 스튜디오, CLI, 확장 프로그램</summary>

- **웹 스튜디오와 CLI** — [로컬 설치 및 운영 가이드](docs/ko/OPERATIONS.md)를 참고하세요. 터미널 명령과 검색 옵션은 `lattice-host --help`, `lattice-host search --help`로 확인할 수 있습니다. 패키지는 [PyPI](https://pypi.org/project/ltcai/)와 [npm](https://www.npmjs.com/package/ltcai)에서 제공합니다.
- **확장 프로그램** — 에디터 확장은 [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)와 [Open VSX](https://open-vsx.org/extension/parktaesoo/ltcai)에서 설치할 수 있습니다. 웹 페이지 캡처는 [브라우저 확장 소스](browser-extension/)에서 확인하세요.

</details>

<details>
<summary>아키텍처, 고급 검색, 에이전트</summary>

- [시스템 아키텍처](docs/ko/ARCHITECTURE.md)에서 Rust 호스트, 자료 등록, 검색 구조를 볼 수 있습니다. 현재 제공하는 기능은 [기능 현황](docs/ko/FEATURE_STATUS.md)에 정리되어 있습니다.
- [에이전트 하네스 벤치마크](docs/ko/ADAPTIVE_HARNESS_BENCHMARK.md)에 결과와 측정 방법, 재현 절차가 있습니다.
- [제품 설계 배경](docs/ko/WHY_LATTICE.md), [개인정보 보호](docs/ko/PRIVACY.md), [신뢰 모델](docs/ko/TRUST_MODEL.md)에서 로컬 저장, 선택적 클라우드 사용, 승인 범위를 확인할 수 있습니다.

</details>

## 현재 릴리스

현재 최신 릴리스는 **15.0.0 — Native Runtime, Living Studio**입니다. [릴리스 노트](docs/ko/releases/RELEASE_NOTES_v15.0.0.md)와 [변경 이력](docs/ko/CHANGELOG.md)에서 자세한 내용을 확인하세요.

<details>
<summary>배포 파일과 릴리스 절차</summary>

15.0.0 배포 파일에는 다음 파일명을 사용합니다.

- `dist/ltcai-15.0.0-py3-none-any.whl`
- `dist/ltcai-15.0.0.tar.gz`
- `ltcai-15.0.0.tgz`
- `dist/ltcai-15.0.0.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.0.0_aarch64.dmg`

[릴리스 가이드](docs/ko/RELEASE.md) · [CI 및 릴리스 게이트](docs/ko/CI_AND_RELEASE_GATES.md)

</details>

[기여 안내](docs/ko/CONTRIBUTING.md) · [보안](docs/ko/SECURITY.md) · [MIT 라이선스](LICENSE)
