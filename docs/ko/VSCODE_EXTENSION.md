[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../vscode-extension/README.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./VSCODE_EXTENSION.md)

# Lattice AI — VS Code 확장

**어떤 AI 모델로 교체해도 지식을 영속적으로 유지하는 로컬 우선 Digital Brain용 에디터 확장 프로그램입니다.**

[![VS Code Marketplace](https://img.shields.io/badge/VS%20Code%20Marketplace-Install-blue?logo=visualstudiocode)](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)
[![Open VSX](https://img.shields.io/open-vsx/v/parktaesoo/ltcai?label=Open%20VSX)](https://open-vsx.org/extension/parktaesoo/ltcai)
[![License](https://img.shields.io/badge/license-MIT-green)](../../LICENSE)

Lattice AI 확장은 VS Code, Cursor, VSCodium을 로컬 우선 Digital Brain에 연결합니다. 에디터에서 바로 파일을 영속 Brain 컨텍스트로 보내고, Brain 기반 채팅과 모델 워크플로를 실행하며, 코딩 작업을 수행할 수 있습니다.

서버를 바꾸면 새 주소의 인증 정보를 조회하는 동안 기존 인증을 해제합니다. 마지막으로 선택한 연결만 주소와 인증 정보를 함께 적용할 수 있습니다. 연결이 끝난 뒤 문서 보고를 재시도하세요. SecretStorage 항목을 옮길 필요는 없습니다.

## 현재 릴리스

**16.2.0 — Trusted Local Workspace**

확장은 연결 시 인증 정보를 다시 확인하고 미승인 또는 중단된 작업을 성공으로 표시하지 않습니다. 저장된 네트워크·작업공간 정책은 호스트가 관리합니다.

Lattice AI 16.1.1은 서명, JSON, 글꼴 라이브러리를 알려진 취약점이 없는 버전으로 올립니다. **Trusted Local Workspace** 계열은 앱이 저장하고 실행하고 내보내는 것을 더 쉽게 확인하게 합니다. 에이전트 실행을 되돌릴 수 있고, 무언가를 바꾸는 단계는 모두 감사 기록에 증거가 남습니다. 라이브러리의 서명된 팩 47개는 macOS와 Linux에서 샌드박스로 실행됩니다. 음성 대화와 회의 기록은 컴퓨터 안에서 처리합니다. 결정 장부, 과거 날짜에 묻기, 만약에 분기는 근거를 그때 모습 그대로 보관합니다. 데이터 폴더를 암호화하고 내 컴퓨터 두 대를 연결할 수 있습니다. Brain 저장소는 `KG_DB_FORMAT_VERSION = 5`로 바뀝니다. 이전 저장소는 사본을 만들고 검증한 뒤 업그레이드하며, 업그레이드한 저장소는 16.0.0에서 열 수 없습니다. 확장은 에디터가 시작하면 바로 열린 파일을 점검하고, 자기 사이드바를 가지며, 켜면 앞에 열린 파일이 무엇인지 본문 없이 앱에 알려 줍니다. 업그레이드 전에 호스트를 종료하고 전체 데이터 디렉터리를 백업하며 롤백을 위해 이전 설치 파일과 백업을 보관하세요.

**핵심 프로토콜은 기존과 호환됩니다.** 동기화, 상태, 회상, 임시 제안, `POST /agent`(`stream:true`), `strict`/`trusted`/`bypass` 모드는 이전과 동일하게 동작하며, 클라우드 에스컬레이션과 MCP는 에디터가 아닌 호스트에서 실행됩니다.

이 확장은 에디터를 데스크톱·웹 앱과 동일한 로컬 우선 Digital Brain, 명시적 동의 게이트, 교체 가능한 모델 워크플로(`MLX-VLM` / `llama.cpp` / `Ollama` / `LM Studio` / 선택적 클라우드), 제안 우선 Review Center에 연결합니다.

## 빠른 시작

데스크톱 앱 또는 npm CLI로 Lattice AI Rust 호스트를 설치하고 실행합니다.

1. **데스크톱 앱(권장)**: [GitHub Releases](https://github.com/TaeSooPark-PTS/LatticeAI/releases)에서 macOS `.dmg` 또는 Windows 설치 파일을 받아 Lattice AI를 실행합니다.
2. **npm CLI**:

```bash
npm install -g ltcai
ltcai
```

선택형 Apple Silicon MLX 로컬 모델 워커를 함께 설치하려면:

```bash
pip install "ltcai[local]"
```

그다음 확장을 설치합니다.

- [VS Code Marketplace: parktaesoo.ltcai](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)
- [Open VSX: parktaesoo.ltcai](https://open-vsx.org/extension/parktaesoo/ltcai)

`ltcai.serverUrl`을 지정하지 않으면 VS Code는 `~/.ltcai/host.json`에서 루프백 포트를 읽습니다. 유효한 정보가 없을 때만 `http://127.0.0.1:4825`를 사용합니다. 검토 및 승인 링크는 현재 연결을 따릅니다. 원격 주소와 포트가 일치하지 않는 레코드는 자동 연결에서 제외됩니다. 원격 연결은 주소를 직접 설정한 뒤 요청 전 연결을 승인하세요.

## 주요 기능

| 영역 | 설명 |
| --- | --- |
| 채팅 패널 | 워크스페이스 및 그래프 컨텍스트를 활용해 로컬 또는 클라우드 모델과 대화 |
| 현재 파일 작업 | 활성 파일에서 질문, 편집, 설명, 리팩터링, 테스트 생성 |
| Send To Lattice | 현재 파일이나 선택 영역을 워크스페이스 워크플로로 전송 |
| 동기화 상태 | 에디터 연결, 인덱싱, 동기화 완료, 오프라인 상태 확인 |
| 모델 워크플로 | Lattice AI가 관리하는 모델 로드, 전환, 사용 |
| 지식 그래프 | 파일, 노트, 스크린샷, 대화 기반 그래프 컨텍스트 활용 |
| 멀티 에이전트 워크플로 | 플래너/실행기/리뷰어 방식 코딩 워크플로 시작 |
| 로컬 우선 워크스페이스 | 개인 작업은 로컬에 보관하면서 조직 워크스페이스 패턴도 지원 |
| 네이티브 v4 앱 | `/app`을 주 제품 셸로 사용 |

## 명령어

| 명령어 | 단축키 | 설명 |
| --- | --- | --- |
| Lattice AI: Open Chat | `Cmd+Shift+A` | 워크스페이스 채팅 패널 열기 |
| Lattice AI: Edit Selection | `Cmd+Shift+E` | 선택한 코드 다시 작성 |
| Lattice AI: Load Model | `Cmd+Shift+M` | 로컬 또는 클라우드 모델 선택 |
| Lattice AI: Explain Selection | 우클릭 메뉴 | 선택한 코드 설명 |
| Lattice AI: Refactor Selection | 명령 팔레트 | 선택한 코드 리팩터링 |
| Lattice AI: Generate Tests | 명령 팔레트 | 집중 테스트 코드 생성 |
| Lattice AI: Send To Lattice | 명령 팔레트 | 파일 컨텍스트를 Lattice AI에 기록 |
| Lattice AI: Ask About Current File | 명령 팔레트 | 현재 파일 컨텍스트로 질문 |
| Lattice AI: Show Sync Status | 명령 팔레트 / 상태 표시줄 | 에디터-앱 브리지 상태 확인 |
| Lattice AI: Generate Terminal Command | 우클릭 메뉴 | 셸 명령어 생성 |
| Lattice AI: Save to Knowledge Garden | 우클릭 메뉴 | 스니펫이나 노트 저장 |

## 모델 워크플로

Lattice AI는 로컬 및 클라우드 모델을 모두 지원합니다.

- Apple Silicon에서는 현세대 멀티모달 로컬 모델에 `MLX-VLM`을 사용하며, `MLX-LM`은 표준 Gemma 4 메타데이터용 텍스트 폴백으로만 유지합니다.
- LM Studio, vLLM, llama.cpp, Ollama 호환 로컬 경로를 지원합니다.
- OpenAI, OpenRouter, Groq, Together AI 및 OpenAI 호환 엔드포인트를 지원합니다.
- 모델 카드는 제작 국가, 제작 회사, 실행 방식, 인터넷 사용 여부, 모델명, HF 검증 상태, 다운로드/로드 전략, 하드웨어 적합도를 공개합니다.

## 설정

기본 서버가 아닌 주소를 사용하거나 주소를 변경할 때 표시된 전송 대상을 확인하세요. 승인한 서버에는 작업 공간 요청과 저장된 토큰이 전달됩니다. 거부하면 연결하지 않습니다. 주소나 토큰이 바뀌면 대기 중인 승인 토큰을 지우고 이전 에이전트와 채팅 스트림의 응답을 무시합니다.

| 설정 키 | 기본값 | 설명 |
| --- | --- | --- |
| `ltcai.serverUrl` | `http://127.0.0.1:4825` | Lattice AI 워크스페이스 URL |
| `ltcai.authToken` | 비어 있음 | 선택적 Bearer 인증 토큰(`LATTICEAI_API_TOKEN` 환경 변수도 지원) |
| `ltcai.autoLoadModel` | `false` | 확장 활성화 시 기본 모델 자동 로드 |
| `ltcai.defaultModel` | 비어 있음 | 선택적 기본 모델 ID |
| `ltcai.checkDocuments` | `false` | 열린 파일을 Lattice에 알려, 글이 명령으로 실행될 수 있는 곳에는 입력하지 못하게 함 |

`ltcai.checkDocuments`를 켜면 앞에 있는 창이 열린 파일의 주소, 버전, SHA-256, 폴더 신뢰 여부, 터미널·노트북·디버거가 열려 있는지를 알려 줍니다. 파일 내용은 보내지 않습니다. 편집기·브라우저 연결 팩을 켜 두면 Lattice는 그런 곳이 열려 있는 동안, `tasks.json`처럼 저장하면 실행되는 파일, 밝힌 주소와 다른 곳에 있는 파일에 입력하지 않습니다. 사용자 설정에서만 켤 수 있어 프로젝트가 대신 켤 수 없습니다.

원격 또는 터널 서버 연결 예시:

```json
{
  "ltcai.serverUrl": "https://your-server.example"
}
```

## 링크

- [프로젝트 README](https://github.com/TaeSooPark-PTS/LatticeAI)
- [PyPI](https://pypi.org/project/ltcai/)
- [npm](https://www.npmjs.com/package/ltcai)
- [GitHub Releases](https://github.com/TaeSooPark-PTS/LatticeAI/releases)
- [변경 이력 (Changelog)](https://github.com/TaeSooPark-PTS/LatticeAI/blob/main/docs/CHANGELOG.md)
- [보안 정책 (Security Policy)](https://github.com/TaeSooPark-PTS/LatticeAI/blob/main/SECURITY.md)

## 라이선스

MIT — [TaeSoo Park](https://github.com/TaeSooPark-PTS)

확장은 VS Code와 함께 시작하므로, 열린 파일 확인을 켜 두면 처음 여는 파일부터 확인합니다. `npm run smoke:vscode-extension -- <실행 중인 앱 주소> <그 앱의 install_token 파일>`은 설치된 VS Code를 별도 프로필로 열어 확장을 돌리고, 확장이 보낸 내용을 그 앱이 확인하게 합니다. 다른 VS Code는 `LATTICE_VSCODE`로 지정합니다.

선택 영역 설명 명령은 파일 이름과 선택한 코드를 인증된 `/agents/api/code/outline`에 보냅니다. Rust 문법 분석기가 반환한 행 범위에 맞춰 대화 모델에 인라인 인용을 요청합니다. 모델이 제시한 행 번호를 원문과 대조하세요.
