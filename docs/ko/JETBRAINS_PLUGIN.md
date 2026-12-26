[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../jetbrains-plugin/README.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./JETBRAINS_PLUGIN.md)

# Lattice AI — JetBrains 플러그인

IntelliJ IDEA, PyCharm, WebStorm 등 2025.1 이후 JetBrains IDE에서 어떤 파일이 열려 있는지 이 컴퓨터의 Lattice AI 앱에 알려 줍니다. 앱은 확인한 파일에만 입력하고 터미널, 노트북, 실행 중인 디버거에는 입력하지 않습니다.

아직 JetBrains Marketplace에 없으며 대화나 편집 기능은 없습니다. 그 기능은 데스크톱 앱과 [VS Code 확장](./VSCODE_EXTENSION.md)에 있습니다.

## 켜기

1. 관리자로 Lattice AI를 실행하고 라이브러리에서 **편집기·브라우저 연결** 팩을 켭니다.
2. `jetbrains-plugin` 폴더에서 `gradle buildPlugin`으로 플러그인을 빌드합니다. 결과 파일은 `build/distributions`에 있습니다.
3. IDE에서 **Settings → Plugins → ⚙ → Install Plugin from Disk**를 열어 그 파일을 고릅니다.
4. **Tools → Let Lattice AI Check the Open File**을 고릅니다. 그전에는 꺼져 있습니다. 같은 메뉴로 끄면 앱도 곧바로 그 파일을 잊습니다.

## 보내는 것

| 보내는 것 | 보내지 않는 것 |
| --- | --- |
| 열린 파일의 주소와 언어, 저장 여부, 프로젝트 폴더, 프로젝트를 신뢰하는지 | 파일 내용. SHA-256만 보냅니다 |
| 터미널, 노트북, 디버거가 앞에 있는지 | 그 안의 내용 |

플러그인은 `~/.ltcai/host.json`에서 앱의 포트와 토큰을 읽고(`LATTICEAI_HOST_DISCOVERY`로 다른 파일을 지정) `127.0.0.1`만 받아들입니다. 리디렉션을 따르지 않고 프록시도 쓰지 않습니다. 보고는 `POST /api/documents/reports`로 가며, 이 경로는 아무것도 저장하지 않고 관리자만 쓸 수 있습니다. IDE에서 신뢰하지 않는 프로젝트는 그렇다고 알리고, 앱은 그곳에 입력하지 않습니다.

## 검사

`gradle test buildPlugin`에는 Java 21이 필요합니다. 실제 IntelliJ IDEA에서 파일을 열고 보고가 팩의 계약과 맞는지 확인합니다. CI에서는 `JetBrains plugin & Firefox extension` 작업이 실행합니다.
