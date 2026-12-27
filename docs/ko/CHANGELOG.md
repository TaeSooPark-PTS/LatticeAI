[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../CHANGELOG.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./CHANGELOG.md)

# 변경 이력 (Changelog)

최상단 항목은 현재 릴리스 라인 또는 미배포 `main` 브랜치 작업 내역입니다.
이전 항목은 해당 릴리스 시점의 동작을 기록한 이력이며, 공개 변경 이력은 `v13.0.0` 이후 버전만 유지합니다.

## [Unreleased]

- **PDF 팩**: `pdf-acroform`과 `vector-prepress`가 모든 대상에서 lopdf 0.47을 씁니다. WebAssembly 빌드가 쓰던 0.35는 깊게 중첩된 파일에서 스택이 넘쳤습니다. 이제 두 팩은 이런 파일에 `invalid_input`으로 답하며, 배포 사례로 확인합니다.
- **릴리스 순서**: 버전 태그는 모든 빌드가 통과한 뒤에 만듭니다. 릴리스 노트의 상대 링크는 전체 주소로 바꿉니다.
- **CI 재시도**: 러너를 받지 못한 작업만 같은 실행에서 간격을 늘려 가며 정해진 횟수까지 다시 돌립니다. 실제 실패와 통과한 작업은 반복하지 않습니다.
- **CI 범위**: Windows, macOS, Kani 작업은 관련 파일이 바뀔 때와 릴리스 전에 항상 실행합니다. 하나라도 건너뛴 실행으로는 릴리스할 수 없습니다.
- **의존성 보안**: 주간 검사가 `cargo-audit`으로 Rust 잠금 파일 세 개도 확인하고, Dependabot이 `plugins`도 업데이트합니다. Dependabot이 와일드카드를 읽지 못해 팩 워크스페이스의 구성원을 하나씩 적습니다.
- **CI 중복**: Windows 데스크톱 시험을 Windows 작업에 합치고, Linux 데스크톱 셋이 빌드 하나를, Kani 증명이 설치 하나를, 두 팩 작업이 Z3와 OpenCASCADE 빌드 하나를 함께 씁니다. 레드팀 사례집은 한 번만 실행합니다.

## [16.1.0] - 2026-12-27

- **워크스페이스 구성**: 크레이트 41개. `lattice-store-api`와 `lattice-graph-store`가 `lattice-knowledge`에서 그래프 저장을 넘겨받고, `lattice-egress`가 모든 HTTP 클라이언트를 만들며, `lattice-control-core`와 `lattice-desktop-macos`가 데스크톱 제어 프로세스를 나눕니다. `cargo xtask layers`는 프로그램마다 연결할 수 있는 무거운 크레이트도 검사합니다.
- **저장소 안전**: 커밋 로그가 있는 포맷 5입니다. 이전 저장소는 복사하고 검증한 뒤 업그레이드합니다. `ltcai doctor`로 사본을 나열·복원하고 손상된 색인을 다시 만들 수 있습니다. 3.51.3보다 오래된 SQLite는 거부합니다.
- **검색**: 벡터 색인을 백그라운드에서 만들고 따라잡으며, 새 청크는 바로 검색됩니다. 키워드·벡터·그래프 검색을 나란히 실행하고, 맞는 문서가 많으면 단어 점수 계산도 나눠서 합니다. 한국어는 조사, 어미, 복합 명사가 달라도 찾습니다.
- **재정렬과 검색 경로**: 순서가 확실하지 않을 때만 재정렬 모델을 부릅니다. 첫 결과가 모든 채널에서 앞서고 점수도 20% 이상 높으면 부르지 않습니다. 평가 자료 세 벌에서 결과를 바꾸지 않는 호출의 65~76%가 줄었고, 상위 다섯 건에서 빠진 문서는 없습니다. `LATTICEAI_RERANK=always`로 두면 매번 부릅니다. 후보가 둘뿐이면 늘 부릅니다. 채팅에서 그래프에 있는 대상을 둘 이상 말하거나 사람을 묻는 질문은 관계의 비중을 높입니다.
- **변경을 따라가는 커뮤니티**: 무언가 바뀌면 바뀐 연결의 양 끝에 있는 커뮤니티만 다시 계산합니다. 항목의 5%가 옮겨졌거나 모듈성이 0.02 떨어지면 컴퓨터가 쉴 때 그래프 전체를 다시 나눕니다. 이전 버전이 데이터베이스 안에 두던 벡터 색인도 같은 정리 때 지웁니다.
- **문서와 답변**: Word, Excel, PowerPoint, HWP, HWPX, PDF, HTML 표의 병합 셀과 머리글 경로를 검색, 문서 분석 API, 에이전트가 모두 그대로 받습니다. 채팅·에이전트·하네스 답변, 에이전트가 만든 파일, 팩에 쓰는 글의 틀린 계산에는 보여 주기 전에 고친 값을 표시합니다.
- **문서 구조**: 저장한 문서의 수식, 법령·계약 조항, 판례, 각주, 참고문헌이 그래프에 들어갑니다. 문서 목록에서 이를 보고, 새 판의 조항을 이전 판과 비교하고, 통합 문서의 수식 문제를 확인할 수 있습니다. 검색 칸에서 수식은 기호나 뜻으로, 조항은 번호로 찾습니다. 하나로 정해지지 않는 조항은 확실하다고 표시하지 않습니다.
- **PDF와 예전 텍스트 파일**: PDF의 띄어쓰기를 글자 폭과 위치로 판단해 한글이 한 글자씩 떨어지지 않습니다. macOS가 저장한 파일처럼 유니코드 표가 없는 한글 PDF도 읽습니다. CP949, EUC-KR, 조합형, UTF-16 텍스트 파일은 업로드, 감시 폴더, 에이전트의 읽기 도구에서 알아서 구별합니다.
- **다른 표기 검색**: 한글로 물어도 한자로 쓴 글을 찾고 그 반대도 됩니다(`계약서`와 `契約書`). 전각 글자, 풀어 쓴 자모, 자주 쓰는 약어 30여 개(`AI`, `MOU`, `NDA`)도 서로 찾습니다. 업데이트한 뒤 단어 색인을 백그라운드에서 다시 만듭니다.
- **오늘은 현지 날짜**: 질문의 "오늘", "어제", "이번 달", 결정의 재검토일, 연대기, 하루 클라우드 한도, 노트, 관리자 집계가 이제 앱이 도는 컴퓨터의 시간대를 따릅니다. 화면은 저장된 시각을 보는 사람의 시간대로 표시합니다. 전에는 한국에서 하루가 오전 9시에 시작했습니다. 저장된 시각은 UTC 그대로이며 고쳐 쓰지 않습니다.
- **캔버스와 큰 그래프**: 지식 캔버스를 브라우저뿐 아니라 앱에도 저장합니다. 두 창에서 함께 고치면 어느 쪽을 남길지 묻고 다른 쪽도 보관합니다. 카드는 구절의 현재 내용과 미디어 미리보기를 보여 주고, 문서의 구절 목록에서 골라 놓을 수 있습니다. 3D 그래프 직접 조작은 노드를 500개 대신 최대 100,000개까지 불러옵니다.
- **에이전트와 문서**: 에이전트가 PDF, 오피스, HWP 파일을 호스트 안에서 읽고 통합 문서는 수식 검사도 함께 받습니다. HWPX와 Word 문서 수정은 항상 바뀐 문단을 보여 주는 제안으로 저장되고, 승인한 변경만 기록됩니다. Word에는 하나씩 되돌릴 수 있는 변경 내용 추적으로 들어가며, 스타일과 각주를 비롯한 나머지 부분은 바이트까지 그대로입니다. `code_usages`와 `code_impact`는 코드가 쓰이는 곳과 커밋하지 않은 변경을 확인할 테스트를 알려 줍니다. 승인 카드에는 계획이 할 호출이 모두 나오고, 사람의 승인은 그 호출에만 적용됩니다. 실행 중에 새로 생긴 호출은 다시 승인을 받아야 합니다.
- **근거로 만드는 발표 자료**: 에이전트가 마스터 레이아웃 위에 글머리표, 표, 편집할 수 있는 차트를 넣은 PowerPoint 파일을 만듭니다. 파일을 쓰기 전에 글의 크기를 재서, 넘치는 내용은 다음 슬라이드로 넘기거나 글자를 줄이며 가장자리를 넘지 않습니다. 항목과 차트마다 어느 저장 항목에서 나왔는지 적을 수 있습니다. 그러면 발표자 노트에 출처가 들어가고, 출처에 없는 숫자는 사실처럼 보여 주지 않고 미확정으로 표시합니다. 그 사람이 읽을 수 있는 출처만 받습니다.
- **옛 내용이 남은 사본**: 문서, 슬라이드, 시트, 캔버스 카드가 어느 항목의 어떤 판으로 만들었는지 기억합니다. 그 항목이 바뀌거나 대체되거나 사라지면 **작업 → 검토**에 옛 내용이 남은 사본이 모두 나오고, 캔버스는 해당 카드를 표시하고 최신 내용으로 바꿔 줍니다. 원본이 다시 바뀔 때까지 그대로 둘 수도 있습니다. 확인은 변경과 같은 커밋에서 이루어지고 바뀐 항목을 가리키는 것만 봅니다(`/knowledge-graph/references`).
- **모델**: 멈춘 모델 서버는 다음 요청에서 다시 시작합니다. 프롬프트는 사람별 슬롯에서 이어집니다. 바뀌지 않은 답변은 표현만 다른 같은 질문에도 다시 쓸 수 있지만, 이름, 숫자, 부정, 조건이 다르면 쓰지 않습니다(`LATTICEAI_ANSWER_CACHE=0`이면 끔). 기록이 바뀌면 그 기록이 프롬프트에 들어간 답변만 끝납니다. 메모리가 부족하면 단계별로 모델을 내리고 실제로 비었는지 확인합니다.
- **전력**: 백그라운드 작업이 타이머 하나를 함께 쓰고, 컴퓨터가 한가하고 전원에 연결됐을 때 실행하며, 쉬는 모델을 내립니다.
- **신뢰**: 외부 요청은 용도별 규칙을 따르고, 공급자·MCP·워커로 가는 인터넷 주소의 평문 HTTP를 거부합니다. 관리자·에이전트·프로세스 메시지의 감사 기록은 동작 전에 하나의 해시 체인에 기록합니다.
- **단일 외부 통로**: 호스트와 데스크톱 앱이 직접 보내는 모든 요청이 외부 전송 프록시 하나를 지납니다. 프록시는 감사 체인에 먼저 기록하고, API 키를 금고에 보관하며, 권한이나 네트워크 모드가 바뀌면 연결을 닫습니다. 시작한 프로그램은 이 컴퓨터나 정해진 호스트에만 같은 프록시로 연결합니다. macOS와 Linux에서는 강제되고 Windows에서는 아직 강제되지 않습니다.
- **권한 토큰**: 에이전트 실행의 모든 도구 호출을 수명이 짧은 토큰으로 검사합니다. 토큰은 더 좁게만 넘길 수 있고, 역할이나 정책이 바뀌면 끝납니다.
- **팩**: 라이브러리에서 문서, 미디어, 데이터, 개발, 업무용 서명 팩 47개를 볼 수 있습니다. 팩마다 요청하는 권한을 보여 주며 관리자가 동의하기 전에는 꺼져 있습니다. 켠 팩은 macOS와 Linux의 샌드박스에서 실행되고, 자체 기록을 암호화해 보관하며, 무언가를 보내거나 데이터를 바꾸기 전에 승인을 받습니다. 다른 게시자의 번들은 그 게시자의 키를 먼저 신뢰해야 설치됩니다. 한 실행의 결과 파일을 다음 실행의 입력으로 쓸 수 있고, Arrow만 읽는 팩에 CSV나 Parquet 표를 주면 자동으로 바꿔 넣으며, 그림은 결과와 함께 바로 보여 줍니다. 팩의 제안은 검토 대기열에서 기다립니다. 승인하면 새 파일을 쓰거나, 그림을 캔버스에 놓거나, 기한을 할 일에 추가하거나, 그사이 바뀌지 않은 엑셀 파일에 검토한 셀을 써넣습니다. 새 파일은 기존 파일을 덮어쓰지 않습니다. 팩은 메일 서버, 메시지 브로커, 실시간 웹 서비스와 계속 연결할 수도 있습니다. 비밀번호나 키는 이름을 붙여, 쓸 주소와 함께 저장합니다. 팩에는 이름만 전달되고 연결 암호화와 로그인은 외부 전송 프로세스가 맡습니다. 팩은 자체 화면을 가져올 수 있고, 이 화면은 권한 없는 프레임에서 실행됩니다. Windows와 Docker 이미지에서는 아직 팩을 실행하지 않습니다. 시리얼 팩은 Linux 커널의 USB 시리얼 장치로, 실제 어댑터용 드라이버를 거쳐 시험합니다.
- **실험 팩**: 아직 효과가 증명되지 않은 팩 15개를 소스에만 두고 릴리스에는 넣지 않습니다. 출처가 확인된 학습 데이터 모음, 다른 설치본에 흐린 합계로만 답하기, 비상 정지를 시험한 장비만 움직이기, 휴대폰에서 사진과 메모 보내기, 헤드셋으로 그래프 보기, 로컬 모델에 작은 어댑터 가르치기, 단어 미리 추측하기, 컴퓨터 두 대나 프로세서 두 종류로 모델 나눠 돌리기, 노래를 파트별로 나누기, 영상에서 대상 오려 내기입니다. 네 개는 문서와 도면용입니다. `cad-step`은 스케치와 피처로 부품을 만들고 STEP 파일을 읽고 씁니다. `point-cloud`는 LAS, PLY 같은 레이저 스캔 파일을 엽니다. `geo-contour`는 스캔한 등고선 지도를 높이가 붙은 선으로 바꿉니다. `music-omr`은 인쇄된 악보의 사진이나 PDF를 읽고 마디 길이를 모두 확인한 뒤 들려주고 MusicXML로 씁니다. 팩마다 정한 목표와 잰 값은 못 미쳤거나 재지 못한 것까지 `plugins/labs/README.md`에 적었습니다. `LATTICE_PACKS_LABS=1`로 빌드하면 들어가고, 그 뒤에도 하나씩 직접 켜야 합니다. `cad-step`은 이제 OpenCASCADE를 품은 별도 프로그램으로 돌며, 고른 모서리를 둥글리거나 깎고, 한 부품에서 다른 부품을 빼고, 부품을 복사해 제자리에 놓고, 조립품을 STEP으로 씁니다. `music-omr`도 별도 프로그램으로 돌며 한 번에 200쪽까지 읽습니다. `local-lora`는 배우는 동안 모델이 원래 알던 것을 붙들어 둡니다. 처음 보는 문항에서 한국어 영화 평 어댑터는 30점 올랐고, 일반 문항은 0.8점만 떨어져 목표(2점 이내)를 지켰습니다. `speculative-next`는 맥에서도 에너지를 재고, 추측 모델이 적어 둔 단어만 내놓습니다. 이 컴퓨터에서 가르친 추측 모델로 재 보니 한 줄 추측보다 1.11~1.14배 빨랐고(목표 1.2배), 단어 하나에 드는 에너지는 추측 없이 할 때의 1/3.4~1/3.8이었습니다. `hetero-scheduler`는 일부를 아무도 재지 않는 곳에서 했으면 에너지를 적지 않습니다.
- **내 기기**: 설정에서 내 컴퓨터 두 대를 연결해 작업 공간을 암호화된 상태로 똑같이 유지합니다. 연결할 때 코드를 입력하고 양쪽 화면의 숫자 6자리를 직접 비교합니다. 양쪽에서 같은 항목을 바꾸면 고를 때까지 두 버전을 모두 보관합니다. 보낼 내용을 컬렉션이나 최근 며칠로 제한하고, 승인을 기다리는 워크플로를 옮기고, 변경 내용을 파일로 전달하고, 내용을 읽을 수 없는 자체 중계 서버를 쓸 수 있습니다. 기본으로 꺼져 있으며 비공개 항목은 기기를 떠나지 않습니다.
- **결정 기록**: 작업 → 결정에서 무엇을 왜 골랐는지, 어떤 가정과 기대로 정했는지 남깁니다. 근거는 그 순간의 내용으로 보관하고, 나중에 바뀌면 알려 줍니다. 확인할 날이 되면 실제 금액, 날짜, 답을 기대와 비교합니다. 남긴 기록은 고치거나 지울 수 없고 새 결정으로만 바꿉니다. 결정은 이 컴퓨터에만 남으며 백업에 포함됩니다.
- **확률 보정**: 같은 화면에서 적어 둔 확률과 실제 결과를 비교합니다. 브라이어 점수, 보정 곡선, 자신감이 지나치거나 모자란지, 바라는 쪽으로 치우쳤는지 보여 줍니다. 결과가 열 개 이상이고 우연으로 설명되지 않는 차이일 때만 알려 줍니다. 내 결정이나 작업 공간에 공유한 결정을 대상으로 이 컴퓨터에서 계산하며, 저장하거나 보내지 않습니다.
- **그날 기준으로 묻기**: 연대기 화면에서 어느 날에 사실이던 것만으로, 원하면 다른 어느 날까지 저장한 내용만으로 답을 찾습니다. 날짜는 질문이나 두 칸에 우리말로 적으면 됩니다. 이미 끝났거나 새 내용으로 바뀐 것은 근거로 쓰지 않고, 이유와 함께 따로 보여 줍니다. 연결을 세 단계까지 따라가며, 그래프에 반대된다고 저장된 내용이나 같은 이야기에 숫자가 다른 내용은 나란히 보여 줍니다. 긴 문서는 해당하는 대목을 찾아 보여 줍니다. 같은 두 날짜로 같은 질문을 하면 나중에 내용이 바뀌어도 답이 같습니다. 예전 문구는 보관하지 않으므로 글 자체는 지금 문구로 나옵니다. 경로는 `POST /api/brain/as-of/ask`입니다. 여러 단계 검색도 이제 바뀐 지식을 거쳐 가지 않습니다.
- **하루 동안 기억하기**: 설정에서 켜면 맨 앞 창에서 사실이나 선호로 보이는 줄, 새로 복사한 글, 터미널 명령, 브라우저 제목을 최대 24시간 보관합니다. 관리자가 하나씩 켜기 전에는 모두 꺼져 있고, 끄면 모은 글을 바로 지웁니다. 비밀처럼 보이는 내용이 있으면 저장하기 전에 글 전체를 버립니다. 비밀번호 관리자가 표시한 복사본은 읽지 않으며, 시크릿 창과 제외한 앱은 건너뜁니다. 글은 `perception.sqlite`에만 있고 그래프와 모든 백업에서 빠지며, 화면 그림은 저장하지 않습니다. 복사한 글은 macOS에서만 지원합니다. 터미널 명령은 `ltcai stream hook zsh`(또는 `bash`)가 알려 주는 줄을 셸에 직접 넣어야 시작됩니다.
- **기억할지 정하기**: 작업 → 검토에 관리자의 결정을 기다리는 기억이 나옵니다. 하루 안에 화면에 세 번 따로 나타난 사실, 여러 번 같은 방식으로 성공하거나 실패한 작업, 여러 대화에 나온 메모에서 찾습니다. 컴퓨터가 쉬는 동안 찾으며 설정에서 끌 수 있습니다. 승인한 것만 쓰고, 거절한 것은 단어 순서가 바뀌어도 다시 제안하지 않습니다.
- **병합을 정확히 되돌리기**: 롤백하면 두 간선 테이블의 모든 연결이, 병합 전에 있던 링크까지 포함해 예전과 똑같이 돌아갑니다. 이어서 한 병합은 마지막 것부터 되돌립니다. 병합한 뒤 문서를 다시 읽어도 실패하지 않습니다. 서로 다르다고 표시한 쌍은 표시를 지우기 전까지 다시 제안하거나 연결하거나 병합하지 않으며, 다른 항목을 거쳐서도 마찬가지입니다. 병합하지 않고 표시만 하려면 `POST /api/brain/entities/reject`와 `/reject/withdraw`를 씁니다. 병합 화면은 이름, 두 가지 결정, 거절한 이유를 보여 줍니다.
- **만약에 시나리오**: 비용 비교 외에, 값, 계산식, 일정, 믿고 있던 사실이 달라지면 무엇이 따라 바뀌는지 볼 수 있습니다. 지금과 가정한 상황을 나란히 보여 주고, 밀리는 일정과 틀렸다고 가정한 사실에 기대는 결정·자료를 함께 알려 줍니다. 금액과 날짜는 우리말로 쓴 그대로 읽고, 단위가 섞이면 계산하지 않습니다. 읽기 전용 연결에서 계산하므로 그래프는 그대로입니다. 저장한 시나리오에는 어디서 갈라졌는지 남고 백업에 포함됩니다.
- **데스크톱 제어**: 캡처와 입력을 별도 프로세스에서 실행합니다. 화면을 본 뒤 모니터 구성이나 보이는 스페이스가 바뀌면, 새 스크린샷을 찍기 전까지 그 전에 고른 위치의 클릭을 거부합니다. macOS에서는 스크린샷의 한글·영문 글자를 Mac 안에서 읽어, 비밀 값은 그림이 프로세스를 떠나기 전에 가리고 나머지는 인용된 데이터로 에이전트에 전달합니다. 화면에 있던 글을 그대로 입력하려면 사람의 허락이 필요합니다. 검토하고 서명한 표에 없는 버튼은 누를 때마다 물어봅니다. 이 표는 아직 제공하지 않습니다. Windows와 Linux도 같은 제어 프로세스를 씁니다. Linux에서는 시스템 호출 필터로, Windows에서는 설치 프로그램이 관리자 권한으로 한 번 설정하는 차단으로 네트워크를 끊습니다. Wayland에서는 공유할 창 하나를 사람이 고릅니다. Linux 데스크톱에 부족한 것은 에이전트 화면에서 알려 줍니다. CI가 Windows, X11, sway, GNOME에서 실제 창을 조작해 확인합니다. KDE, 배율이 다른 두 모니터, 사람이 쓰는 Windows PC에서는 아직 확인하지 않았습니다.
- **웹 페이지와 편집기에 입력하기**: 브라우저 확장(이제 Firefox 포함), VS Code 확장, 새 JetBrains IDE 플러그인이 앞에 어떤 페이지나 파일이 있는지 앱에 알려 줄 수 있습니다. 칸에 적힌 값과 파일 내용은 보내지 않습니다. 그러면 앱은 확인한 페이지에서만 입력하고 클릭하며, 터미널, 노트북, 원격 화면처럼 입력한 글을 실행하는 곳과 다른 주소를 대는 페이지에는 입력하지 않습니다. 브라우저 확장은 앞에 보이는 페이지의 글을 "하루 동안 기억하기"로 넘길 수도 있습니다. 모두 처음에는 꺼져 있습니다. VS Code 확장은 편집기와 함께 시작하고 자체 사이드바가 있습니다.
- **화면에서 하는 일을 항상 표시**: 화면을 읽거나 마우스와 키보드를 쓰거나 마이크를 켜면 앱 상단과 데스크톱 앱의 메뉴 막대(트레이)에 표시되고, 한 번 눌러 읽어 주던 답변까지 모두 멈출 수 있습니다. 긴급 멈춤 단축키는 Linux에서도 동작합니다. X11에서는 앱이 직접 키를 받고, Wayland에서는 데스크톱에 단축키를 요청합니다. 그런 기능이 없는 데스크톱에서는 `ltcai stop` 명령에 직접 단축키를 지정하면 됩니다.
- **macOS 데스크톱 앱 수정**: 소스 폴더 밖에 설치한 앱도 자기 화면 파일을 찾고, 처음 켤 때 창이 바로 로그인됩니다. 패키징한 앱이 카메라 사용을 선언해 팩이 카메라를 요청할 수 있습니다. 개발자 팀 서명이 없어도 데이터 잠금의 기기 키를 Secure Enclave에 둡니다. 승인 창에 답한 직후 데스크톱 제어 프로세스가 끝나던 문제를 고쳤고, 화면 작업을 다시 실행할 때 권한이 없으면 다른 앱이 앞에 있다고 하지 않고 권한이 없다고 알립니다. 비정상 종료로 남은 램 디스크는 마운트하기 전에 남은 것까지 한 번에 한 프로그램만 뒤에서 치우고, macOS의 디스크 서비스가 멈춰도 앱 시작은 최대 10초만 기다립니다.
- **화면 작업 반복**: 화면에서 하는 단계를 이름을 붙여 기록하고 다른 값으로 다시 실행할 수 있습니다. 단계마다 역할과 이름으로 버튼을 찾으므로 창 배치가 바뀌어도 동작하며, 권한은 매번 다시 확인합니다. 버튼을 찾지 못하거나 결과가 다르면 멈춥니다. 에이전트는 다음에 쓸 버튼을 짧게 제한된 답으로 고르고 최대 세 단계까지 미리 볼 수 있습니다.
- **화면에 대해 묻기**: 연대기 화면에서 앞에 있는 창과, 원하면 전에 적어 둔 내용에 대해 질문할 수 있습니다. 답마다 근거를 표시하고 화면에서 위치를 보여 줍니다. 그림은 저장하지 않습니다. 읽을 글자가 없는 창은 작은 로컬 시각 모델이 설치돼 있으면 비밀 정보를 가린 뒤 설명하게 할 수 있습니다.
- **음성과 회의록**: 앱과 말로 대화하고 답변을 들을 수 있습니다. 듣기, 읽어 주기, 모델은 네트워크가 없는 샌드박스 프로세스로 컴퓨터 안에서 실행합니다. 말을 시작하면 읽던 음성이 멈추고 그 사람이 실행한 에이전트 작업도 중단됩니다. "멈춰"라고 하면 계속을 누를 때까지 새 작업을 시작하지 않습니다. 답변을 볼 권한이 사라지면 읽기도 바로 멈춥니다. 마이크, 공유한 화면, 녹음 파일로 회의를 받아 적고 할 일, 담당자, 기한, 근거가 된 말을 찾으며, 사람이 저장할 때만 그래프에 넣습니다. 음성 모델은 관리자가 크기와 출처, 약관을 확인하고 요청할 때만 내려받습니다. macOS와 Linux에서만 동작합니다. 한국인이 읽은 녹음 60개(FLEURS)에서 `whisper-base`는 글자의 13.6%, `whisper-small`은 7.8%를 틀렸습니다. 읽던 음성은 두 단계로 멈춥니다. 말일 수도 있는 소리에는 잠시 멈추기만 하고, 말로 확인되면 완전히 멈춥니다. 아무도 말하지 않았으면 한 글자도 잃지 않고 이어 읽습니다. 실제 한국인이 읽은 문장 시작 912번에서 절반은 39ms 안에, 95%는 69ms 안에 조용해졌습니다(목표 80ms). 방 안의 소음으로는 읽기가 끊기지 않으며, 10초에 길어야 0.25초 멈칫합니다. 쉬지 않고 읽어 주는 목소리가 사람의 말을 늦추지 않도록, 호스트는 음성 처리기보다 마이크를 먼저 읽습니다.
- **대화가 보이는 자리**: 음성 버튼을 입력칸 아래의 다른 도구와 같은 줄에 두어, 작은 창에서도 답변이 가려지지 않습니다. 휴대전화 크기에서 테마 가져오기 글자가 한 자씩 접히지 않습니다.
- **팩이 쓰는 모델**: 음성 정리, 말한 사람 구분, 한국어 손글씨와 수식 인식을 팩에서 쓸 수 있습니다. 관리자가 팩 카드에서 모델을 설치하며, 음성과 같은 네트워크 없는 프로세스에서 실행합니다. 목록은 `plugins/PACKS.md`에 있습니다.
- **말한 사람 구분**: `audio-diarization` 팩이 사람이 말하는 구간을 듣는 모델을 쓸 수 있습니다. 조정에 쓰지 않은 공개 자료 VoxConverse 녹음 22개에서 잘못 배정한 시간이 12.9%에서 6.2%로 줄었습니다.
- **손글씨 수식**: `ocr-math-handwriting` 팩이 TexTeller 3 모델(내려받는 크기 약 320MB)로 수식을 읽습니다. 공개 시험 자료 MathWriting의 손글씨 수식 400개에서 글자 오류는 6.7%였고 303개를 완전히 맞혔습니다. 모델이 공개한 학습 자료 목록에는 이 자료가 없습니다. CROHME는 모델이 학습에 쓴 자료라서 그 결과는 쓰지 않습니다. 수식 전체가 맞을 가능성이 높을 때만 확실하다고 표시하며, 그런 223개 중 205개가 완전히 맞았습니다.
- **수정**: 저장된 파일이 약 4,000개를 넘는 지식 베이스는 `.latticebrain` 백업을 만들 수 없었습니다. 이제 백업 하나에 파일 60,000개, 데이터베이스 1GiB, 압축 후 512MiB까지 들어갑니다. 16.1.0 이전 버전은 자기 한도보다 큰 백업을 거절합니다. Office 문서의 한도는 그대로입니다.
- **손을 쓰지 않는 사용**: 음성 대화를 켜 두면 어느 화면에서나 말로 화면을 열고, 스크롤하고, 요약을 부탁하고, 승인을 처리합니다. 알아들은 말과 읽는 내용은 자막으로 보입니다. 말로는 메모와 미리 준비된 글 수정만 승인할 수 있습니다. 실행, 전송, 삭제, 나중에 돌아갈 작업 설정은 화면에서 직접 눌러야 하며, 서버가 단계마다 확인합니다. 짧은 한국어 명령은 앱이 아는 말을 미리 알려 주고 듣습니다. 합성 음성 네 가지로 말한 명령에서 틀린 글자가 53%에서 14%로 줄었고, 실제 사람이 말한 명령으로는 아직 재지 않았습니다. 화면을 열거나 스크롤하거나 요약, 대기 목록을 부탁하는 말은 한두 소리를 잘못 들어도 알아듣습니다. 승인과 거절은 정확히 들었을 때만 받습니다. 승인, 거절, 멈춤은 힌트 없이 한 번 더 들은 결과와 맞을 때만 받아들입니다. 컴퓨터 목소리 9개로 말한 명령 270번 중 84%를 첫 번에 알아들었습니다(이전 76%). 한국인의 일반 말소리 704조각에서 승인, 거절, 멈춤으로 잘못 들은 것은 없었고, 5번은 화면을 열거나 스크롤하거나 도움말을 보여 주었습니다. 승인인지 분명히 듣지 못하면 아무것도 승인하지 않고 다시 말해 달라고 합니다.
- **제안과 손동작 실험 팩**: `ambient-proactive`는 일과 일 사이에만 기다리는 일을 작은 카드로 알립니다. 집중하는 동안에는 보이지 않고 한 시간에 두 번을 넘지 않습니다. `hand-gesture-cmd`는 카메라 앞에서 편 손을 움직여 화면을 넘기고 스크롤하며, 영상은 저장하지 않습니다. 둘 다 배포판에는 들어가지 않고, 설치하고 동의하기 전에는 꺼져 있습니다. 실제 사용자를 대상으로 한 기준은 아직 측정하지 않았습니다.
- **테마**: 테마와 화면 배치를 사람별로 저장해 다른 브라우저나 포트에서도 유지합니다. 이름과 색 외의 내용이 든 테마는 앱이 거부합니다.
- **다른 에이전트에게 일 넘기기**: 대기 중인 워크플로 실행을 상세 화면에서 다른 에이전트에게 넘길 수 있습니다. 받는 쪽은 인계 내용을 실행 기록과 대조하고, 끝난 단계는 그대로 둔 채 남은 단계만 합니다. 바뀌었거나 지어냈거나 끝난 단계가 빠졌거나 이미 쓴 인계는 거부하며, 읽기만 하는 에이전트는 무언가를 바꾸는 단계를 맡을 수 없습니다. 멀티 에이전트 실행의 역할들도 서로 넘길 때마다 같은 방법으로 확인합니다.
- **가르친 업무**: 모델이 가르친 업무의 규칙을 제안할 수 있습니다. 제안은 소유자가 채택하기 전까지 규칙과 따로 두며, 채택한 판도 시험을 통과해야 합니다. 지시문처럼 읽히거나 문서를 베꼈거나 예시에만 있는 값을 적은 제안은 걸러내고, 지시문이 섞인 예시는 모델에게 보여주지 않습니다. 저장된 예시가 빠졌거나 기대 정답이 없는 사례가 있으면 시험은 실패합니다. 실행과 재시도는 시작할 때의 판을 그대로 쓰므로 `adjudicate`에 `first`를 보낼 때는 `revision`도 보내야 합니다.
- **배운 작업 순서**: 같은 작업을 같은 방식으로 세 번 끝내면, 에이전트가 요청에서 바뀌는 부분을 나눈 단계 초안을 만들어 그 작업을 한 사람의 검토함에 넣습니다. 승인한 단계는 계획, 단계별 판단, 검증을 모델에게 묻지 않고 실행하며 권한 확인은 그대로 거칩니다. 단계가 실패하면 모델이 이어받습니다. 문서 속 지시문, 비밀 값, 개인정보가 든 실행은 저장하지 않고, 셸, 네트워크, 데스크톱을 쓰는 작업은 배우지 않습니다. 워크플로 화면에서 배운 순서와 아낀 모델 호출을 보고 멈출 수 있습니다.
- **추가**: Agent 실행을 되돌릴 수 있습니다. 실행이 파일을 쓰기 전에 원래 내용을 내구성 워크플로 데이터베이스에 보관합니다. 실행이 실패하거나 중단되거나 호출한 쪽이 떠나거나 앱과 함께 꺼지면, 쓰다 만 파일과 새 폴더까지 모두 되돌립니다. 그 뒤에 다른 사람이 바꾼 파일은 그대로 두고, 클릭·빌드·배포와 함께 검토함에 올립니다. **작업** 화면에서 실행마다 무엇이 바뀌었는지 보고, 끝난 실행은 14일 동안 되돌리거나 다시 적용할 수 있습니다.
- **보안**: 버전이 붙은 레드팀 사례집을 변경마다 실제 보호 장치에 대해 실행하고, 실패하면 CI를 막습니다. 사례집으로 세 가지 틈을 찾아 막았습니다. 파일이 대소문자·전각·공백을 바꾼 태그로 데이터 틀을 끝낼 수 있던 문제, 비평기가 인용된 파일 내용을 틀 없이 보던 문제, 데이터를 보내라고 지시하는 로컬 파일을 읽은 뒤에도 웹 요청이 막히지 않던 문제입니다.
- **개인정보**: 계정을 삭제하거나 작업 공간을 보관 처리하면 Agent 실행이 남긴 파일 사본, 보관된 실행, 배운 작업 순서와 초안도 함께 지우고 데이터베이스에서 덮어씁니다. 아직 진행 중인 실행은 파일을 되돌린 뒤에 지워집니다.
- **Agent**: Agent가 쓴 테스트를 일부러 망가뜨린 코드 사본에서 시험합니다. 오류를 한 번도 잡아내지 못한 테스트는 저장하지 않고, 시험할 수 없는 테스트는 직접 검토하도록 남깁니다. 빌드와 패키징 스크립트는 제한이 강제되는 샌드박스에서 실행됩니다. **변경**: 빌드는 작업 공간 밖을 읽거나 쓸 수 없고, 샌드박스를 쓸 수 없는 환경에서는 실행되지 않습니다.
- **Agent와 워크플로**: 무언가를 바꾸는 단계마다 무엇이 허용했는지, 무엇을 근거로 했는지, 어떻게 끝났는지를 감사 기록 체인에 남깁니다. 기록할 수 없는 단계는 실행하지 않습니다. "Agent가 바꾼 것"과 워크플로 실행 상세에서 기록을 확인하고, 다른 사람이 검증할 수 있도록 저장할 수 있습니다.
- **조직 정책**: 조직이 서명한 정책이 관리자를 포함해 그 컴퓨터의 모든 계정에 적용됩니다. 허용 모델, 클라우드 모델, 외부 호스트, 역할·테넌트·메일 도메인·시간에 따른 API 경로, 감사 기록의 보존 기간과 전송 위치를 정합니다. 경로 규칙은 에이전트, 도구 화면, MCP, 작업 흐름이 쓰는 도구에도 적용됩니다. `ltcai org`로 키를 만들고 서명하고 설치합니다. 정책이 손상되면 열리는 대신 닫히고, 관리자가 키를 고정한 컴퓨터는 정책이 없어져도 닫힙니다.
- **네트워크 없는 컴퓨터**: 소버린 프로필에서는 앱이 다른 컴퓨터에 연결하지 않으며 안에서 끌 수 없습니다. 모델, 팩, 데이터는 `ltcai bundle`로 서명된 폴더에서 가져오고, 바뀌었거나 더 오래된 번들은 거절합니다.
- **공평한 분배**: 정책에 테넌트가 있으면 이미 차지한 몫이 적은 테넌트부터 번갈아 모델 답변을 시작하고 테넌트별 한도를 지킵니다. 저장된 답변은 같은 테넌트 안에서만 다시 씁니다.
- **호환성**: 더 새 버전의 백업은 아무것도 바꾸지 않고 거절하며 업데이트하라고 알려 줍니다. 그래프 저장 형식 5는 이번 버전이 쓰는 그대로 고정하고, 테스트가 모든 표, 색인, 트리거를 비교합니다. 테스트는 16.0.0과 16.1.0이 만든 백업을 복원하고, 보관해 둔 프로토콜 3.0 팩을 실행하며, 팩 매니페스트와 WIT 인터페이스에 추가만 허용합니다. `scripts/soak_host.py`는 실제 호스트를 몇 시간 동안 쓰면서 없어진 노트와 늘어나는 메모리를 찾습니다. 8시간 동안 노트 58,100개, 재시작 145번, 백업 복원 581번에서 잃은 것이 없었습니다.
- **모든 순서로 확인**: 화면 제어 권한, 누르고 있는 키의 기록, 답변을 보여 주기 전의 관문을 범위가 정해진 모델이 허용하는 모든 스레드 순서로 테스트하고, 워크플로 저장소는 모든 데이터베이스 문장 순서로 테스트합니다. **수정**: 워크플로 실행이 끝나는 순간에 도착한 취소나 승인이 더는 사라지지 않습니다. 제어 권한, 실행 허가, 누르고 있는 키, 답변 관문, 워크플로 승인은 Kani가 가능한 모든 값에서 확인한 증명 20개로도 검증합니다([한계](DEVELOPMENT.md#증명과-모델-검사)).
- **화면의 글은 지시가 되지 않음**: 에이전트가 화면을 본 뒤에는 웹 요청도, 브라우저로 여는 주소도 밖으로 나가지 않습니다. 화면 그림에 개인 정보가 있을 수 있고, 그 그림이 요청을 시켰을 수도 있기 때문입니다. 브라우저는 http와 https 주소만 열고, 파일이나 다른 프로그램을 시작하는 링크는 더 이상 열지 않습니다. Windows에서는 셸이 주소를 읽지 않습니다. 파일에 숨긴 레드팀 공격은 이제 화면의 창에서도, 지시를 그대로 따르는 모델로 모두 시험합니다.
- **Windows 수정**: `System Volume Information`처럼 시스템만 쓰는 폴더가 있는 컴퓨터에서도 에이전트가 다시 파일을 쓰고 도구를 실행합니다. 지식 그래프를 업그레이드하거나 고치기 전의 사본이 제대로 저장되어 예전 그래프가 열립니다. 가장 최근에 쓴 프롬프트 슬롯이 가장 오래 남고, 바뀐 파일 이름은 `/`로 표시하며, `npm run`이 샌드박스에서 시작됩니다. 화면 조작은 자기 클릭을 사람의 클릭으로 오해하지 않고, 관리자 창은 포인터를 움직이기 전에 거절합니다.
- 데이터 폴더를 암호화하거나 암호화를 풀거나 복원할 때, 표마다가 아니라 데이터베이스마다 한 번만 디스크를 기다립니다. 느린 디스크에서는 이 대기가 20초를 넘기도 했습니다. 데이터 폴더가 열리지 않는 이유도 로그에 남습니다.
- Linux에서 CAD 커널이 충돌 없이 끝나고, 디버거 팩은 실행 중인 프로그램에 연결하지 못하게 막는 Linux 설정을 알려 줍니다. Linux에서는 소스 파일을 읽을 수 없을 때 샌드박스 안에서 충돌하는 lldb 20과 21을 건너뛰고, gdb 14 이상이나 lldb 22 이상을 씁니다.
- **macOS의 규칙 검증기**: `smt-z3` 팩의 풀이 엔진은 이전 macOS에 없는 기능이 필요해 macOS 13.3 이상용으로 빌드합니다. 다른 팩과 앱의 최소 버전은 그대로 macOS 11입니다.
- **수정**: 데이터베이스가 빈 공간을 큰 단위로 돌려줍니다. 전에는 한 번에 한 쪽씩 돌려주어 느린 디스크에서 아주 오래 걸렸습니다.
- **수정**: VS Code 확장이 명령을 한 번 써야만 열린 파일을 확인하고, 화면이 전용 사이드바가 아니라 탐색기 안에 나오던 문제를 고쳤습니다. 이제 VS Code와 함께 시작합니다. 작업 공간 상태 뷰가 든 아카이브 복원이 더는 실패하지 않고, 근사 검색이 최신 10,000행보다 많은 기록을 다루며, 띄어쓰기 없는 긴 한국어 때문에 질문이 멈추지 않습니다. Linux에서는 끝난 백업과 복원에 쓴 메모리를 시스템에 돌려줍니다. 60번 되풀이한 뒤 예전에는 641 MiB를 붙잡고 있었고 이제는 38 MiB입니다. 쓰기 로그를 비우는 체크포인트가 쓰기를 멈춰 세우기 전에 로그를 먼저 복사하므로, 디스크가 바쁠 때 노트 저장이 "database is locked"로 실패할 일이 줄었습니다.
- **데이터 폴더 암호화**: 설정에서 데이터 폴더의 데이터베이스, 원본 파일, 대화, 계정 정보를 암호화할 수 있습니다. 키는 컴퓨터의 보안 칩이나 키 보관함에 두고, 복구 코드는 한 번만 보여 줍니다. 기존 자료는 다음 시작 때 파일마다 검사하며 옮기고, 중간에 꺼져도 이어서 합니다. 내보낸 파일, 로그, 모델, 에이전트와 팩의 작업 폴더는 암호화하지 않으며 설정에 그 목록이 나옵니다. 기본으로 꺼져 있습니다.
- **보안 키**: 패스키나 YubiKey로 암호화한 폴더를 열고, 에이전트 단계 승인, 복원, 삭제 같은 위험한 요청마다 서명을 요구할 수 있습니다. 키는 실행할 요청 그대로에 서명합니다. 등록이 2분을 넘기면 화면이 시간이 지났다고 알리고 다시 시작하게 합니다. `localhost` 주소로 연 브라우저에서 쓸 수 있고 데스크톱 앱 창에서는 쓸 수 없습니다.
- **암호화 백업**: 암호화한 폴더를 직접 또는 매일 백업하며 다른 디스크에도 저장할 수 있습니다. 이미 저장한 조각은 다시 저장하지 않습니다. 복원은 지금 상태를 백업한 뒤 다음 시작 때 실행하고, 다른 컴퓨터에서는 복구 코드로 엽니다.
- **작업 공간 완전 삭제**: 작업 공간을 모든 데이터베이스, 파일, 색인에서 지우고 그 키를 없앤 뒤 나머지를 새 키로 다시 씁니다. 아직 그 작업 공간이 든 백업을 알려 주고, 그런 백업을 복원하면 다시 지웁니다.
- **가린 문서 공유**: 저장한 문서에서 고른 말을 가린 파일을 만듭니다. 받는 사람은 가린 내용을 알지 못한 채 보이는 글이 바뀌지 않았는지, 어느 기기에서 만들었는지 확인할 수 있습니다.
- **다시 시작해도 이어지는 대화**: 암호화한 폴더에서는 `llama-server`의 프롬프트 슬롯을 암호화해 보관하므로 긴 대화를 처음부터 다시 읽지 않습니다. 작은 모델로 시험했을 때 다시 시작한 뒤 읽은 토큰이 5,701개에서 887개로 줄었습니다. Windows에서는 쓸 수 없습니다.
- **큰 폴더에서 더 빠른 검색**: 단어 검색이 모든 노드를 읽지 않고 색인을 찾습니다. 문단 10만 개에서 95번째 백분위 응답이 약 0.3초에서 0.05초로 줄었으며, 암호화한 폴더에서도 같습니다. 세 글자보다 짧은 단어는 지금도 전체를 읽습니다. 단어, 의미, 관계를 합친 검색은 연결을 새로 여는 대신 열려 있는 연결을 빌리고, 답에 들어갈 수 있는 관계만 읽습니다.
- **안내 문서**: README를 한눈에 들어오게 줄이고 화면을 넣었습니다. "첫 30분"은 이제 명령과 실패했을 때 할 일이 있는 설치 안내입니다. 문서 모음은 하려는 일에 따라 나누었고, 크레이트 지도의 의존 관계는 코드와 같습니다. 옛 버전 화면 그림은 지웠습니다.
- **차분해진 화면**: 바깥 창은 움직이지 않고 안의 본문만 스크롤합니다. 스크롤 영역이 창 전체 폭이라 양옆 여백에서도 스크롤됩니다. 모든 메뉴의 탭은 위에 고정됩니다. 환경설정은 일반, 화면 배치, 화면 모양, 엔진 중 한 묶음씩 보입니다. 본문 안에서 또 스크롤되던 작은 칸은 없앴습니다. 홈과 대화 화면은 그대로입니다. 자동 검사가 `routes.ts`의 모든 경로를 다섯 가지 폭에서 열어, 탭이 밀려 올라가거나 본문 안에 스크롤 칸이 생기면 실패합니다.

## [16.0.0] - 2026-12-20

- **Spatial Intelligence Studio 및 3D Blender 5.3.1 파이프라인**: Blender 5.3.1 프로시저럴 PBR `.glb` 7종(`scripts/blender/` -> `frontend/src/assets/spatial/`, 총 588 KiB), `lattice-platform`의 `.glb`/`.gltf` MIME 서빙, `lattice-search`·`lattice-retrieval`의 결정적 3D `graph_layout` 및 `snapshot_id`/`community_index`, `lattice-knowledge`의 트리거 없는 추가형 공간 테이블(`spatial_bookmarks`, `spatial_export_jobs`, 결정적 `graph_revision`)과 `.latticebrain` 백업/복원 연동, `lattice-render::spatial::glb` 순수 Rust glTF 2.0 바이너리 인코더, `lattice-host::gateway::spatial`의 12개 `/api/spatial/*` 엔드포인트 및 SHA-256 TOFU 고정·강제 샌드박스 Blender 5.3.1 `.blend` 내보내기, `lattice-chat::pipeline::spatial`의 실시간 `event: retrieval_edges` SSE 추적을 추가했습니다.
- **웹 스튜디오 전 화면 UI/UX 전면 개편 및 백엔드-프런트엔드 100% 패리티**: `SpatialShell`, 다크/라이트 공간 토큰(WCAG 대비 >= 4.5:1), Three.js PBR/PMREM 3D 탐색기(`frontend/src/features/brain3d/`), 10개 전체 화면을 전면 개편하고 OpenAPI 계약(`spatial.json`, `models_fit.json`, `chat.json`, `knowledge_search.json`), SSE 내보내기 스트림 및 폴링 폴백, 북마크 수정/삭제, 내보내기 승인/거절, Vitest 100% 커버리지(문장·분기·함수·줄), 초기 JS gzip 150 KiB 이내를 달성했습니다.
- **Muse Glimmer 1.5 (30B, Apache 2.0) 및 DFlash-2 투기 디코딩**: `lattice-model-manifest`에 `muse-glimmer`·`dflash`·`clip.vision.projector_type` GGUF 헤더 파싱을 추가하고, `lattice-backends`에 고정 리비전·SHA-256 검증 `llamacpp:meta-models/Muse-Glimmer-1.5-30B-GGUF`, `SpeculativeChoice::DFlash2`(`--spec-type draft-dflash2`), `CompanionBudget`, 읽기 전용 `POST /models/fit`, `MmprojCompatCache` 1회 자동 텍스트 폴백, Python 워커 없이 `NativeRuntime`과 직접 연동되는 `ChatWorker` 라우팅, 모델 언로드 및 호스트 종료 시 `llama-server` 프로세스 완전 회수를 구현했습니다.
- **28개 크레이트 역할 및 변경 영향도 가이드**: 모든 Rust 크레이트의 계층, 소유 책임, 직접/전이 파급 반경(Blast Radius) 및 검증 대상을 정리한 [`docs/ko/CRATE_MAP.md`](CRATE_MAP.md)와 [`docs/CRATE_MAP.md`](../CRATE_MAP.md)를 추가했습니다.

## [15.9.0] - 2026-12-14

Rust 워크스페이스는 책임을 명시한 28개 크레이트로 구성됩니다. `lattice-engine`은 네이티브 모델 실행, `lattice-backends`는 모델 수명 주기와 라우팅, `lattice-harness`는 정책에 따른 실행 조정을 담당합니다. Studio, CLI, 데스크톱과 확장은 Rust 호스트를 사용하며 Python은 선택적인 MLX 연산 워커로 유지됩니다. 모델은 명시적으로 설치하고 SHA-256을 검증해야 하며 조회 중에는 다운로드하지 않습니다.

이번 릴리스는 모든 소스 언어를 점검하고 미사용 프런트엔드 내보내기와 이전 CSS, 워커 래퍼, 편집기 쓰기 헬퍼, 사용하지 않는 벤더 번들과 Cargo 의존성을 제거합니다. 등록된 브라우저 핸들러, 운영자 벤치마크, 복구 경로와 네이티브 엔진 API는 유지합니다. 이 정리로 기존 Brain 데이터의 새 마이그레이션은 필요하지 않습니다. 업그레이드 전에 호스트를 종료하고 전체 데이터 디렉터리를 백업하며 롤백을 위해 이전 설치 파일과 백업을 보관하세요.

## [15.8.0] - 2026-12-13

- 워크스페이스 폴백 JSON 미러를 SQLite 쓰기 트랜잭션 안에서 갱신하여 동시 쓰기 순서를 보장하고 미러 실패 시 롤백합니다. 감사 풀 테스트는 Windows의 열린 파일 삭제 규칙을 확인합니다.

사용자, 세션, 초대, 권한, 훅, 에이전트, MCP, SSO, VPC 및 퍼널 상태는 비공개 `local_state.sqlite`의 버전별 행에 저장됩니다. 기존 JSON은 최초 읽기에서 가져오고 쓰기 시 호환용 복사본을 유지합니다. 세션 토큰은 해시 처리 후 저장합니다. 이 데이터베이스에는 인증 정보가 있어 공유용 Brain 내보내기에 포함하지 않습니다. 복구하려면 호스트를 종료한 뒤 데이터 디렉터리 전체를 백업하고 함께 복원하세요.

멀티 에이전트 실행 시 목표와 함께 참조 문구를 입력합니다. 실행 모델에 이 문구가 전달됩니다. 검증자가 인용한 빌더 답변의 모든 주장을 로컬 근거 엔진이 확인해야 출처 배지가 표시됩니다. 참조 문구의 진위는 사용자가 확인해야 합니다. 근거가 없거나 숫자가 다르면 검토가 필요합니다.

승인 카드에서 입력 단가를 지정하면 계획 텍스트의 예상 비용과 도구 단계 수가 표시됩니다. 실행 상세에서 같은 실행의 trace.v2 파일을 선택하면 현재 체크포인트와 상태, 시도 횟수 및 영수증 수를 비교합니다. 재생 중 도구를 실행하지 않습니다. 설정에서 네트워크 접근 범위를 확인하고 워크스페이스별 전송 모드를 선택할 수 있습니다. 클라우드를 허용한 대화에서는 전송 전에 문맥을 미리 볼 수 있습니다.

한국어 인쇄물에는 [PP-OCRv5 인식 모델](https://huggingface.co/monkt/paddleocr-onnx/tree/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/korean)을 사용합니다. 호스트에 포함된 모델과 사전의 SHA-256을 확인하고 로컬에서 실행합니다. 가로쓰기 PNG와 JPEG 업로드 및 페이지당 JPEG가 하나인 스캔 PDF를 최대 8페이지까지 처리합니다. 페이지별 최대 64줄이며 복잡한 레이아웃이나 인식 신뢰도가 낮은 페이지는 직접 확인하세요.

선택 영역 설명 명령은 파일 이름과 선택한 코드를 인증된 `/agents/api/code/outline`에 보냅니다. Rust 문법 분석기가 반환한 행 범위에 맞춰 대화 모델에 인라인 인용을 요청합니다. 모델이 제시한 행 번호를 원문과 대조하세요.

처음 열 때 SQLite 트랜잭션에서 기존 상태를 `workspace_fields`와 `workspace_entries`로 분리합니다. `workspace_os_state` 뷰에서 기존 읽기와 쓰기를 지원합니다. 이전 행은 `workspace_os_legacy`에 남습니다. 업그레이드 전에 백업하고 이전 버전으로 돌아갈 때 해당 백업을 복원하세요.

Chrome에서 확장 ID를 확인한 뒤 macOS 또는 Linux에서 `ltcai pair-browser EXTENSION_ID`를 실행하세요. 이 명령은 해당 ID만 허용하는 Native Messaging 호스트를 등록합니다. 저장된 포트가 없으면 확장은 시작할 때마다 `~/.ltcai/host.json`에서 루프백 포트와 설치 토큰을 읽습니다. **연결 설정 저장**을 눌러 접근을 허용하세요. 자동 검색 토큰은 브라우저 저장소에 복사하지 않습니다. 수동으로 저장한 포트가 우선합니다.

Studio에서 `/host/diagnostics/export`를 통해 JSON 진단 보고서를 내려받습니다. 플랫폼 정보, 캐시 통계, 민감 정보를 가린 최근 로그가 포함되므로 공유 전에 확인하세요. Rust 호스트는 로그를 순환 저장합니다. HNSW 그래프마다 별도 잠금을 사용하므로 증분 갱신 중에도 다른 데이터베이스를 조회할 수 있습니다. 캐시에서 제거한 그래프도 진행 중인 조회가 끝날 때까지 유지됩니다.

## [15.7.0] - 2026-12-13

- 추론 예산과 취소 신호를 공유합니다. HWP와 HWPX 합성 문서로 추출 한도와 표 변경 후 재개를 검사합니다. Studio에서 잘림과 OCR 대기 상태, 규칙 시험 실패 원인을 확인하고 가정 분석을 근거 시트와 함께 내보낼 수 있습니다. PostgreSQL 구성은 관리자 동의 후 새 파일로만 작성합니다.

- 릴리스와 CD에서 검사한 병합 트리와 전체 CI 시도를 검증합니다. npm 네이티브 호스트는 서명된 목록과 버전별 캐시를 사용합니다. Cargo 메타데이터로 Linux 테스트 범위를 검사하고 워커와 게이트웨이 변경에도 사이드카 테스트를 실행하며 Dependabot 자동 병합 정책을 하나로 통합했습니다.
- 다중 에이전트 실행은 생성할 때 검증한 호출자와 작업 공간에 묶입니다. 목록, 상세, 중지, 이벤트 스트림은 멤버십을 다시 확인하고, 권한 없는 호출자에게는 존재하지 않는 실행과 같은 응답을 보내며, 멤버십이 제거되면 실시간 스트림을 `access_revoked`로 끝냅니다. 정리 과정에서 진행 중인 실행은 보존하므로 새 실행이 64개를 넘어도 중지할 수 있습니다. 역할마다 `live`, `mock`, `unavailable`, `error`를 표시합니다. `role_outputs`는 `mode=mock`에서만 받고, 모의 출력은 도구 영수증을 만들거나 실행을 승인할 수 없습니다. 검증 역할은 실제 역할이 만든 근거를 인용해야 하고, 모든 주장에 출처가, 모든 도구 사용에 영수증이, 모든 충돌에 해결 근거가 있어야 합니다. 그렇지 않으면 `needs_review`가 되며 명시적 반증은 `rejected`로 남습니다. 클라우드 API 키는 OS 키체인에 저장하고 다시 읽어 확인한 뒤 설정을 전환합니다. 파일 저장은 `allow_file_fallback`과 소유자 전용 `0600` 파일이 필요합니다. 저장 요청은 직렬화하고, 공급자나 엔드포인트가 바뀌면 이전 키를 승계하지 않습니다. 키체인 삭제에 실패하면 재시도 대상으로 남기고 비밀값 없이 `key_storage`로 알립니다.

## [15.6.0] - 2026-12-12

- 50,000자 문서 파싱 상한을 해제하고 순수 Rust 한국어 `.hwpx`·`.hwp`(5.0) 수집을 추가했습니다: `rust/lattice-ingest-core/src/parse/`에 `native_parse_full`과 `native_parse_bytes_full`(`FULL_CONTENT_CHARS = 4,000,000`, `64 MiB` 입력 한도, `truncated` 메타데이터, PDF 전체 페이지 추출)을 추가하고 동결된 레거시 동등성 픽스처용 `native_parse`는 그대로 유지했습니다. 제한된 ZIP/OWPML `.hwpx`(`parse/hwpx.rs`, 문단 및 구조화 `HwpxTable`)와 OLE2/CFB `.hwp` 5.0(`parse/hwp.rs`, `BodyText/Section*` raw-deflate UTF-16LE) 파서를 구현하고, `DOCUMENT_EXTENSIONS`를 37개 형식으로 확장하며 `DEFAULT_MAX_FILE_BYTES`를 `4 MB`에서 `32 MB`로 상향(`filters.rs`)했고, `rust/lattice-ingest/src/local_files_api/{upload_parse.rs,enrich.rs}`에 `.hwpx`/`.hwp` MIME·매직 바이트 감지와 `native_parse_full`을 연결했습니다.

- 웹 스튜디오 클라우드 API 키 관리, 가르친 업무 전체 저작, 대화형 What-If 모델링을 추가하고 비활성 UI 카드를 정리했습니다: `rust/lattice-chat/src/{routes.rs,cloud/keyref.rs}`에 OS 키체인(`KeychainSecretStore`) 및 `0600` 원자적 폴백·URL/모드 검증·비밀 미노출 감사를 갖춘 `POST /api/cloud/config`·`DELETE /api/cloud/config`를 추가하고 OpenAPI 스펙과 `frontend/src/api/openapi.ts`를 동기화했습니다. `NetworkBoundaryPanel.tsx`에 `CloudProviderConfigForm.tsx`를, **작업 → 레시피 → 가르친 업무**에 `TaughtTaskStudio.tsx`(명세 생성·소유자 교정 규칙 초안·시험 실행·`skill.*` 활성화·롤백)를, **작업 → 워크플로우**에 지연 로드되는 `WhatIfPanel.tsx`(고정소수점 비용 모델 분기점/순위 계산 및 시나리오 저장)를 추가했으며, 시스템 화면의 비활성 Postgres "확장 모드"와 "프라이빗 VPC" 카드를 제거하면서도 프론트엔드 테스트 커버리지 100.00%와 150 KiB 번들 예산을 유지했습니다.

- 업무 명세 규칙 일반화·간접 프롬프트 주입 방어·실시간 멀티 에이전트·신경망 RAG 평가를 고도화했습니다: `rust/lattice-core/src/task_spec/draft.rs`에서 제로폭 문자 제거·전각 ASCII 정규화·확장 한/영 지시 무시 및 역할 탈취 탐지(`flag_embedded_instructions`)와 숫자 단위·ISO 날짜·경칭 제거·소유자 인용 단서 규칙 일반화(`draft_rule_from_correction`)를 강화했습니다. `rust/lattice-platform-tools/src/toolsurface/agents/multi_agent.rs`가 워커와 로드된 모델이 가용할 때 `WorkerClient::llm`과 공유 블랙보드로 실시간 추론을 수행하고 미가용 시 또는 `mode: "deterministic"`/`role_outputs` 지정 시 결정론적 모드로 폴백하도록 연결했으며, `rust/lattice-retrieval-eval/src/rag_eval_dataset.rs`에 실제 비-해시 신경망 임베딩 평가 함수(`evaluate_versioned_dataset_retrieval_with_embeddings`, `is_hash_embedding: false`)를 추가했습니다.

- 패키징·Tauri 데스크톱 포트 복원력·안전 경계 문서화를 강화했습니다: `npm install -g ltcai`용 SHA-256 검증 바이너리 설치기(`scripts/postinstall.mjs`, 소스 체크아웃 및 `LTCAI_SKIP_POSTINSTALL=1` 시 자동 생략)와 개선된 `bin/ltcai.js` 안내를 추가했습니다. `src-tauri`(`tauri.conf.json`, `capabilities/default.json`, `src/topology.rs`)에서 프로덕션 빌드가 `127.0.0.1:4825`를 우선 사용하되 충돌 시 와일드카드 없는 10개 명시 CSP·권한 오리진(`4825..=4834`) 내에서 자동 폴백하도록 전환했습니다. `scripts/check_no_comments.mjs`가 일반 주석과 린터 억제 지시문은 계속 차단하면서 Rust `// SAFETY:` 불변 주석과 `///`·`//!` 문서 주석을 허용하도록 갱신하고 `rust/lattice-sandbox`·`rust/lattice-ipc-proto`에 안전 주석을 추가했으며, `vscode-extension/README.md`와 `docs/ko/VSCODE_EXTENSION.md` 빠른 시작 가이드를 최신화했습니다.

## [15.5.0] - 2026-12-06

- 고정 `llama.cpp`(`llama_server_pin.json`)와 옵트인 `lattice-engine-sys` FFI 바인딩을 `1.1.1`(빌드 `12977`, 커밋 `1579b0254`)으로 업그레이드하고, 멀티모달 **Qwen4 35B A3B**(`unsloth/Qwen4-35B-A3B-GGUF` / `mlx-community/Qwen4-35B-A3B-oQ4e-mtp`)를 `model_catalog.json`과 `models_catalog::probe`에 48 GB+ 플래그십 MoE 추천으로 편입했습니다(32 GB `Qwen3.8 27B` / `Gemma 4 26B A4B` 및 `Qwen3.6 35B A3B` 호환 유지). 분할 GGUF 보조 샤드 필터, Qwen4 Engram SSD 지연 오프로드(`--load-mode mmap --lazy-mode on --override-tensor per_layer_token_embd=CPU`), GGUF 헤더 검증 동반 `--lora` 자동 감지(`general.type=adapter` / `adapter.type=lora`)를 추가했으며, M5 32 GiB(`UD-IQ4_XS` + `mmproj-BF16.gguf` + `qwen4-35b-a3b-multilingual-fix.gguf`)에서 한국어 장문 한자 `0/2,184`자, VLM 시각 추론 정확, 웜 TTFT 중앙값 `266.9 ms`(콜드 대비 −88.2%), 프리필 `630.2 tok/s`, 디코드 중앙값 `34.62 tok/s`, 최대 `phys_footprint` `3.16 GB`를 실측했습니다.

- GitHub Actions 실행 `47618161450`으로 Linux(`ubuntu-latest`, `linux_pss`) 및 Windows(`windows-latest`, `windows_private_commit`) Phase 0 D5 할당자 벤치마크를 완료해 영·한 성능 문서(`docs/PERFORMANCE.md`, `docs/ko/PERFORMANCE.md`)에 반영했습니다. Linux에서는 `mimalloc`이 `system`(`glibc`)·`jemalloc` 대비 피크 PSS −29.8%(`1,897.29 -> 1,331.80 MiB`), 60초 안정화 PSS −34.1%(`1,642.22 -> 1,082.15 MiB`), BM25 QPS +45.5%(`12.47 -> 18.14`)로 가장 우수했고, Windows에서는 `system` 힙이 해제 직후 피크 커밋의 99.0%를 즉시 반환(`1,243.72 -> 12.90 MiB`)한 반면 `mimalloc`은 `1,044.08 MiB`를 유지(BM25 QPS +64.8%)해 macOS·Windows 기본값은 `system`, Linux 최우선 옵트인 선택은 `mimalloc`으로 확정했습니다.

- Apple M5 Metal GPU 실기기 게이트 실측을 완료해 영·한 성능 문서(`docs/PERFORMANCE.md`, `docs/ko/PERFORMANCE.md`)에 반영했습니다. WP1.4 MLX 워커 다회차 프롬프트 캐시(`Llama-3.2-3B-Instruct-4bit` `mlx_lm` 웜 TTFT p50 `282.4 ms -> 116.3 ms` **−58.8%**·재사용률 94.1%, 하이브리드 VLM `Qwen3.8-27B-4bit` `mlx_vlm` APC −11.4%·재사용률 15.4% 한계 별도 기록)와 WP1.2 실모델 반복 루프율(`0/323` = `0.000%`, `< 0.5%`) 게이트를 통과했으며, Phase 0 D3 카탈로그 대조 및 D4 KV 양자화 행렬(`Qwen3.6-35B-A3B-Q4_K_M` GGUF 36,864 문맥 `q8_0`/`q4_0` 회귀 0건, `Llama-3.2-3B-Instruct-4bit` MLX `q8` 0/33 변동·최대 메모리 증가로 `f16` 기본값 근거 확보 및 `q4` RAG `12/27 -> 9/27` 회귀 확인), 25과제 적응형 하네스 행렬(`Qwen3.5-9B-Q4_K_M` `20/25 -> 21/25`·배치 재사용률 78.76%, `Qwen3.5-0.8B-Q4_K_M` `5/25 -> 10/25` +20.0pp), 12주기 §9.13 혼합 부하 메모리 실측(OOM `0`회, `115.16–161.66 MiB` 상한 유지, `87.0–95.7 qps`, 고정 예약 상수 `0`개)을 기록했습니다.

- `lattice-engine::sidecar`에 `NativeLlamaSession`을 연결(`EngineState::with_native_session`, `serve_stream_with_native`, 증분 KV 접미사 디코드용 `Tokenize`·`DecodeSample` 명령, `ForkSeq`/`RewindSeq`/`DeleteSeq`/`SaveSeqState`/`RestoreSeqState`의 네이티브 슬롯 매핑, `lattice-engine` 바이너리의 `LATTICEAI_ENGINE_MODEL` 로드)하고 `lattice-engine-sys`에 `LlamaModel::token_to_piece` 및 `Send`/`Sync` 경계를 추가했습니다. 실제 `Qwen3.5-0.8B-Q4_K_M.gguf`에서 사이드카 듀플렉스 복제·상태 복원 일치와 고정 빌드 9270 `llama-completion`(온도 0, 시드 42) 대비 6토큰 그리디 출력 완전 일치를 검증했습니다(WP2.1).

- 상류 `llama.cpp` 고정 빌드 9270 C API(`llama_model_load_from_file`, `llama_init_from_model`, `llama_tokenize`, `llama_decode`, `llama_get_logits_ith`, `llama_memory_seq_cp`, `llama_memory_seq_rm`, `llama_state_seq_save_file`, `llama_state_seq_load_file`)에 대한 옵트인 `bindgen` FFI 바인딩(`--features native-llama`)을 제공하는 L0 크레이트 `lattice-engine-sys`(WP2.1)를 추가했습니다. 모든 `unsafe`를 `lattice-engine-sys` 내부 RAII `Drop` 래퍼에 가두고 `lattice-engine::ffi_backend`(`NativeLlamaEngine`·`NativeLlamaSession`)에 연결해 실제 `Qwen3.5-0.8B-Q4_K_M.gguf` CPU 로드·토큰화·디코드·시퀀스 복제·상태 저장/복원 동일 토큰 출력을 검증했습니다. 또한 macOS M5 Phase 0 D5 할당자 벤치마크(`system`·`mimalloc`·`jemalloc`, 문서 5,000건 수집 + 60초 안정화 + 5주기 혼합 부하)를 완료해 `system`(`libmalloc`, 해제 직후 `898.69 MiB -> 9.88 MiB` 반환, 혼합 부하 주기당 증가 `0 B`, 반면 `mimalloc` `979.64 MiB`·`jemalloc` `1,272.13 MiB` 유지)을 macOS 기본값으로 확정했습니다.

- `CapabilityStore` 프로필·템플릿 도출 정지열(`template::derive_stop_strings`)·드리프트 감지를 런타임 관문과 하네스에 연결(WP1.2/WP2.4)하고, `cargo xtask harness-boundary`에 9.12절 정적 메모리 규칙 `R9`(`unbounded-channel`)을 추가했습니다. `install_runtime_gateway_with_data_dir`가 `ModelRuntime::model_metadata`와 `CapabilityStore::get_by_model`(`measured_decode_tps`, `plan_hash`, `recommended_sampling` 폴백, 호출자 미지정 시 템플릿 정지열)을 합쳐 관문에 주입하며, `HarnessRuntime`이 `capability_store()`를 유지하고 `capability_probe::check_drift` 기반 `check_model_drift(...)`를 제공합니다. `xtask harness-boundary`는 이제 모든 크레이트의 비시험 코드에서 `mpsc::unbounded_channel(`을 차단합니다.

- 모델별 매니페스트 메타데이터를 `InferenceGateway`에 동적 연결(WP1.2/WP2.4)하고 5.7절 `KvSessionStore` 워크스페이스 정리를 배선했습니다. `InferenceGateway::with_metadata_provider`가 라우팅된 `ModelId`별 `GatewayMetadata`를 실시간 조회하며, `ModelRuntime`은 모델 로드 시 `lattice-model-manifest`로 `LoadedModelMetadata`(`model_digest`, `generation_config.json` 권장 샘플링, `chat_template`)를 기록하고 언로드 시 비웁니다. `install_runtime_gateway`가 `recommended_sampling`과 `ReasoningPlanner::detect_from_template`을 제품 관문에 연결하고, `WorkspaceState::with_workspace_archived_hook`(`OneDoorState`에서 `KvSessionStore::purge_workspace` 주입, `HarnessRuntime::kv_store()` 노출)이 워크스페이스 아카이브 시 해당 KV 세션 디스크 슬롯을 정리합니다.

- WP2.2 L3/L4 메모리 압력 백그라운드 일시정지와 9.12절 압력 모의 시험 게이트를 배선했습니다. `lattice-resource::MemoryLedger`에 `background_paused()`(`level >= L3Severe`)와 `with_ladder_config(...)`를 추가해 `L3Severe`·`L4Critical`에서 `Priority::Background` 예약을 일시정지하면서 `Priority::Interactive` 요청은 싼 캐시 우선 회수로 계속 허용하도록 했고, `lattice-jobs::Scheduler`에 `with_ledger(...)`(`lattice-host`가 `HarnessRuntime::ledger()` 주입)를 추가해 심각한 메모리 압력 시 실패 백오프 없이 백그라운드 드레인·자동 재개 틱을 건너뛰도록 연결했으며, `rust/lattice-resource/tests/pressure_simulation.rs`에서 L0→L1→L3→L4→L0 전체 압력 사다리 회수 순서·한/영 안내 문구·히스테리시스 체류·복귀를 검증합니다.

- `lattice-harness::gateway::InferenceGateway`에 WP2.4·WP3.3 제어기를 배선했습니다. `GatewayMetadata`에 `thinking_delimiters`와 `constraint_strategy`를 추가해 `InferenceGateway::infer`가 `ReasoningControl::Budget`을 `ReasoningPlanner::execute_budget_forced`로 강제(`InferenceEvent`에 `DecisionCode::ThinkBudgetForced`와 `think_tokens` 기록)하고 `ConstraintStrategy::PromptAndRepair` 폴백을 적용하도록 했으며, `EngineArbiter::select` 기반 `select_engine_candidate`와 `ComputeController` 기반 `infer_with_compute`(공유 컴파일 접두사 `best_of_n` / `self_consistency`, 실패 시 `ComputeVerdict::NeedsReview` 닫힘)를 추가했습니다.

- `mlx_vlm` 자동 접두사 캐시(`latticeai/mlx_prefix_cache.py` `VlmPrefixCaches`, 모델 토큰당 KV 바이트와 프롬프트 캐시 예산으로 `apc_block_count` 계산, `MlxRuntime._vlm_pieces`·`relieve`·`unload`·`cache_stats` 연결)를 추가하고, `lattice-perf`(`perf_bench`, 스키마, `mlx_tests.rs`)에 MLX 워커 다회차 재사용률 측정 경로(`--worker-url`, `worker_metrics`)를 추가했습니다(WP1.4).

- GGUF·safetensors·`config.json` 헤더 파서를 `lattice-backends`에서 의존성이 가벼운 새 L0 크레이트 `lattice-model-manifest`(`lattice-harness-api`, `serde`, `serde_json`, `sha2`)로 옮기고 퍼징 대상으로 만들었습니다(WP1.6, 계획 5.3절). `KvDtype::to_llama_cache_type`은 `lattice-backends`의 `impl From<KvDtype> for KvCacheType`이 되어, 새 크레이트가 llama.cpp 인자 컴파일러를 거꾸로 참조하지 않습니다. `safetensors::inspect_header_prefix`와 `safetensors::inspect_config`는 바이트에서 헤더나 설정을 파싱합니다. `rust/fuzz`는 `gguf_header`·`safetensors_header`·`model_config` 대상을 담은 별도 `cargo-fuzz` 워크스페이스입니다. 대상은 층 수 1,024개 상한을 단언하고 가장 큰 문맥에서 KV 크기 계산을 돌리며, 새 `Rust (model header fuzzing)` CI 작업이 nightly와 AddressSanitizer로 대상마다 60초씩 돌립니다. 안정 툴체인의 `tests/mutation.rs`는 시드마다 모든 잘린 입력과 시드 변이 18,000개를 0.1초 안에 다시 돌립니다. 로컬에서 대상마다 120초씩 돌린 결과 각각 약 1,100만~1,300만 입력을 실행했고 충돌은 없었습니다. `ba84d608` 기준 `cargo xtask move-proof`는 의도한 변경 9건을 빼고 옮긴 함수가 모두 일치합니다.

- 모델이 기기에 맞지 않을 때 실행 가능한 오류를 돌려주고, 적합 계획기가 쓰는 하드웨어 사실을 실측하도록 했습니다(WP1.6). `ActionableError`에 선택 필드 `explanation`(`key`·`en`·`ko`를 담은 `LocalizedText`)을 추가했고, 적합 계획기의 거부는 `code: model_too_large`, `action: change_request`, `capability: model_fit`, 설명, 이 기기에 맞는 카탈로그 모델 최대 3개를 담은 HTTP 422가 됩니다. 빈 기기에는 맞지만 지금 남은 메모리에는 맞지 않는 모델은 macOS 메모리 압박이 정상이면 로드하고, 아니면 앱을 닫으라는 설명과 함께 HTTP 503 `insufficient_memory`(`action: free_memory`, 재시도 가능)로 거부합니다. MLX 로드도 이제 워커가 불러오기 전에 safetensors 헤더로 같은 계획기(`FitEngine::Mlx`: 모든 층 GPU, F16 캐시, 슬롯 하나)를 거치며, 맞으면 `fit_plan`과 `explanation`을 돌려줍니다. `lattice-sys`는 Linux(`/sys/class/drm`)와 Windows(디스플레이 어댑터 레지스트리)에서 GPU별 전용 VRAM을, macOS에서 전원 연결 여부(IOKit 전원 소스)를 읽고, 캐시 우회 저장 장치 읽기를 측정합니다(`measure_uncached_read`: `F_NOCACHE`·`O_DIRECT`·`FILE_FLAG_NO_BUFFERING`로 256 MiB 순차 + 4 MiB 무작위 블록 64개). `lattice-backends`는 CPU 풀에서 STREAM triad를 프로세스당 한 번, 저장 장치 읽기를 장치마다 한 번 잽니다(`runtime::hw_measure`). 라이브러리 화면은 거부 사유를 화면 언어로 대안 모델과 함께 보여 주고, 맞는 실행의 실행 계획을 보여 줍니다. SSE 클라이언트는 이제 `complete` 프레임을 스트림 종료로 처리하고 스트림 안 오류의 숫자 `status`를 읽으므로, 거부된 로드가 다운로드 표시를 계속 돌리지 않습니다. `model_too_large` 문구도 더 이상 다운로드 크기만 말하지 않습니다.

- llama.cpp의 투기적 디코딩을 실측하고(Phase 0 D7) 그 결과로 실행 기본값을 정했습니다(WP1.3). `perf_bench`에 `spec-code` 작업(Rust·Python·TypeScript 파일을 그대로 다시 쓰는 코드 편집 세 개), 단계별 `draft_tokens`·`draft_accepted`·`prompt_sha256`·`output_sha256` 필드, `draft_acceptance` 요약, `--draft-sha256`을 반드시 함께 받는 `--draft-model`, `--thinking on|off`, `--session-nonce`를 추가했습니다. 벤치 플래그 허용 목록은 이제 `--spec-type`과 정수 `--spec-*` 한도를 받지만, 검증하지 않은 초안 경로는 받지 않습니다. 새 `scripts/compare_speculative.py`는 엔진·모델·하드웨어·조건·투기 디코딩 외 인자가 다른 보고서를 거부하고, 속도 향상·수락률과 프롬프트가 같은 단계의 출력 동일성을 보고합니다. M5에서 Qwen3.5-9B Q4_K_M, 빌드 9270으로 잰 결과 `ngram-simple`은 코드 편집 디코드를 3.96배 빠르게 했고 채팅·에이전트·RAG 속도는 그대로였으며 72개 단계 모두 기준선과 출력이 같았습니다. `ngram-mod`는 코드 5.86배, 채팅 4.61배였지만 프롬프트가 같은 63개 단계 중 2개에서 출력이 갈렸습니다. Qwen3.5-0.8B 초안 모델은 채팅을 0.43배(n_max 16) 또는 0.89배(n_max 4)로 늦추고 메모리를 약 2.7 GB 더 썼습니다. 적합 계획기는 이제 밀집 모델의 채팅·에이전트 작업에 `ngram-simple`을 켜고, MTP 텐서가 있는 GGUF를 슬롯 하나로 쓸 때는 `draft-mtp`를 유지하며, 일괄 작업과 MoE 모델에는 초안 방식을 켜지 않습니다. 옆에 있는 `eagle3-*.gguf`를 일반 초안 모델로 넘기던 경로도 없앴습니다. 빌드 9270의 `draft-eagle3`에는 구현이 없어 실제로 그렇게 실행될 뻔했습니다. 새 `LATTICEAI_LLAMACPP_SPECULATIVE` 스위치(`off`, `ngram-simple`, `ngram-mod`, `mtp`)는 계획보다 우선하며, `off`는 `LATTICEAI_LLAMACPP_DRAFT_MODEL`도 끕니다. 초안 모델의 초안 한도는 16에서 실측한 4로 낮췄습니다.

- 1릴리스 동안 유지하던 크레이트 간 재수출 호환층을 제거했습니다(WP3.4). 다음 순수 shim 모듈을 삭제했습니다. `lattice-core`의 `messages`·`redact`·`llm_http`·`pytext`·`chat_layout`·`worker`·`db`·`paths`·`embedding_contract`, `lattice-harness`의 `slots`·`policy`·`engines`·`ipc`, `lattice-agent`의 `content`, `lattice-chat-core`의 `cloud::budget`, `lattice-retrieval-engine`의 `concepts`·`bm25::tokenizer`, `lattice-platform-core`의 검토 대기열·마스킹·감사 shim입니다. 루트 glob 재수출 `lattice_retrieval::*`·`lattice_ingest::*`·`lattice_chat::*`·`lattice_host::supervisor::*`와 `lattice_host::gateway::{proxy,harness}` glob도 없앴습니다. `src-tauri`를 포함한 모든 호출자는 이제 소유 크레이트(`lattice_base`, `lattice_store`, `lattice_inference`, `lattice_retrieval_engine`, `lattice_ingest_core`, `lattice_chat_core`, `lattice_supervisor`, `lattice_harness_support`, `lattice_platform_state`)를 직접 임포트합니다. 이 과정에서 드러난 쓰지 않는 매니페스트 의존성도 정리했습니다. `lattice-backends`·`lattice-sandbox`·`lattice-chat-core`·`lattice-harness-support`는 더 이상 `lattice-core`에 의존하지 않고, `lattice-harness`는 `lattice-ipc-proto`·`lattice-resource`를, `lattice-platform`은 `lattice-ipc`·`tower-http`를 뺐습니다. 시험에서만 쓰던 여러 의존성은 개발 의존성으로 옮겼습니다. `lattice-harness-support`·`lattice-graph-integrity`·`lattice-supervisor`·`lattice-extract`가 `[lints] workspace = true`를 상속하도록 했고, 그때 드러난 clippy 지적을 고쳤습니다(`catalog_tools`와 `registry::build`는 이제 문맥을 빌려 받습니다). `cargo xtask layers`에 재수출 게이트(`rust/xtask/src/reexports.rs`)를 추가했습니다. 이 게이트는 `lattice_harness_api::API_VERSION` 계약 상수와 `lattice_harness_api as api`를 제외한 공개 크레이트 간 `pub use lattice_*`를 모두 실패로 처리합니다. 오래된 시험 경로 두 곳도 고쳤습니다. 감독자 워커 픽스처 이름과, `lattice-gateway-core`로 옮긴 허용 목록 소스 경로입니다. 줄 수 기준 임계 경로는 **69,998줄**(22.9%, 50개 크레이트, 계층 경고 0건)입니다.

- `lattice-hnsw` 런타임 그래프에 양자화 벡터 저장소(`VectorPrecision::F32 | F16 | I8`, `LATTICEAI_HNSW_PRECISION` 선택, 기본 `f32`)와 페이지 정렬 `LATHNSW2` v2 스냅샷 내보내기(`NativeHnswGraph::save_v2_snapshot`)를 연결(WP2.6)하고, 정상 상태 토큰 전달(토큰당 1회 이하)·`PromptCompiler::compile_with_report`·`Bm25SidecarIndex::score`·`NativeHnswGraph::query`의 할당 횟수와 바이트를 단언하는 계수 할당자 기반 할당 예산 시험(`rust/lattice-bench/tests/allocation_budget.rs`, 9.12절)을 추가했습니다.

- `lattice-retrieval-engine::bm25`에 WP3.5 메모리 표현 최적화를 배선했습니다. `Bm25SidecarIndex`의 게시 목록·문서 빈도·문서별 용어 목록을 중복 `String` 키에서 인터닝한 `u32` `Symbol` ID(`SymbolTable` + 직접 슬라이스 색인)로 전환하고, `edge_adj: HashMap<String, Vec<usize>>`를 평탄 CSR 인접 배열(`edge_nodes`, `edge_csr_offsets`, `edge_csr_indices`)로 교체했습니다. 또한 `CompactLexicalIndex`에 SHA-256 무결성 검증을 포함한 v2 이진 직렬화(`LATBM252`)를 추가하고, `build_multi_hop_synthesis`와 `hybrid_bm25_vector_graph_search`의 중간 `serde_json::Value`/`OrderedMap` 트리를 타입 있는 `Serialize` DTO(`MultiHopSynthesis`, `HybridSearchHit`, `HybridSearchResponse`)로 전환해 JSON 골든 테스트로 검증했습니다.

- `lattice-host`의 L0–L2 전용 하네스 지원 모듈(`catalog_tools`, `memory`, `native`, `registry`, `role_tools`, `summary`, `verifier`, 1,636줄)을 `RegistryHost` 트레이트로 분리해 병렬 L3 크레이트 `lattice-harness-support`로 추출(`lattice_host::gateway::harness::*` 재수출 유지)했습니다. 줄 수 기준 임계 경로가 71,581줄에서 **69,972줄**(23.0%, 50개 크레이트 `cargo xtask layers` 경고 0건)로 70,000줄 미만으로 내려갔습니다.

- `lattice-core`의 규칙·LLM 개념/트리플 추출 엔진(`extract/`, 1,723줄)을 병렬 L1 크레이트 `lattice-extract`로 분리(공용 DTO 4종 `ConceptSpec`·`TripleSpec`·`SemanticSpec`·`ExtractReply`는 `lattice-base::extract_types`로 이동 후 `lattice-core::graph_write::types`에서 재수출 유지)했습니다. 줄 수 기준 임계 경로가 72,682줄에서 **71,581줄**(23.5%, 49개 크레이트 `cargo xtask layers` 경고 0건)로 줄었습니다.

- `lattice-host`의 워커 감독자 핵심부(`backoff`, `command`, `health`, `lazy`, `monitor`, `port`, `process`, `status`, `worker_env`)와 순수 리버스 프록시 도우미(`proxy`, 약 3.1K줄)를 병렬 L3 크레이트 `lattice-supervisor`로 분리(`lattice_host::supervisor::*`·`lattice_host::gateway::proxy::*` 재수출 유지)했습니다. 줄 수 기준 임계 경로가 75,788줄에서 **72,682줄**(23.9%, 48개 크레이트 `cargo xtask layers` 경고 0건)로 줄었습니다.

- `CpuGovernor` CPU 집약 실행 풀과 `ExecSpawn::spawn_cpu`(WP2.2 §9.5)를 배선했습니다. `CpuGovernor::process()`, 동적 퍼밋 게이트(`acquire_cpu_permit`이 대화형 디코드 중 CPU 집약 동시 작업을 `1`로 제한하고 `DecodeGuard` 해제 시 대기 작업을 즉시 깨움), 백그라운드 QoS RAII 가드, `TaskRegistry::spawn_cpu` / `spawn_cpu_scoped`(`ExecContext` 취소 시 대기 중인 CPU 작업을 즉시 중단), `ExecSpawn::spawn_cpu`를 추가했습니다. `lattice-host`의 `#[tokio::main]`을 `CpuGovernor::process().plan()` 기반 Tokio 런타임 빌더(`worker_threads = min(P코어, 8)`, `max_blocking_threads = 64`, `UserInitiated` QoS)로 교체하고 `HarnessRuntime`이 공용 `CpuGovernor::process()`를 공유하도록 연결했으며, `lattice-rag`의 ONNX 임베딩·재순위·캡션·생성·비전 및 tree-sitter 코드 그래프 인덱싱 호출을 `lattice_resource::tasks::spawn_cpu`로 전환했습니다.

- `lattice-core`의 지식 그래프 무결성 검사·안전 복구 엔진(`integrity/`, 1,460줄)을 병렬 L1 크레이트 `lattice-graph-integrity`로 분리(`backup_database`는 `lattice-store`로 이동 후 재수출 유지)했습니다. 줄 수 기준 임계 경로가 77,228줄에서 **75,772줄**(24.9%, 47개 크레이트 `cargo xtask layers` 경고 0건)로 내려가 WP2.5 목표(약 76K)를 달성했습니다.

- `lattice-retrieval`(12.2K줄)의 `memory_api/`와 `command_center_api/`(5.6K줄)를 병렬 L3 크레이트 `lattice-api-memory`로 분리하고 `lattice-host`가 직접 마운트하도록 전환했습니다. 줄 수 기준 임계 경로가 80,181줄에서 **77,228줄**(25.4%, 46개 크레이트 `cargo xtask layers` 경고 0건)로 줄었습니다.

- `lattice-chat`의 검색 엔진 무의존 모듈(`inference/`, `worker.rs`, `boundary.rs`, `contracts.rs`, `sse.rs`, `stream.rs`, `redact.rs`, `pyvalue.rs` 및 `cloud/{adapter,budget,cli_backend,expansion,provider}.rs`, 약 5.3K줄)을 L2 크레이트 `lattice-chat-core`로 분리(`lattice-retrieval-engine`과 병렬 컴파일, `lattice_chat::*` 재수출 유지)했습니다. `lattice-chat`이 임계 경로에서 빠지며 전체 줄 수 기준 임계 경로가 82,415줄에서 **80,181줄**(26.4%, 45개 크레이트 `cargo xtask layers` 경고 0건)로 줄었습니다.

- `lattice-platform`(20.6K줄)의 `toolsurface/`(`agent_registry`, `agents`, `computer_use`, `generated_catalogs`, `marketplace`, `mcp`, `plugins`, `tools`, 11.1K줄)를 병렬 L3 크레이트 `lattice-platform-tools`로 분리하고 `GovernanceState`·`WorkflowDesignerState`의 `WorkflowToolExecutor` 포트로 `governance/`와 결합을 끊었습니다. 에이전트·플랫폼 사슬이 약 74.5K줄로 내려가 임계 경로에서 빠지며 전체 줄 수 기준 임계 경로가 84,038줄에서 **82,415줄**(27.1%, 44개 크레이트 `cargo xtask layers` 경고 0건)로 줄었습니다.

- `lattice-host`의 독립 게이트웨이 기반 모듈(`runtime_api`, `exec_layer`, `allowlist`, `params`, `pointer`, `identity`, `settings`, 약 2,530줄)을 L3 크레이트 `lattice-gateway-core`로 분리하고 기존 `lattice_host::gateway::` 경로에서 재수출했습니다. 줄 수 기준 임계 경로가 86,568줄에서 **84,038줄**(27.6%, 43개 크레이트 `cargo xtask layers` 경고 0건)로 줄었습니다.

- 네이티브 HNSW 벡터 색인(`native_hnsw`: 평탄 블록 행, 0층 이웃, 비트셋 방문 집합, 양자화 `VectorArena`, 스트리밍 v1·페이지 정렬 v2 스냅샷, 약 2,800줄)을 `lattice-retrieval-engine`에서 독립 L0 크레이트 `lattice-hnsw`로 분리(`lattice-base`·`lattice-core`와 병렬 컴파일)하고 `lattice-retrieval-engine::native_hnsw`에서 재수출했습니다. 줄 수 기준 임계 경로가 87,719줄에서 **86,568줄**(28.5%, 42개 크레이트 `cargo xtask layers` 경고 0건)로 줄었습니다.

- `ToolsState`에 `TemporalRanker` 포트를 추가(`lattice-host`가 `gateway/product.rs`에서 `lattice-retrieval-engine::temporal` 기반 `EngineTemporalRanker`를 주입)해 `lattice-platform` → `lattice-retrieval-engine` 의존성을 제거했습니다. `lattice-platform`이 검색 엔진 사슬에서 빠지며 줄 수 기준 임계 경로가 93,670줄에서 **87,719줄**(28.9%, `cargo xtask layers` 41개 크레이트 경고 0건)로 줄었습니다.

- `lattice-retrieval`(25.2K줄)의 공용 L2 상태(`BrainState`, `wsos`, `kg`, `graph_native`, `service`, `desk`, `pytime`, `pyutil`)를 `lattice-retrieval-state`(`lattice-retrieval-engine`과 병렬 컴파일)로, `brain_api`·`chronicle_api`·`garden_api`·`evidence_api`를 L3 크레이트 `lattice-api-brain`으로 분리했습니다. `lattice-retrieval`이 임계 경로에서 완전히 빠지며 줄 수 기준 임계 경로가 98,386줄에서 **93,670줄**(30.8%, `cargo xtask layers` 41개 크레이트 경고 0건)로 줄었습니다.

- RAG 평가 게이트(`rag_eval*`, 2,892줄)를 `Dev` 크레이트 `lattice-retrieval-eval`로, 성능 벤치마크 하네스(`perf/`, `examples/perf_bench.rs`, 3,262줄)를 `Dev` 크레이트 `lattice-perf`로 분리했습니다. `lattice-retrieval`과 `lattice-host`의 제품 빌드에서 평가·벤치마크 코드가 빠져 줄 수 기준 임계 경로가 104,550줄에서 **98,386줄**(32.4%, `cargo xtask layers` 39개 크레이트 경고 0건)로 줄었습니다.

- `org_policy.rs`를 `lattice-audit`로, `DeviceIdentity`와 저장소·백업 상태 탐지기(`sqlite_capabilities`, `postgres_capabilities`, `backup_health_payload`, 제한 ZIP 매니페스트 읽기)를 `lattice-platform-state`로 이동(기존 경로 재수출 유지)해 마지막 L3→L3 컴파일 의존성(`lattice-platform-core` → `lattice-platform-knowledge`)을 제거했습니다. `cargo xtask layers`가 이제 워크스페이스 37개 크레이트 전체에서 **경고 0건**으로 통과합니다.

- `review_queue/http.rs`와 `workspace/skills.rs`를 `lattice-platform-state`로 순수 이동(`cargo xtask move-proof` 1,011개 함수 변경 0건)하고 `lattice-platform`이 `lattice-platform-state`, `lattice-audit`, `lattice-auth::http_reply`에 직접 의존하도록 정리해 L3→L3 `lattice-platform` → `lattice-platform-core` 컴파일 의존성을 제거했습니다. `lattice-host`는 에이전트 독립 도메인을 `lattice-platform-core`와 `lattice-platform-knowledge`에서 직접 가져옵니다. `cargo xtask layers`에서 `lattice-platform`이 경고 없는 차단 모드로 전환되어(전체 경고 2→1건) `lattice-platform`이 임계 경로에서 빠졌습니다.

- 이제 모든 HTTP 요청이 자기 `ExecContext` 안에서 실행됩니다. `lattice-host::gateway::exec_layer`의 계층이 대체 경로를 포함한 제품 라우터 전체를 감싸고, 라우팅 전에 문맥을 만듭니다. 주체는 새 `AuthState::identity_of`로 검증된 세션에서 정합니다. 이 함수는 세션 토큰이 있을 때만 사용자 저장소를 읽으며, 헤더 값을 주체로 쓰지 않습니다. 헤더를 그대로 믿던 `ExtractedExecContext` 시제품은 제품 경로에서 쓰이지 않았으므로 지웠습니다. 응답에는 `x-lattice-run-id`가 붙습니다. 마지막 프레임 전에 버려진 응답은 범위를 취소하고, 채팅 차례는 `ExecContext::new_under`로 그 범위 아래에서 관문 문맥을 만듭니다. 그래서 클라이언트 연결이 끊기면 별도 태스크(`chat.answer`, `chat.model_turn`)의 생성도 멈춥니다. 상태 확인, 메트릭 수집, 정적 셸 자산은 예외(`EXEMPT_ROUTES`)이며, 시험이 이 목록이 덮을 수 있는 문서화된 OpenAPI 경로를 고정합니다. `build_router`는 봉인된 `HarnessRouter`를 돌려주고, 새 하네스 경계 규칙 R8 `unscoped-http-server`가 관문과 내부 지연 워커 전달기 밖의 `axum::serve`를 차단합니다. `CancelHandle`도 이제 기다릴 수 있습니다. `cancelled()`는 핸들이나 상위 핸들이 취소되면 깨어납니다. `ExecContext::scoped`와 `lattice-resource::ExecSpawn::spawn`은 문맥과 함께 멈추는 작업을 실행합니다. `/host/metrics`는 `lattice_http_exec_contexts_total{scope}`와 `lattice_http_exec_contexts_live`를 내보냅니다.

- 하네스·자원 크레이트 밖의 모든 백그라운드 태스크와 스레드는 이제 `lattice-resource::tasks::{spawn, spawn_thread}`로 시작합니다(에이전트, 엔진 로그, 채팅, 호스트, 수집, IPC, 작업, 플랫폼, 워크스페이스, 샌드박스 코드의 호출 39곳). 각 작업에 이름이 붙고, 스레드 이름은 `lattice-<이름>`이며, `/host/metrics`가 `lattice_tasks_live{name}`과 `lattice_tasks_started_total{name}`을 내보냅니다. 훅 실행기는 파이프 스레드를 시작하지 못하면 패닉 대신 오류를 보고합니다. `cargo xtask harness-boundary`는 R4 규칙을 모든 크레이트에서 차단하며, `#[cfg(test)] mod 이름;`으로 선언된 파일과 `#[cfg(test)] pub(crate) mod` 블록을 건너뛰어 잘못 잡던 두 건을 없앴습니다.

- 네이티브 런타임에서 이미지를 담은 MLX 요청도 추론 관문을 거칩니다. 이미지는 사용자 차례의 `ContentPart::Image`로 실리고, 런타임은 MLX 호출 동안에만 임시 PNG 파일을 만들었다가 지웁니다(기록 워커로 시험: 임시 파일 이름 외에는 요청 바이트와 답이 같고, 남는 파일이 없음). 로컬 CLI로 로그인한 클라우드 제공자(`cli_oauth`)도 `ModelBackend` 래퍼로 관문을 거쳐 답하며, 출력과 오류 문구는 그대로입니다. 새 `lattice-harness-api::coverage::GatewayCoverage`가 런타임과 채팅의 모델 호출을 `gateway`와 `direct`로 집계하고, `/host/metrics`가 이를 `lattice_inference_calls_total{surface, path}`로 내보냅니다. `cargo xtask harness-boundary`는 이제 R1 모델 엔드포인트, R2 엔진 프로세스, R6 맨 경로 등록 규칙을 모든 크레이트에서 차단합니다.

- 에이전트 도구, 채팅 클라우드 어댑터, MCP 클라이언트, 작업 스케줄러, 호스트 감독자, CLI, 모델 내려받기의 외부 HTTP 클라이언트를 하나의 생성기 `lattice-inference::http_client::HttpClientSpec`으로 만듭니다. 호출 위치마다 기존 리디렉션·프록시·시간 제한 설정을 그대로 유지합니다. 클라우드 어댑터와 에이전트 직접 전송은 클라이언트를 만들 수 없을 때 패닉 대신 오류를 반환합니다. `cargo xtask harness-boundary`가 다른 방식의 HTTP 클라이언트 생성을 차단하므로(R5 규칙) 추적 경고가 51건에서 43건으로 줄었습니다.

- 추론 관문이 컴파일한 메시지와 옵션의 소유권을 백엔드 요청에 넘깁니다. 로컬 Criterion 벤치는 제품 관문의 단일 응답·스트리밍 호출 시간을 측정하고 개별 호출의 p99를 보고합니다.

- 추론 관문은 안정된 메시지를 한 번 읽어 세션 해시와 접두사 해시를 계산합니다. 메시지만 필요한 호출은 지문 계산을 생략합니다. 두 경로 모두 기존 메시지 순서와 추적 해시를 유지합니다.

- 호스트가 `lattice-platform-knowledge`의 지식 라우트를 직접 등록합니다. 공유·워크스페이스 구성원 권한·검토 대기열은 `lattice-platform-state`의 워크스페이스 저장소 하나를 사용합니다. 기존 Rust 공개 경로와 기본 보안 상태 보고서를 유지하며 데이터베이스와 아카이브를 변환할 필요가 없습니다.

- 워커 시임 클라이언트(`worker`), 제공자 채팅 전송(`llm_http`), 임베딩 색인 계약을 `lattice-core`에서 새 L0 크레이트 `lattice-inference`로 옮겼습니다. `cargo xtask harness-boundary`가 이미 모델 엔드포인트와 HTTP 클라이언트의 자리로 지정한 크레이트입니다. `lattice-core`는 셋 모두 다시 내보내며, `sha256_bytes`, `sha256_text`, `hex_lower`는 `lattice_base::runtime`으로 옮겼습니다. `lattice-agent`가 더 이상 `lattice-core`에 의존하지 않으므로 에이전트가 그래프 커널과 병렬로 컴파일됩니다. 줄 수 기준 임계 경로는 110,407줄에서 105,136줄로 줄었고, harness-boundary 추적 경고는 52건에서 51건이 되었습니다.
- SQLite 연결 계층(`db`: 연결 도우미, 읽기·쓰기 풀, `CoreError`, 테이블 소유권)을 `lattice-core`에서 새 L0 크레이트 `lattice-store`로, 마스킹과 채팅 배치 모듈을 `lattice-base`로 옮겼습니다. `lattice-core`는 셋 모두 예전 경로로 다시 내보냅니다. `lattice-agent`의 재개 가능한 워크플로 저장소, 루프 기록, 다중 에이전트 메모는 이제 `lattice-store`와 `lattice-base`를 직접 호출하며, 에이전트가 `lattice-core`를 쓰는 곳은 워커 시임 클라이언트만 남았습니다. `cargo xtask move-proof --map`은 다시 내보낸 항목을 전체 경로로 지정하는 경우도 받습니다.
- `lattice-platform-core`가 더 이상 검색 엔진에 의존하지 않습니다. 아카이브 복원은 주입된 `on_database_restored` 훅을 호출하고 호스트가 이를 네이티브 HNSW 캐시 무효화에 연결하므로, 복원한 벡터는 여전히 바로 검색됩니다. 줄 수 기준 임계 경로는 128,963줄에서 110,407줄(base, core, agent, platform, host)로 줄었습니다.
- HNSW 층 탐색이 방문한 노드를 무작위 시드 `HashSet` 대신 비트셋에 표시합니다. 질의 벤치는 실행마다 같은 값을 내며 5,000벡터 기준 명령어 수가 1,548,424개에서 554,747개로 줄었고 결과는 같습니다.
- 에이전트와 무관한 플랫폼 도메인을 `lattice-platform-core`로 분리했습니다. 워크스페이스, 관리, 모델 설정, 지식 이동, SPA 셸, HTTP 응답 도우미, 검토 대기열 핵심부가 여기에 있습니다. `lattice-platform`은 도구 표면과 에이전트 커널을 호출하는 거버넌스 처리기를 유지하고 핵심 모듈을 예전 경로로 다시 내보냅니다. 백업 코드가 에이전트에 의존하지 않도록 중단 후 재개 가능한 워크플로 데이터베이스 파일 이름을 `lattice_base::paths`로 옮겼습니다. `cargo xtask move-proof`가 함수 본문 2,120개를 변경 없이 대조했고, 줄 수 기준 임계 경로는 143,269줄에서 128,963줄로 줄었습니다. `cargo xtask layers`는 새 `lattice-platform`에서 `lattice-platform-core`로 가는 간선을 경고 한 건으로 추적합니다.

- 검색 엔진을 `lattice-retrieval-engine`으로 분리했습니다. BM25F, 네이티브 HNSW, 벡터, 하이브리드, 시간 순위, 재순위, 근거 검증, 문맥 조립, 대화 기록, 문서 생성 문맥이 여기에 있습니다. `lattice-retrieval`은 HTTP 표면과 RAG 평가 게이트를 유지하고 모든 엔진 모듈을 다시 내보내므로 기존 `lattice_retrieval::` 경로를 그대로 쓸 수 있습니다. `lattice-platform`, `lattice-chat`, `lattice-rag`, `lattice-bench`는 이제 엔진에만 의존합니다. `cargo xtask move-proof`가 옮긴 함수 본문 2,038개를 변경 없이 대조했고, `cargo xtask layers` 경고는 0건이며(`lattice-retrieval`과 `lattice-rag`는 L3), 줄 수 기준 임계 경로는 157,057줄에서 143,269줄로 줄었습니다.

- Callgrind에서 행동 파싱과 SSE 프레임 처리의 계측 경계를 수정했습니다. 수집 크레이트 분리 전 빌드에서 arm64 Linux 작업 여섯 개의 기준을 측정했으며 허용 오차는 기존 1%를 사용합니다.

- 문서 파싱, 청크 분할, 폴더 감시, 증분 그래프 동기화를 `lattice-ingest-core`로 옮겼습니다. 기존 `lattice_ingest` 경로를 계속 쓸 수 있습니다. RAG는 `lattice-code-grammar`에서 코드 구문 트리를 분할하므로 수집 라우트와 문서 파서 없이 빌드할 수 있습니다.

- 하네스 커널: `lattice-harness-api::exec`에 `ExecContext`(신원, 워크스페이스 범위, 우선순위, 원자적 토큰·도구 예산, 부모에서 자식으로의 취소), `InferenceRequest`, `InferenceEvent`, 자원 예약을 추가했습니다. `lattice-harness::gateway::InferenceGateway`는 호출을 받아들이고, 라우팅하고, `PromptCompiler`로 안정 접두사 해시와 함께 프롬프트를 컴파일하고, 샘플링 값(재정의, 측정값, 모델 메타데이터, 작업 기본값)을 정하고, `OutputGuard`가 반복 루프를 감지하면 한 번 다시 시도한 뒤 이벤트를 기록합니다. `CapabilityStore`는 이전 에이전트·백엔드 프로브 파일을 이관합니다. 하네스는 기본으로 켜지며 `LATTICEAI_LEGACY_INFERENCE=1` 또는 `LATTICEAI_HARNESS=0`으로 끌 수 있습니다. 하네스가 켜져 있으면 네이티브 런타임의 비스트리밍과 스트리밍 생성(`/agent/llm`, `/worker/llm/stream`, 문서 추출)이 모두 `lattice-backends::runtime::delegate`를 통해 관문을 거치며, 요청 바이트·응답 텍스트·오류 상태가 그대로 유지되고(기록 서버로 처음부터 끝까지 시험), `TokenSink::should_continue`로 소비자 중단을 전파하며, 이미 보낸 텍스트를 재시도하지 않고 스트림 도중 반복 루프를 멈춥니다. `GatewayCompletionTransport`와 `OpenAiCompatBackend`로 에이전트 직접 전송도 관문을 거칠 수 있습니다. 채팅도 관문을 거칩니다. 하네스가 켜져 있으면 `lattice-host`가 설치하는 `lattice-chat::ChatInference`(`lattice-harness::gateway_factory::GatewayFactory` 기반)가 로컬 엔진 채팅 스트림, 근거 기반 RAG와 문서 답변, OpenAI 호환 클라우드 어댑터를 호출자 신원과 워크스페이스를 담은 `ExecContext`로 열고, 직접 경로와 같은 SSE 프레임을 내보내며(기록 서버로 시험), 읽는 쪽이 끊으면 턴을 취소하고, 최근 채팅 `InferenceEvent` 256개를 보관합니다. `cargo xtask harness-boundary`에는 하네스를 껐을 때만 쓰는 대체 경로를 추적하는 R7 `direct-llm-transport` 규칙이 더해졌습니다. 채팅과 에이전트 요청은 이제 손실 없이 `InferenceRequest`로 바뀝니다. 골든 시험이 각 예제를 `InferenceGateway`에 통과시켜 OpenAI 호환·MLX·에이전트 직접 전송 본문을 바이트 단위로 비교하며, `lattice-backends::runtime::gateway_wire`와 `lattice-agent::seam::gateway_wire`가 관문 요청을 그 본문으로 되돌립니다. 계약에는 엔진 기본 `top_p`를 나타낼 방법이 없어, 되돌릴 때 다른 샘플링 옵션 없이 `top_p = 1.0`이면 지정하지 않은 것으로 봅니다.
- llama.cpp: 고정 빌드(`rust/lattice-backends/data/llama_server_pin.json`, `scripts/build_llama_server.py`)를 실행 전에 매니페스트와 SHA-256으로 검증합니다. `ArgsCompiler`가 계획을 바이너리의 `--help`가 알려 주는 옵션으로 바꿉니다. 실행마다 빈 루프백 포트, 환경 변수로 전달하는 실행별 API 키, `/health` 준비 확인을 사용하며 고정 포트와 고정 대기는 없앴습니다. LM Studio와 Lattice가 띄운 Ollama는 계획된 문맥 길이를 받습니다.
- MLX 워커: 모델 파일을 보고 `mlx_lm`과 `mlx_vlm` 중 하나를 고르고, 모델별 프롬프트 캐시를 재사용하며, 전체 샘플러를 적용하고, wired·캐시 메모리 한도를 지키고, 커널 메모리 압력이 오르면 캐시를 비우고, 지표를 보고합니다.
- 모델 적합: `ModelManifest`가 가중치를 읽지 않고 GGUF·safetensors 헤더를 읽으며, `FitPlanner` v1이 이제 `llama-server` 실행 계획(`plan_llama_launch`)과 Hugging Face GGUF 선택(`preferred_gguf_for_budget`, `select_files_for_budget`)에 연결되었습니다. 검증된 GGUF 아티팩트에서 측정된 하드웨어 예산에 맞춰 문맥, KV 형식, CPU 오프로드 전문가 층, 적합한 최고 품질 양자화를 고르고 실행 보고서에 `fit_plan`과 한국어·영어 `explanation`을 첨부하며, 예산에 맞지 않는 대형 모델은 `llama-server`를 띄우기 전에 HTTP 422 `model_too_large`와 카탈로그 추천 모델로 거부합니다. `HostFacts::current`도 `lattice-sys`에서 가용 RAM을 직접 채웁니다.
- `lattice-sys`가 메모리, CPU, GPU 작업 세트, 저장 장치, 전원, 부하를 운영체제 API로 읽습니다. `/local/sysinfo`는 더 이상 `top`이나 `vm_stat`을 실행하지 않습니다.
- 크레이트: `lattice-base`, `lattice-ipc-proto`, `lattice-content`, `lattice-governance-core`, `lattice-audit`, `lattice-resource`를 분리하고 기존 경로에서 재수출해 위로 향하던 의존 6개를 없앴습니다. `lattice-ingest`, `lattice-sandbox`, `lattice-rag`가 각자 선언하던 tree-sitter 문법 버전과 확장자-언어 등록부는 이제 `lattice-code-grammar` 한 곳이 소유하며, `CodeLanguage`와 `GrammarLanguage`는 기존 경로에서 계속 가져올 수 있습니다. `lattice-engine`은 `LATTICEAI_NATIVE_ENGINE=1` 뒤에서 네이티브 엔진 사이드카 프로토콜, 시퀀스 관리자, 샘플러 체인, 투기 디코딩 검증기, 전문가 캐시를 제공하며 아직 llama.cpp를 링크하지 않습니다. `cargo xtask layers`와 `cargo xtask harness-boundary`가 계층과 하네스 규칙을 검사하고, 릴리스 빌드는 ThinLTO를 씁니다.
- 메모리: `lattice-resource`가 메모리 예산 계획, 원장, 압력 사다리, CPU 거버너를 제공하며 엔진 슬롯, BM25 사이드카 캐시, SQLite 저장소 풀(연결 수 × `cache_size`)이 `MemoryConsumer`로 등록되고, `ModelRuntime`이 대화형 생성·스트리밍 동안 `CpuGovernor` 디코드 가드를 유지합니다. 게이트웨이가 서비스하는 동안 메모리 감시기가 5초마다 실제로 잰 프로세스 메모리(macOS 물리 점유량, Linux PSS, Windows 개인 커밋)와 운영체제 압력으로 원장을 정산하며, 심각 단계는 잰 점유량이 더 줄지 않을 때만 위급 단계로 올라갑니다. `GET /harness/status`는 직접 회수하지 않고 마지막 스냅샷을 `memory`로, 함께 `pressure_notice`와 `cpu_plan`을 보고합니다. `lattice-bench`의 할당자 예제(`allocator_system`, `allocator_mimalloc`, `allocator_jemalloc`)는 D5 결정을 위해 같은 수집·BM25 작업을 할당자별로 잽니다. 네이티브 HNSW 그래프는 이제 벡터와 0층 이웃을 고정 폭 평탄 블록에 두고, 스냅샷을 페이로드 버퍼 없이 SQLite 블롭으로 스트리밍하며(384차원 20,000개: 노드당 부가 메모리 948 → 450바이트, 스냅샷 저장 67.8MB → 64KiB, 적재 35.7MB → 67KiB, 스냅샷 바이트 불변), 원장에 `native_hnsw_cache`로 등록되어 경고 압력에서 가장 큰 그래프부터 내보냅니다. 검색에는 CSR 이웃 목록을 갖춘 양자화 벡터 아레나, 스트리밍 및 페이지 정렬 v2 HNSW 스냅샷 형식, 차분 부호화 게시 목록이 추가되었습니다. SQLite 풀은 역할별로 연결을 설정하고(`KnowledgeGraphWrite`는 `synchronous=FULL`, 32 MiB 캐시, 256 MiB mmap 유지, `KnowledgeGraphRead`는 16 MiB 캐시) 압력 시 유휴 메모리를 회수하며, 남아 있던 무한 채널은 유한 채널로 바꿨습니다.
- 채팅 프롬프트 배치: 시스템 프롬프트는 이제 고정되어 있고(`lattice-core::chat_layout`), 이전 대화는 사용자·어시스턴트 메시지로 보내며, 검색한 출처와 질문은 마지막 사용자 차례에 넣습니다. 그래서 로컬 엔진이 이전 차례의 KV 접두사를 다시 쓸 수 있습니다. 기록은 16개 메시지까지 두고 8개씩 잘라 내므로 접두사는 매 차례가 아니라 네 차례에 한 번 바뀝니다. 워커 스트림 본문은 `layout: "turn_context"`와 `messages`를 받고, OpenAI·Anthropic·Gemini 어댑터는 기록을 각 API의 메시지 형식으로 보냅니다. `LATTICEAI_LEGACY_CHAT_LAYOUT=1`이면 한 릴리스 동안 이전 배치로 돌아갑니다. `perf_bench`에는 제품 코드로 두 배치를 만드는 `chat-legacy`, `chat-turn` 작업이 추가되었고 `--cache-ram`, `--ctx-checkpoints`, `--checkpoint-every-n-tokens` 엔진 인자를 받습니다. Qwen3.5-9B에서 차례 배치는 웜 TTFT 중앙값을 약 4분의 1 줄였습니다(`docs/ko/PERFORMANCE.md` 참고).
- 에이전트 실행 배치: 실행 단계마다 실행 규칙을 고정 시스템 메시지로, 언어 힌트·워크스페이스·계획·요청을 첫 사용자 차례로, 이전 단계를 어시스턴트 행동과 그 뒤의 사용자 관찰로 보냅니다. 단계마다 바뀌는 것은 마지막 사용자 메시지("Execute the next step."과 작성한 파일, 비평 교정)뿐이라 로컬 엔진이 이전 단계의 KV 접두사를 다시 쓸 수 있습니다. 프롬프트가 `LATTICEAI_AGENT_CONTEXT_CHARS`(기본 24,000자, 가벼운 프로필은 그 3분의 1)의 75%에 닿으면 오래된 단계를 최소 절반 이상 세션 차례 끝의 단계별 한 줄 요약으로 접어 40%를 목표로 줄입니다. 접두사를 다시 만드는 때는 이때뿐이며 `LoopTrace`가 `history_checkpoint` 결정으로 기록합니다. 파싱 오류와 메모는 모델 자신의 행동으로 재생하지 않습니다. `/agent/llm`과 OpenAI 호환 직접 전송은 `history`를 받고, 관문 변환은 이를 기록 세그먼트로 유지합니다. `LATTICEAI_LEGACY_AGENT_LAYOUT=1`이면 한 릴리스 동안 이전의 미끄러지는 단일 문맥으로 돌아갑니다. `LATTICEAI_AGENT_REPLAY_SENT_TURNS=1`이면 체크포인트 사이에서 각 행동을 요청할 때 보낸 사용자 지시문을 그대로 보존하고, 짧고 복구가 필요 없었던 응답은 원문으로 재생합니다. 복구했거나 긴 응답에는 축약된 실행 기록을 사용합니다. 벤치는 같은 로컬 엔진·워크스페이스 경로·고정 자료에서 과제마다 프로필 캐시를 초기화한 뒤 두 배치를 비교합니다.
- 수정: 네이티브 워커 스트림(`/worker/llm/stream`)은 읽는 쪽이 128프레임 뒤처져도 답을 끊지 않고, 클라이언트 연결이 끊겼을 때만 멈춥니다. 클라우드 하이브리드 채팅 스트림은 읽는 쪽이 돌기 전에 조각이 256개 넘게 도착해도 텍스트를 버리지 않습니다.
- 측정: `perf_bench` 예제가 `perf-report.schema.json`에 맞는 보고서를 쓰고, `lattice-bench`가 명령어 수 기준선을 보관합니다. 관리형 `llama-server` 보고서는 이제 엔진 실행 파일 SHA-256(계획 해시에 포함), 시작 로그 이름, 품질 사례별 프롬프트 SHA-256을 기록하고, 시작 진단용 `--verbosity 4`를 허용합니다. `scripts/compare_gguf_kv.py`는 두 보고서의 엔진·모델·하드웨어·조건이 같고, 시작 로그상 엔진이 요청한 K·V 형식을 실제로 할당했으며, 모든 사례가 같은 프롬프트와 검색 근거를 받았을 때만 f16 KV 실행과 다른 KV 정밀도를 비교합니다. 바뀐 답과 떨어진 품질 관문을 나열하고, 회귀나 실패한 바늘 사례가 있으면 0이 아닌 값으로 끝납니다. `scripts/compare_mlx_kv.py`는 완료된 `benchmark_mlx_kv.py` 보고서 두 개에 같은 비교를 적용합니다. 완료 푸터가 없거나, 사례가 빠지거나 중복되거나, 측정한 캐시 층이 요청한 정밀도와 다르거나 사례마다 바뀌는 보고서는 거부하고, 두 실행의 MLX 최고 할당량을 함께 보고합니다.

## [15.4.0] - 2026-12-03 — Teach by Example

- 예시로 업무 가르치기: `lattice-core::task_spec`이 버전이 붙은 업무 명세(초안 → 시험 → 활성 → 은퇴, 소유자만 편집, 모델이 제안한 규칙 거부)를 저장하고, 시험 사례를 통과한 리비전만 활성화하며, 모든 실행에 리비전을 고정하고, 이전 활성 리비전으로 되돌립니다. 필드 판정기는 값을 원문 문장과 대조하고, 근거 없는 담당자는 ‘미정’으로 보고하며, 금액을 교차 확인하고, 문서 속 지시를 거부하며, 실패한 필드만 한 번 다시 시도합니다. `/api/brain/task-specs/*` 9개 경로를 OpenAPI 계약과 함께 제공하고, 정정은 `knowledge_corrections`에 기록하며, 활성 규칙은 `data_dir/task_skills` 아래 `skill.*` 패키지로 투영되어 에이전트 카탈로그·하네스 레지스트리·MCP에서 쓰입니다(이름이 겹치면 설치 스킬이 항상 우선). 웹 앱에는 롤백이 가능한 **작업 → 레시피 → 가르친 업무**가 추가됩니다.
- 숫자와 ‘만약에’: `lattice-core::numeric`이 천 단위 쉼표, 한글 단위(`천`, `만`, `억`, `조`), 회계식 음수와 부호를 근거 확인용 정확한 고정소수점 십진수로 정규화하고, `ComputedReceipt`가 Rust가 계산한 값을 1급 근거로 만듭니다. `lattice-core::scenario`와 `/api/brain/whatif/*`는 분기점과 순위를 계산하고 단위·통화가 맞지 않으면 유보하며, 시나리오는 사실 그래프와 분리된 `whatif_scenarios`에 저장됩니다. `lattice-render::xlsx`는 다중 시트 통합 문서, 자릿수별 숫자 서식을 쓰는 정확한 `Cell::Fixed` 값, 근거(Evidence) 시트를 추가합니다.
- 하네스: 약한 모델에는 캐스케이드 마지막 단계로 `ToolCallingMode::Guided`(번호 메뉴와 한 줄 인자, 필수 인자를 지어내지 않고 거부)를 쓰며, 표지 없는 평문 답을 최종 답으로 승격하지 않습니다. 측정 계약(`lattice-harness-api::measurement`)은 관찰 수·유효 기간·캐시 키와 함께 신호를 기록하고, 백엔드 프로버는 에이전트 파서로 번호 선택 시험을 채점합니다. `/harness/run`은 워크스페이스와 조회자를 해석해 다른 사용자의 비공개 문서가 검색되지 않게 하며, `skill.*` / `mcp.*` 카탈로그 도구가 하네스 레지스트리에 읽기 전용으로 투영됩니다.
- 내구 워크플로를 다른 모델에 넘길 수 있습니다. `kernel::workflow::handoff`가 완료 단계·열린 질문·근거 노드·승인 영수증을 SHA-256으로 결속한 `lattice.workflow.handoff.v1` 체크포인트를 만들고, `DurableWorkflowStore::accept_handoff`가 변조되었거나 다른 실행이거나 분기된 실행을 거부합니다.
- 기억과 검색: 하네스 기억의 승격과 강화된 대체는 `memory_reviews`에 대기했다가 승인 시에만 적용되며, 회상은 SQL에서 필터링하고 제한된 top-k를 유지합니다. 컬렉션 실행은 `collection_runs`(로컬 전용, 소유자당 128건)에 영속화되어 재시작 후에도 `change { first_run, changed, added, removed }`를 보고합니다. 구조 오버레이 노드는 `private` 가시성을 상속합니다.
- 수집: PDF 파싱이 중첩 폼 XObject를 순회하고 이미지 영역과 깨진 글리프를 세어 페이지와 문서를 텍스트·스캔·혼합·빈 페이지로 분류합니다. 스캔 페이지는 `LocalFilesState::with_ocr_provider`로 주입한 공급자에게 OCR을 요청합니다(OCR 엔진은 포함되지 않음). 폴더 작업은 계획과 페이지 커서를 체크포인트로 남기며, `job_resume`이 중단된 작업을 마지막 완료 경로 다음부터 이어 갑니다.
- 런타임: llama.cpp나 vLLM의 마지막 모델을 내리면 호스트가 띄운 서버 프로세스도 종료합니다(`process_released`). `ltcai`는 Apple Silicon에서 `LATTICEAI_ENABLE_MLX=1`일 때만 Python MLX 워커를 설치하고, 그 밖에서는 Python 프로세스 없이 실행됩니다. MLX 워커는 토큰을 증분 스트리밍하고, `mlx_vlm`에 시스템 프롬프트를 전달하며, temperature와 정지열을 적용하고, Metal 호출을 직렬화합니다. `.latticebrain` 백업은 이제 내구 워크플로·하네스 기억 데이터베이스와 장부 행 수를 담고, 체크섬 검증 후 복원 전 스냅샷을 남기고 복원합니다.
- 문서: 표면 패리티 표에서 은퇴한 Telegram 봇 열을 CLI와 MCP 표면으로 교체했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.4.0.md).

## [15.3.1] - 2026-12-02 — Native Runtime, Living Studio

- 모든 샌드박스 실행이 Rust 하네스를 거칩니다. 새 `lattice-harness-api` `sandbox` 계약(`SandboxIsolation`, `SandboxReport`, `SandboxViolation`, `SandboxExecutor::isolation()`, `ExecResult.isolation` / `diagnostics`)과 `lattice-harness::sandbox::GovernedSandbox`가 파일 시스템·네트워크·프로세스 제한 격리를 강제할 수 없는 실행을 거부하고(`sandbox_denied`) 위반을 분류합니다. `GET /harness/status`가 `sandbox` 준비 상태를 보고합니다.
- Linux `bwrap`이 봉인된 `memfd`를 `--seccomp <fd>`로 전달해 실제 seccomp-bpf 필터(x86_64/aarch64)를 적용합니다. 15.3.0은 seccomp를 선언만 하고 필터를 전달하지 않았습니다. `loopback_only`는 전용 네트워크 네임스페이스를 유지하고, `max_output_bytes`를 넘는 출력은 핸들과 함께 스풀링합니다.
- Windows 자식 프로세스는 일시 중지 상태로 생성하고, 결과를 확인한 `AssignProcessToJobObject`가 성공한 뒤에만 재개합니다. 할당에 실패하면 자식을 종료합니다. 실행마다 별도의 AppContainer 프로필을 쓰며, 읽기·쓰기 루트에만 최소 ACL을 부여하고 실행 후 회수합니다. 네트워크가 거부되면 네트워크 capability를 부여하지 않고, 큰 출력은 스풀링합니다.
- `EmbeddedSlot::load()`는 `load_lock`으로 로드를 직렬화합니다. 가중치를 로드하는 동안에도 `snapshot()` / `acquire()`는 막히지 않고, 취소되면 drop 가드가 `starting`을 되돌리며, 로드 중에 엔진을 끄면 가중치를 버립니다. `EngineTogglesCard`는 토글 실패를 다시 시도할 수 있는 조치 가능한 오류 대화 상자로 보여 줍니다.
- `cargo xtask bump-version`이 JSON 버전 필드를 그 자리에서 고치도록 수정했습니다(이전에는 매니페스트 키를 정렬해 다시 직렬화했습니다). `npm run test:integration`은 네이티브 `lattice-host` 통합 테스트를 실행하도록 수정했습니다(이전에는 15.3.0에서 삭제된 Python 통합 디렉터리를 가리켰습니다).

[릴리스 노트](releases/RELEASE_NOTES_v15.3.1.md).

## [15.3.0] - 2026-12-02 — Native Runtime, Living Studio

- 완전 Rust 네이티브 런타임 마이그레이션을 완료했습니다: `lattice-host`(`gateway::runtime_api`)가 `/health`, `/models`, `/models/load`, `/models/unload/*model_id`, `/engines/prepare-model*`, `/agent/llm`, `/worker/llm/stream`, `/worker/sysinfo`, `/worker/asr`(`whisper-rs` + `symphonia`), `/worker/extract`, `/worker/parse`(`pdfium-render` + `pdfplumber` 동등성 검증 표 복원)를 직접 처리합니다.
- `lattice_brain/`, `scripts/*.py`, 이전 완료된 Python 테스트 및 비-MLX Python 모듈을 모두 삭제하고 `latticeai/`와 `rust/fixtures/worker_allowlist.json`을 유휴 자동 종료 없는 명시적 On/Off 전용 6개 MLX 경로로 축소했습니다.
- `mlx`, `llama_cpp`, `ort`, `whisper`, `pdfium` 5개 엔진의 상주 메모리 점유량과 명시적 On/Off를 제어하는 전역 하네스 `EngineController`(`GET /harness/engines`, `POST /harness/engines/{engine}/{on|off}`)와 `BrainVitalPill.tsx`, `System.tsx`, `HarnessPanel.tsx` 토글 UI를 구현했습니다.
- `rust/lattice-sandbox`에 Linux `bwrap`(`LinuxBwrapExecutor`) 및 Windows Job Object/AppContainer(`WindowsJobExecutor`) 실행기를 추가하고 정적·버전·릴리스 검사를 `rust/xtask`(`cargo xtask`)로 통합했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.3.0.md).

## [15.2.1] - 2026-12-01 — Native Runtime, Living Studio

- `.github/workflows/release.yml`에 `windows-installer` 작업(`windows-latest`, `src-tauri/tauri.windows.conf.json`)을 추가해 macOS DMG, VSIX, PyPI 휠/sdist, npm 패키지와 함께 Windows NSIS(`.exe`) 및 MSI(`.msi`) Tauri 데스크톱 설치 관리자를 자동 빌드·첨부합니다.
- `scripts/stage_release_assets.py`와 `scripts/validate_release_artifacts.py`를 확장해 GitHub 릴리스 게시 및 `publish.yml` 실행 전 Windows NSIS·MSI 설치 관리자의 `.sha256` 사이드카 생성과 `SHA256SUMS-15.2.1.txt` 무결성 검증을 수행합니다.
- `output/release/v15.2.1` 릴리스 증빙을 재생성하고 모든 패키지·Cargo·OpenAPI 매니페스트 및 영문·국문 문서를 `15.2.1`로 동기화했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.2.1.md).

## [15.2.0] - 2026-12-01 — Native Runtime, Living Studio

- `lattice-rag`에 네이티브 ONNX 이미지 캡셔닝(`caption.rs`), 텍스트-이미지 디퓨전 생성(`diffusion.rs`, `generate.rs`), SHA-256 추천 모델 카탈로그(`catalog.rs`), 복원력 있는 미디어 수명주기·메모리 관리(`resilient.rs`)를 추가했습니다. `lattice-host`는 정책·긴급 정지·출력 검증 게이트와 함께 `GET /harness/images/caption/status`, `POST /harness/images/caption`, `GET /harness/images/generate/status`, `POST /harness/images/generate`, `GET /harness/modalities`, `GET /harness/models/recommended`를 제공합니다.
- `lattice-harness-api`에 24개 `ActionCode`와 16개 `RemediationAction`을 정의하는 `ActionableError` 계약(`actionable.rs`)과 백그라운드 설치 작업 라우트(`POST /harness/models/setup`, `GET /harness/models/setup/progress`, `POST /harness/models/setup/cancel`)를 추가했습니다.
- 원시 HTTP 503/500이나 스택 트레이스를 노출하지 않는 통합 한/영 `ActionableErrorDialog`(`UnavailableModelDialog` 래핑, `ActionableErrorHost` 마운트)를 추가해 추천 모델 선택, 실시간 다운로드 진행률·취소, SHA-256 검증, 설치 완료 후 자동 재시도, 비모델 오류 원클릭 복구를 제공합니다.
- 미사용 레거시 `latticeai/services/p_reinforce.py` 모듈을 삭제하고 OpenAPI 스키마(`frontend/openapi.json`, `frontend/src/api/openapi.ts`)를 재생성했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.2.0.md).

## [15.1.0] - 2026-12-01 — Native Runtime, Living Studio

- torch, torchvision, sentence-transformers, transformers를 제품에서 제거하고 `rag` pip extra를 없앴습니다. 텍스트 임베딩과 cross-encoder 재랭킹은 `lattice-host`에서 ONNX Runtime으로 네이티브 실행됩니다(`lattice-rag` `OrtEmbedder` / `OrtReranker`, `lattice-core` `text_models::TextModels`로 주입).
- 모델은 `POST /harness/models/setup`으로 `<data dir>/models`에 한 번 설치되며 질의 시점에는 다운로드하지 않습니다. 네이티브 벡터 인덱스 ID는 `onnx:<name>:<dim>`이고, 다른 모델의 벡터는 오래된 것(`needs_reindex`)으로 보고되며 섞이지 않습니다.
- 모델이 없으면 검색은 BM25/키워드로만 동작하고 `unavailable`을 보고합니다(`rerank_unavailable`, `query_embed_unavailable`). 이미지 캡션은 제거되었습니다.
- 이미지 검색은 네이티브로 동작합니다. `vision` 모델 종류(ONNX 이미지 인코더 `model.onnx` + 텍스트 인코더 `text_model.onnx` + `tokenizer.json`, `image` 크레이트 기반 CLIP/SigLIP 방식 `image` 전처리)를 `POST /harness/models/setup`으로 SHA-256 검증 후 설치합니다. `lattice-host`가 `GET /harness/images/status`와 `POST /harness/images/{index,search,remove}`를 제공합니다(텍스트→이미지, 이미지→이미지, 소유자별 SQLite 인덱스 `<data dir>/image_index.sqlite3`, ID `onnx-vision:<name>:<dim>`). 실행 제공자는 macOS CoreML, Windows DirectML, 그 외 CPU이며 CPU로 폴백합니다. 비전 모델이 없으면 라우트는 `503 vision_model_unavailable`을 반환하고 `image_retrieval` 멀티모달 계약은 `modality_unavailable`을 보고하며, 설치되면 `native.onnx.image_retrieval`로 해석됩니다.
- Python 워커는 더 이상 `POST /worker/embed`, `POST /worker/rerank`, `GET /api/embeddings/status`(이제 `lattice-retrieval`이 네이티브 제공)를 제공하지 않으며, 워커 허용 목록은 12개 라우트입니다.
- 새 설정 `LATTICEAI_HARNESS_EMBEDDING=native|http|off`, `LATTICEAI_ONNX_PROVIDER=auto|cpu`. `LATTICEAI_RERANKER`, `LATTICEAI_RERANKER_MODEL`, `LATTICEAI_EMBEDDING_CUSTOM_TARGET`, 임베딩 제공자 값 `auto|huggingface|mlx|custom`을 제거했습니다. `hash|ollama|openai`는 계속 동작합니다.
- `latticeai/core/embedding_providers/`, `latticeai/core/rerankers.py`, `latticeai/services/embedding_recommendation.py`, `latticeai/runtime/brain_runtime.py`, `latticeai/api/search.py`, `latticeai/services/search_service.py`, `scripts/run_neural_retrieval_eval.py`를 삭제했습니다.

- 모델 백엔드, 검색, 메모리, 제한된 실행, macOS 조작, IPC, 평가를 통합하는 모델 독립형 Rust 하네스를 선택 기능으로 제공합니다.
- 데스크톱을 Tauri 2.13과 대화상자 플러그인 2.9.0으로 올렸습니다. Linux GTK 의존성이 GHSA-wrw7-89jp-8q8g의 영향 버전 대신 glib 0.22.11을 선택하며, macOS와 Windows는 각 플랫폼의 네이티브 데스크톱 스택을 사용합니다.

- Windows 역할 통신은 TCP 수신 포트나 소켓 파일 없이 프로세스 내부 프레임 채널을 사용하며, Unix는 피어 인증을 적용한 비공개 소켓을 유지합니다. Windows 워커와 CLI는 네이티브 생명주기 처리를 사용합니다. Windows의 읽기 전용 CLI는 고정된 시스템 공용 경로에서만 명령을 찾으며 보호 대상 시스템 경로는 쓰기 전에 차단합니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.1.0.md).

## [15.0.2] - 2026-11-30 — Native Runtime, Living Studio

- `src-tauri`의 Tauri 데스크톱 의존성 `serde_with`를 `3.17.0`에서 `3.25.0`으로 업데이트했습니다. ([PR #87](https://github.com/TaeSooPark-PTS/LatticeAI/pull/87))

[릴리스 노트](releases/RELEASE_NOTES_v15.0.2.md).

## [15.0.1] - 2026-11-30 — Native Runtime, Living Studio

- Hugging Face 다운로드는 기본적으로 커밋을 고정하고, 확인 가능한 SHA-256 다이제스트를 검증합니다. 캐시된 모델은 오프라인에서 계속 로드할 수 있습니다.
- 로컬 추론 요청은 리디렉션을 포함해 HTTP와 HTTPS URL만 허용합니다. Python 워커의 Bandit 검사에서 B615와 B310이 해소되었습니다.
- 영어와 한국어로 한 페이지 개발자 안내서를 추가하고 두 README를 간결하게 정리했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.0.1.md).

## [15.0.0] - 2026-11-29 — Native Runtime, Living Studio

- `lattice-render` 크레이트(네이티브 `.docx`/`.xlsx`/`.pptx`/PDF 생성), 네이티브 PDF 추출(`360.68x` 가속) + 4개 Tree-sitter AST, 직접 `llm_http`/`embed_http` 전송, SQLite `cloud_budget_ledger`, Zero-Worker Supervisor 모드를 추가했습니다.
- `lattice-retrieval`을 SIMD `LATHNSW1` 벡터, Leiden 커뮤니티 탐지, 글로벌 GraphRAG(`/api/brain/communities`, `/api/search/global`), 3D 그래프 레이아웃(`dim=3d`, `CommunitiesPanel.tsx`, `?node=` 딥링크, `730`일 연대기, rAF 채팅 병합)으로 업그레이드했습니다.
- SQLite `durable_workflow_runs`, `MultiAgentRunner`(5역할 블랙보드 + 25개 네이티브 도구), 아웃바운드 MCP 클라이언트, 워크플로 SSE 스트림, `/api/realtime/ws` 재생, SQLite `audit_events` SIEM 내보내기, ReactFlow DAG 스튜디오 + `StepInspectorDrawer` + 선형 Myers diff, Python 워커 경량화(`20 → 16` 라우트), `451`경로/`496`오퍼레이션 게이트웨이, 네이티브 `ltcai` CLI, Tauri 2.11 트레이·단축키·딥링크, v15 VS Code·브라우저 확장을 출시했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.0.0.md).

## [14.9.0] - 2026-11-29 — Native Paths, Inspectable Runs

- 벡터 HNSW 검색, 규칙 추출(`lattice-core::extract`), HTML/OOXML 파싱(`lattice-ingest::parse`), 2D 힘 기반 그래프 레이아웃(`graph_layout.rs`)을 네이티브 Rust로 전환해 동등성·속도 게이트를 통과했습니다.
- 내구성 워크플로 실행 검사기(`RunInspector.tsx`, `StepTimeline.tsx`, `lattice.workflow.trace.v2` 트레이스 내보내기, `manual_retries_remaining` 3회 재시도)와 저장된 검색/스마트 컬렉션(`collections_api`, `SavedCollections.tsx`, `SaveSearchButton.tsx`, `CommandPalette.tsx`)을 출시했습니다.
- Brain 돌보기와 설정의 아카이브 가져오기를 기본 `merge`(`replace` 시 드라이런 미리보기·확인 필수)로 보호하고, 토큰 예산 예약·정산(`try_reserve_budget`/`settle_budget`), SSE 스트림, OOXML 상한, 스냅샷 SQLite 검증, 공유 `CloudBudgetMeter`, 폴더 감시 일시중지/재개 타임라인 감사, 정확 `14.9.0` 배포 아티팩트 서명·검증을 적용했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v14.9.0.md).

## [14.8.0] - 2026-11-29 — Safe Restore, Reliable Runs

- 암호화 아카이브 병합은 기존 첨부를 보존하고, 같은 이름의 파일을 검증한 뒤 가져온 파일을 추가합니다.
- 워크플로 조건은 실행 입력과 완료된 단계 출력을 평가합니다. 승인 후에는 해당 단계를 실행하고 앞선 결과를 보존합니다.
- 워크스페이스를 전환하면 진행 중인 대화 요청을 취소하고 늦게 도착한 응답을 폐기합니다.
- Hub 모델은 선택한 리비전과 캐시 파일의 SHA-256 설정을 적용합니다. 관리 다운로드는 완료한 커밋을 기록합니다.
- 아카이브를 가져오면 네이티브 HNSW 캐시를 무효화해 복원된 벡터를 검색할 수 있습니다.
- 활동 화면은 백엔드 주소를 확인한 뒤 서버 전송 이벤트 연결을 엽니다.

[릴리스 노트](releases/RELEASE_NOTES_v14.8.0.md).

## [14.7.0] - 2026-11-28 — Private Scope, Verified Index

### 추가됨
- 워크스페이스 내 소유자 전용 `private` 문서·노트 지원 (`lattice-core`, `lattice-retrieval`, `lattice-ingest`, `lattice-platform` 및 Brain 수집 UI/API).
- `datasets/rag_eval_v1.json` 연속 수집·삭제·개정 HNSW recall@10 벤치마크 (`rust/lattice-retrieval/tests/hnsw_rag_eval_recall.rs`: 기준선 `1.0000`, 5라운드 `0.9991..0.9963`).
- 소형 모델 다중 근거 스캐폴딩 및 커버리지 보정 (`rust/lattice-agent/src/kernel/agentloop/synthesis.rs`, `execution/mod.rs`, `verification.rs`).
- 옵트인 Self-Model LLM 정제기 (`self_model_refiner.rs`, `LATTICEAI_SELF_MODEL_LLM_REFINER=1`) — 검토 센터 승인 후에만 저장.
- `desk::open_keys_in` snoozed 중복 억제 회귀 테스트 (`desk_tests.rs`).
- 전용 Brain Network 공유 UI (`brainNetwork.ts`, `BrainNetworkPanel.tsx`).

### 변경됨
- `LATTICEAI_VECTOR_INDEX` 기본값을 `brute`에서 `hnsw`로 전환했습니다.
- `hf_revisions.py`, `local_models.py`, `embedding_providers/{autodetect,text}.py`, `model_runtime/download.py`의 Hugging Face 리비전 고정 및 SHA-256/LFS 무결성 검증을 완결했습니다.
- `docs/ROADMAP.md` 및 `docs/ko/ROADMAP.md` 기준 버전을 `v14.7.0`으로 동기화했습니다.

상세 내용: [docs/ko/releases/RELEASE_NOTES_v14.7.0.md](releases/RELEASE_NOTES_v14.7.0.md).

## [14.6.0] - 2026-11-28 — Within Your Scope

### 변경
- `brain_event` 자동화의 기본 범위가 소유자 범위(`owner_scope: "self"`)로 바뀌었습니다. `"workspace"` 범위는 다른 사람이 소유한 공유 항목에서만 실행되며, 개인 항목이나 대화 항목에서는 실행되지 않고 워크스페이스 경계를 넘지 않습니다. 동료의 업로드를 감시하던 다중 사용자 트리거는 Workspace 범위로 설정해야 합니다.
- 새 `source_types`·`title_contains` 자동화 필터와 UI 양식(`BrainEventTriggerForm.tsx`)이 추가되었습니다.
- 훅 카탈로그가 `executed`, `implementation`, `not_executed_reason` 필드를 보고합니다.

### 수정
- 기각되거나 승인된 종합 제안이 `pending`으로 남아 재제안을 막던 문제(오래된 `effective_status`)를 고쳤습니다.
- Hugging Face 리비전 고정이 다운로드와 로드 경로에 실제로 적용됩니다(`LATTICEAI_HF_REVISIONS`로 재정의 가능). endpoint·token·revision을 떨어뜨리던 조용한 `TypeError` 재시도를 제거했습니다. 이미 받은 모델은 다시 고정되지 않으며, 고정되지 않은 저장소는 여전히 `main`을 사용합니다.

### 추가
- 명령 팔레트에서 대화 결과를 열고 상단 바 버튼이 추가되었습니다. 검색 결과에서 바로 작업할 수 있으며, 기억 관리자(보기·추가·검색·잊기), 정직한 "Brain에 저장" 상태, 필터·미리보기가 있는 문서 라이브러리, 취소 포함 실행 이력 필터가 추가되었습니다.
- HNSW 교체(churn) 재현율 테스트.

알려진 공백: 워크스페이스 안의 비공개 문서는 아직 구현되지 않았습니다(docs/ROADMAP.md 참고).

상세 내용: [docs/ko/releases/RELEASE_NOTES_v14.6.0.md](releases/RELEASE_NOTES_v14.6.0.md).

## [14.5.0] - 2026-11-27 — Living Automations

### 추가됨
- 실제 자동화 트리거 엔진(`rust/lattice-platform/src/governance/workflow_designer/triggers/`): `interval` 스케줄러, `GraphWriter` 수집 직후 `brain_event` 디스패치, 검토 큐 초안 스테이징(`source: "trigger"`), 실제 워크스페이스별 `GET /workflows/api/triggers` `armed` 응답.
- 출처·신뢰 등급 기반 "최신" 랭킹(`rust/lattice-retrieval/src/temporal/trust.rs`, `rust/lattice-core/src/graph_write/frontmatter.rs`): `Verified` / `Normal` / `Draft` 분류 및 구형 SQLite 스키마 호환.
- 활성 인용 피드백 랭킹 조정(`rust/lattice-core/src/correction_signals.rs`, `rust/lattice-retrieval/src/temporal/signals.rs`): `wrong_source`(`0.25×`)·`useful`(`1.1×`) 배수 및 원클릭 "좋은 출처가 아님" UI(`SourceFeedback.tsx`).
- Markdown/Obsidian 볼트 내보내기(`POST /api/portability/vault`, `431` 경로 / `474` 오퍼레이션 / `181` 스키마): YAML 프론트매터, `[[위키링크]]`, `_history/` 구버전 분리, 시크릿 마스킹, 경로 정제 및 설정 UI(`VaultExportCard.tsx`).
- 캡처 가져오기 소스 UI(`ImportPanel.tsx`: Obsidian/Notion/Git/Mail), 대화 라이브러리(검색·전체·Markdown 내보내기), 워크플로 실행 이력/리플레이(`WorkflowRunHistory.tsx`), 검토 일괄 처리 바(`BulkReviewBar.tsx`), 날짜·구버전 검색 필터(`SearchFilters.tsx`).

### 수정됨
- `RunsListPanel.tsx`, `WorkflowsPanel.tsx`, `transfers.ts`의 워크플로 내보내기 다운로드 및 실행 중지 버튼 결함.

세부 내용: [docs/ko/releases/RELEASE_NOTES_v14.5.0.md](./releases/RELEASE_NOTES_v14.5.0.md).

## [14.4.0] - 2026-11-27 — Measured Retrieval

### 수정됨
- "최신" 질문: 채팅이 최신성 정렬에 답변 크기(5개)가 아닌 20개 재랭크 풀을 넘기던 문제를 고쳤습니다. 최신성은 이제 답변만 재정렬합니다.
- 워크스페이스 범위를 top-k 절단 전에 적용합니다(worker 없는 채팅 벡터 경로, 하이브리드 검색, 메모리 회상, HNSW 인덱스).
- v14.3.0 해시 게이트는 벡터 경로가 비활성인 상태로 측정되었습니다(8바이트 시드 값을 4바이트로 읽음). 시드를 고치고 하한선을 다시 측정해 올렸으며, 벡터 경로가 아무것도 반환하지 않으면 게이트가 실패합니다.
- 동시 콜드 요청에서 임베딩 모델을 한 번만 적재합니다(Hugging Face 및 MLX 제공자).
- 채팅 경로 평가가 제품의 질의 계획, 임베딩된 질의 텍스트, 근거 게이트, 재랭크 후보 규칙, 구절 텍스트를 사용하며, 야간 워크플로는 별도의 어휘 기준선 대신 제품 검색기를 측정합니다.

### 추가됨
- `LATTICEAI_RERANK_CANDIDATES`가 20 초과 값(최대 64)에서 동작합니다.
- 재랭커를 워커 시작 시 백그라운드 스레드에서 미리 적재합니다. `LATTICEAI_RERANKER=off`로 끌 수 있습니다.
- `scripts/run_neural_retrieval_eval.py`: 캐시된 실제 가중치를 오프라인으로 평가합니다.
- `pip install "ltcai[rag]"`가 `torchvision`을 설치합니다(EmbeddingGemma 2 프로세서가 텍스트 전용에서도 import합니다).
- 3D 살아있는 브레인 노드 라벨이 라벨 모드를 따르며, 넓은 글리프를 고려한 겹침 제거를 적용합니다. WebGL 컨텍스트 손실 시 렌더링을 일시 중지하고 상태를 알리며, 복구되면 재개합니다.

### 변경됨
- 3D 뷰의 호버 피킹은 프레임당 최대 한 번 실행됩니다.

세부 내용, 실제 모델 결과, 한계: [docs/ko/releases/RELEASE_NOTES_v14.4.0.md](./releases/RELEASE_NOTES_v14.4.0.md).

## [14.3.0] - 2026-11-27 — Temporal Synthesis

### 추가됨
- 채팅 경로 RAG 평가 래칫(`rust/lattice-retrieval/src/rag_eval_chat.rs`): 248개 응답 가능 질의와 32개 워크스페이스 경계 질의를 상수 및 `valid_from` 타임스탬프 모드로 검증(`R@5 >= 0.98`, `MRR >= 0.85 / 0.83`, `nDCG@10 >= 0.87 / 0.86`, 카테고리별 하한, 누출 `0`, 구버전 제외율 `1.0`).
- `lattice-retrieval` 및 `ContextRequest` 전반에 `as_of` 시점 유효기간 필터링, 연도 단독 파싱, `as_of` 기준 상태 평가를 추가했습니다.
- 전용 강화 공유 번들 임포터(`rust/lattice-core/src/graph_write/share_import.rs`): 기존 ID 충돌 방지, 워크스페이스·소유자 고정, 허용 노드 타입 제한, `knowledge_sources` 주입 차단을 적용했습니다.
- `nodes(json_extract(metadata_json, '$.source_uri'))` 및 `nodes(json_extract(metadata_json, '$.filename'))` 표현식 인덱스를 추가해 대량 수집 시 덮어쓰기(supersede) 조회를 인덱싱했습니다.
- 첫 답변 후 데스크톱 채팅 레이아웃(`1024×640`, `1280×720`, `1440×900`) 및 다른 화면에서의 `Cmd/Ctrl+K` "오늘의 브리핑" Playwright 시각 회귀 테스트를 추가했습니다.

### 변경됨
- 채팅 키워드 검색이 IDF/BM25F 관련도 점수와 규칙 개념 + 폴백 토큰 합집합을 사용하도록 개선해 채팅 `R@5`를 `0.9194 → >=0.98`, `MRR`을 `0.6122 → >=0.85`, `nDCG@10`을 `0.6826 → >=0.87`, `temporal_ordering` `R@5`를 `0.600 → >=0.99`(`MRR` `0.267 → >=0.79`)로 끌어올렸습니다.
- Self-RAG 충분성 게이트가 근거 토크나이저와 일관된 커버리지 검사를 수행해 엔티티만 겹치는 비근거 질의의 오탐 통과를 방지합니다.

### 수정됨
- **첫 답변 후 데스크톱 채팅 접힘:** 답변 후 자동화·저장 피드백 영역을 스크롤 스트림 내부로 배치해 `1024×640`, `1280×720`, `1440×900`에서도 메시지와 입력창이 화면에 유지됩니다.
- **커맨드 팔레트 및 2D 기억 그래프:** `appStore`를 통해 어느 화면에서나 `Cmd/Ctrl+K` "오늘의 브리핑"이 열리도록 연결했고, `buildExplorerModel`에서 "구버전 표시" 토글을 2D/3D 공통 적용했으며, 키보드 탐색 시 `scrollIntoView`를 추가했습니다.
- **다중 사용자 개인정보 및 무결성:** 공유 번들 내보내기에서 타 사용자 대화 노드를 제외하고, 시간 사전 필터와 버전 앵커 조회에 워크스페이스·뷰어 범위를 적용했으며, `graph_view`, `graph_slice`, `/api/graph/search`에서 `LIMIT` 이전에 범위 필터를 적용하고, 연대기 뷰어 필터 오류 시 fail-closed로 동작하도록 수정했습니다.

상세 내용과 지표: [docs/ko/releases/RELEASE_NOTES_v14.3.0.md](./releases/RELEASE_NOTES_v14.3.0.md).

## [14.2.0] - 2026-11-27 — Temporal Synthesis

### 추가됨
- parent-child 섹션, 결정적 문맥 접두어, Rust·Python·TypeScript·JavaScript tree-sitter 분할을 갖춘 토큰 기준 청킹과 추가형 `chunk_parents` 테이블(내보내기/가져오기, 공유 번들, 아카이브 그래프 내보내기에 포함).
- 워커 라우트 `POST /worker/rerank`(워커 라우트 21개)와 RRF 대체를 갖춘 cross-encoder 재랭킹, 새 `rag` extra.
- 시간 랭킹: 시간 의도 사전 필터, 최신성 감쇠, superseded 정책, `sort_by`·`include_historical`·`since`·`until`. 커맨드 검색, MCP `knowledge_search`, `obsidian_search`의 `sort_by`, 문서 컨텍스트와 메모리 recall의 시간 랭킹.
- 감시 동기화, 노트 수집, 브라우저 현재 탭 캡처, 업로드의 `SUPERSEDES` 표시(뒤의 세 경로는 이전 버전 내용 보존).
- 채팅 질의 재작성과 하위 질의, 문서당 상한을 둔 MMR, 근거 라벨, 답변 보류를 포함한 Self-RAG 게이트.
- `ltcai search` CLI 명령과 CI의 `npm run test:cli`.
- 3D 살아있는 Brain 화면, 고정 뷰포트 데스크톱 셸, 프로스티드 글래스 HUD, Brain Vital Pill, 커맨드 팔레트 기능.
- 검색 평가의 Recency Accuracy, Recall@K, MRR, NDCG 보고.

### 변경됨
- `LATTICEAI_EMBEDDING_PROVIDER` 기본값이 `auto`가 되었습니다(이전 `hash`).
- 채팅 컨텍스트 예산이 `LATTICEAI_CONTEXT_WINDOW_TOKENS`에 비례하며, 로컬 채팅 컨텍스트에 지식 검색 결과가 포함됩니다.
- 같은 노드를 다시 수집하면 해당 노드의 오래된 청크·벡터·통계를 삭제합니다.

### 수정됨
- 다중 사용자 개인정보: 다른 사용자의 대화 파생 그래프 노드를 더 이상 읽을 수 없습니다.
- 로그인 검색의 워크스페이스 목록이 비는 문제를 수정했습니다.
- 재수집이 다른 사용자의 내용을 가져가지 않고, 폴더 정리는 소유자 범위이며, 업로드는 소유자·워크스페이스를 기록하고 멤버십을 확인합니다.
- 이웃 노드 없는 청크 문서의 공유 번들 수락 시 외래 키 오류를 수정했습니다(이미 발급된 번들 포함).
- 어휘 벡터를 시맨틱 모델 이름으로 반환하던 임시 임베딩 백엔드를 제거했습니다.
- 화면: 상단 내비게이션 라벨이 줄바꿈되거나 컨트롤을 화면 밖으로 밀지 않습니다. 수집 상태 메시지가 입력창을 움직이거나 첨부 메뉴를 닫지 않고, 실패한 추가에 나중에 다시 불러올 수 있다고 안내하지 않습니다. 밝은 테마의 3D Brain이 검은 패널로 보이지 않으며, 휴대폰 폭의 홈과 검토함, 관리자 화면, 연대기 슬라이더 손잡이가 겹치거나 잘리지 않습니다.

상세 내용과 한계: [docs/ko/releases/RELEASE_NOTES_v14.2.0.md](./releases/RELEASE_NOTES_v14.2.0.md).

## [14.1.2] - 2026-11-25 — Living Synthesis

### 변경됨
- **저장소 전역 주석 및 억제 지시문 제거:**
  - Python, TypeScript/JavaScript, Rust, Shell, CSS, HTML 소스 파일에서 필수 셔뱅 및 `/// <reference ... />` 지시문을 제외한 모든 주석, 독스트링, JSDoc, 억제 지시문을 제거했습니다.
  - 전역 설정을 완화하지 않고 소스 코드를 직접 수정해 모든 Ruff, mypy, TypeScript, Clippy 검증을 통과했습니다.
- **영구 무주석 게이트 도입 (`scripts/check_no_comments.mjs`, `package.json`, `.github/workflows/ci.yml`):**
  - `@babel/parser`, Python `ast` + `tokenize`, Rust/Shell/CSS/HTML 렉서 기반 `npm run check:no-comments`를 `npm run lint` 및 CI에 연동했습니다.
  - `AGENTS.md`, `CONTRIBUTING.md` 및 한국어 미러 문서에 영구 무주석 규칙을 반영했습니다.

## [14.1.1] - 2026-11-25 — Living Synthesis

### 변경됨
- **저장소 전역 Python 포매팅 및 Blame 위생 (`.git-blame-ignore-revs`, `package.json`, `.github/workflows/ci.yml`):**
  - 전체 Python 파일 219개를 전용 포매팅 커밋(`55ba57c381a433066fd94434c3a6250c4a1beb59`)으로 `ruff format .` 정렬하고 `.git-blame-ignore-revs`에 기록했습니다.
  - `npm run lint:python`(CI 실행)에 `ruff check .`, `npm run typecheck:python`과 함께 `ruff format --check .`를 추가해 포맷 드리프트를 차단합니다.
- **전역 `C901` 복잡도 강제 (`pyproject.toml`, `latticeai/api/models.py`, `latticeai/api/worker_compute.py`, `tests/unit/test_worker_compute_extract.py`):**
  - `create_models_router`와 `create_worker_compute_router`를 응집도 높은 모듈 수준 하위 등록 함수와 헬퍼로 분해해 API/OpenAPI 변경 없이 McCabe `max-complexity = 20` 이하를 달성했습니다.
  - `[tool.ruff.lint.per-file-ignores]`에서 `"latticeai/api/*.py"` 및 `"latticeai/app_factory.py"`의 `"C901"` 예외를 전량 삭제(`C901` 예외 0건)하고 `/worker/extract` 테스트를 `tests/unit/test_worker_compute_extract.py`로 분리해 1,000줄 파일 상한을 준수했습니다.
- **서버 i18n 래칫 `0 unclaimed` 달성 (`scripts/check_server_i18n.mjs`):**
  - `worker_compute_render.py`와 `worker_resilience.py`를 감사 후 `NON_ROUTER_HELPERS`에 명시 등록하고, 향후 `latticeai/api/`에 미분류 `.py` 모듈이 추가되면 `exit 1`로 실패(fail-closed)하도록 래칫을 잠갔습니다.
- **컨테이너 소유권 및 권한 일관화 (`Dockerfile`):**
  - `Dockerfile` 43번 줄의 `lattice-host` 바이너리 복사에 `--chown=lattice:lattice --chmod=0755`를 명시해 런타임 스테이지 권한 정책을 통일했습니다.

## [14.1.0] - 2026-11-25 — Living Synthesis

### 수정됨
- **Rust ↔ Python UTC 타임스탬프 통합 (`rust/lattice-core/src/graph_write/clock.rs`, `lattice_brain/utils.py`, `lattice_brain/graph/_kg_fsutil.py`):**
  - Python의 `local_now()`, `now_iso()`, `_recency_score()`, `_safe_iso_from_stat_mtime()`을 Rust `SystemClock::now_iso()`와 동일한 오프셋 없는 UTC(`YYYY-MM-DDTHH:MM:SS`)로 통일해 비-UTC 환경의 9시간 편차를 제거했습니다.
  - `clock.rs`, `workspace/pyutil.rs`, `retrieval/routes/mod.rs`, `chat/turn.rs`, `command_center_api/store.rs`의 구형 로컬 시각 주석을 정리하고 `Asia/Seoul`, `America/New_York`, `UTC` 회귀 테스트(`tests/unit/test_timestamp_utc_consistency.py`)를 추가했습니다.
- **Tauri 프로덕션 포트 고정 정책 정렬 (`src-tauri/src/topology.rs`, `src-tauri/src/backend.rs`):**
  - `PortPolicy`(`PinnedProduction` / `AllowDynamicFallback`)를 도입해 프로덕션 빌드는 `tauri.conf.json` CSP 및 `capabilities/default.json`과 일치하는 `PINNED_PRODUCTION_PORT`(`4825`)로 엄격히 고정하고, 포트 충돌 시 조용한 `4826+` 폴백 대신 실행 가능한 `gateway_error` 안내와 함께 즉시 실패(fail-fast)하도록 수정했습니다.

### 변경됨
- **Python 예외 처리 세분화 및 Ruff 규칙 강화 (`pyproject.toml`, `lattice_brain/`, `latticeai/`, `scripts/`, `tests/`):**
  - `lattice_brain/multimodal/images.py`(6곳), `latticeai/models/router/loading.py`(6곳) 및 저장소 전반의 포괄적 `except Exception` / `# noqa: BLE001`을 구체적 예외 튜플로 교체했습니다.
  - `[tool.ruff.lint] select`에 `"BLE"`를 전역 추가하고 `[tool.ruff.lint.mccabe] max-complexity`를 `30`에서 `20`으로 하향(초과 함수 12개 리팩터링)했으며, 프로덕션 `S608`을 유지한 채 `S603`, `S105`, `S108` 파일별 예외를 최소 범위로 축소했습니다.
- **Rust 인증 메시지, 비실패 Tauri 커맨드 및 독스트링 정리 (`rust/lattice-auth/`, `src-tauri/src/main.rs`, `lattice_brain/quiet.py`):**
  - `CSRF_DENIED_DETAIL`과 `CSRF_ERROR_CODE`를 `rust/lattice-auth/src/messages.rs`로 이동하고 `csrf.rs`의 사유 문자열을 구조화된 `CsrfReason` 열거형으로 교체했습니다(HTTP 403 JSON 계약 바이트 단위 유지).
  - 비실패 Tauri 커맨드 `backend_status`, `shutdown_backend`가 `Result<BackendStatus, String>` 대신 `tauri::AppHandle`을 통해 `BackendStatus`를 직접 반환하도록 정리하고 `lattice_brain/quiet.py` 독스트링을 최신화했습니다.
- **TypeScript 7 `noUncheckedIndexedAccess` 활성화 (`tsconfig.json`, `frontend/src/`):**
  - `"noUncheckedIndexedAccess": true`를 활성화해 68개 프론트엔드 소스·테스트 파일의 오류 457건을 해소하며 113개 테스트 파일 / 1,852개 테스트 Vitest **100% 커버리지**를 유지했습니다.
- **PR 시각 회귀 게이트 활성화 (`.github/workflows/ci.yml`):**
  - Playwright `visual` 스모크 잡이 `main` 푸시뿐 아니라 풀 리퀘스트에서도 실행되도록 확장했습니다.
- **v14.1.0 문서 최신화:**
  - 저장소 루트, `docs/`, 확장, 크레이트 맵 및 한국어 미러(`README.ko.md`, `docs/ko/`) 전체를 `v14.1.0` 기준으로 갱신하고 구형 v13 이전 서술 및 완료된 `v12.x` 로드맵 항목을 정리했습니다.

## [14.0.0] - 2026-11-25 — Living Synthesis

### 보안 및 안정성
- **인증 및 레이트 리미팅 (`rust/lattice-auth/src/{password.rs,ratelimit.rs,csrf.rs,routes.rs}`):**
  - `hash_password`의 패닉 `.expect()`를 `Result<String, PasswordError>`로 교체하고, 신규 비밀번호를 버전화 `$scrypt$n=14,r=8,p=1${salt}:{key}` 형식으로 해싱(레거시 `{salt}:{key}` 검증 호환 유지)하며 `stored_is_hashed` 검증을 강화했습니다.
  - 레이트 리미터 맵 상한(`MAX_ENTRIES = 10_000`), 만료 우선/최고령 축출, 뮤텍스 포이즈닝 복구, `check_ip`/`enforce` 간 통합 HTTP `429` + `Retry-After` 계약 및 영문 표준 CSRF 거부 메시지를 적용했습니다.
- **`libc` `unsafe` 없는 순수 Rust 시계 및 Fail-Closed 호스트 (`rust/lattice-core/src/graph_write/clock.rs`, `rust/lattice-host/src/`):**
  - `lattice-core`에서 모든 `unsafe` `libc` 시계 FFI 호출과 `libc` 의존성을 제거하고 순수 Rust UTC 달력 연산으로 교체했습니다.
  - 무리다이렉트 프록시 클라이언트 생성 실패 시 `GatewayState::with_client`가 fail-closed 하도록 변경하고 `std::env::set_var`를 `EnvOverlayProbe`로 대체했습니다.
- **논블로킹 Tokio I/O 및 상한 캐시 (`rust/lattice-ingest/`, `rust/lattice-chat/`, `rust/lattice-retrieval/`, `rust/lattice-jobs/`):**
  - `local_files_api/local.rs`의 블로킹 `std::fs` 호출과 `documents.rs`의 문서 세션 영속화를 `tokio::task::spawn_blocking`으로 오프로딩하고 디스크 쓰기 전에 뮤텍스를 해제합니다.
  - `cloud/budget.rs`(`4,096` 스코프)와 `native_hnsw.rs`(`32` 그래프)에 LRU 축출과 포이즈닝 복구를 적용하고, `lattice-jobs` 부분 드레인 보존·클레임 해제 로깅·`/host/jobs` 루프백/Bearer 가드를 추가했습니다.
- **Python 워커 및 패키징 (`pyproject.toml`, `lattice_brain/`, `latticeai/`):**
  - `local`/`all` extra의 `mlx-vlm`/`mlx-lm`에 `darwin`/`arm64` 플랫폼 마커를 추가하고, `hnswlib`/`pyautogui`를 `all`에 포함했으며, 빈 extra 제거·Changelog URL 교정·Ruff `S608`/`S105`/`S108`/`S603`/`S604`/`S607` 규칙 재활성화를 완료했습니다.
  - `ContextVar` 기반 `llm_router_scope` DI, 안전한 `LATTICEAI_VECTOR_DIM` 파싱 및 `embed_async`, 공용 `record_suppressed`, 보안 버킷 상한 및 잘못된 CIDR 경고, 부작용 없는 `todo_read`를 반영했습니다.
- **데스크톱 셸 및 확장 (`src-tauri/`, `vscode-extension/`, `browser-extension/`):**
  - Tauri 게이트웨이 `start`/`stop`/`restart` 비동기 직렬화, 루프백 외부 오리진 검증 및 안전 포트 증가, `spawn_blocking` 기반 `/usr/bin/osascript`, `'unsafe-inline'` 제거 `127.0.0.1:4825` 고정 CSP/권한을 적용했습니다.
  - VS Code 확장(Bearer 인증, TTL 단일 사용 승인 토큰 캐시, 스트림 타임아웃, 실시간 설정 리로드, 크로스플랫폼 VSIX 패키징)과 브라우저 확장(포트 `4825` 권한 축소, 라이브 DOM 가시성 추출, UTF-8 바이트 절단, 종단간 fetch 타임아웃)을 강화했습니다.

### 변경됨
- **엄격 TypeScript 7 프론트엔드 (`tsconfig.json`, `vitest.config.mts`, `package.json`, `frontend/src/`):**
  - `noImplicitReturns`, `noFallthroughCasesInSwitch`, `noUnusedLocals`, `noUnusedParameters`, `verbatimModuleSyntax`를 활성화하고 `AppRouteView.tsx` 분리 및 런타임 패키지의 `dependencies` 이동을 완료하며 113개 테스트 파일 Vitest 100% 커버리지를 유지했습니다.
- **CI/CD 및 다이제스트 고정 멀티스테이지 Docker (`.github/workflows/{ci,release,publish}.yml`, `Dockerfile`, `.dockerignore`):**
  - `rust-windows`(`windows-latest`), `tauri-check`(`macos-latest`), `docker-smoke` CI 잡과 최상위 `permissions: contents: read`, 핀 고정 `taiki-e/install-action`을 추가하고 모든 `Dockerfile` 베이스 이미지를 SHA256 다이제스트로 고정하며 프론트엔드 빌드 스테이지를 통합했습니다.
- **14.0.0 아키텍처 문서 최신화 (`ARCHITECTURE.md`, `docs/architecture.md`, `docs/ko/`, `rust/lattice-{agent,platform}/ARCHITECTURE.md`):**
  - 모든 정본 아키텍처 문서와 한국어 미러를 `14.0.0` 기준으로 최신화하고 삭제된 구형 모듈·별칭 이력을 정리했습니다.

## [13.9.0] - 2026-11-24 — Living Synthesis

### 수정됨
- 워크스페이스 범위 무결성 검사·복구(`check_graph_integrity_scoped`, `execute_integrity_repair`) 및 관리자 전용 전역 모드, `Store::write_conn` 단일 라이터 풀 강제, 노드/엣지/교정/병합 대상의 교차 워크스페이스 403 차단, Windows 핸들 고정 TOCTOU 방지 `safe_io`, 실모델 RAG 평가 주장 근거 검증 게이트, `/host/diagnostics` 포스처 게이트를 적용했습니다.

### 추가됨
- 16개 디지털 브레인 확장 엔드포인트를 `brain_api::MOUNTED`와 `memory_brain.json`에 통합하고 5개 대화형 React 브레인 거버넌스 패널 및 `.github/workflows/nightly-rag-eval.yml`을 추가했습니다.

## [13.8.0] - 2026-11-24 — Living Synthesis

### 추가됨
- **P0.1 진정성 있는 RAG 평가 프레임워크 (`rust/lattice-retrieval/src/rag_eval_grounded.rs`, `rag_eval_dataset.rs`, `datasets/rag_eval_v1.json`, `scripts/generate_rag_eval_dataset.py`, `scripts/run_real_model_rag_eval.py`):**
  - 결정론적 픽스처(`FixtureDeterministic`)와 실제 로컬/클라우드 모델(`RealModelLocal`, `RealModelCloud`, `RetrievalOnly`, `EndToEnd`) 및 `Executed`/`FixtureOnly`/`Skipped`/`Unavailable` 상태 표기를 엄격히 분리하고, 9개 필수 카테고리를 포괄하는 320개 질의 버전 데이터셋(`rag-eval-v1.0.0`)을 추가했습니다.
- **P0.2 지식 그래프 데이터 무결성 검사 및 안전 복구 (`rust/lattice-core/src/integrity.rs`, `rust/lattice-core/tests/integrity_fault_injection.rs`, `GET /api/brain/integrity`, `POST /api/brain/integrity/repair`):**
  - SQLite 무결성/FK, 댕글링 엣지, 고아 청크·벡터·출처, 교차 워크스페이스 누출, 중복 자연키, 삭제된 파일 경로, 인덱스 드리프트, DAG 순환 참조를 통합 검사하고 드라이런 영향 범위 미리보기·자동 `VACUUM INTO` 백업·안전/승인 복구 분리 및 장애 주입 테스트를 구현했습니다.
- **P0.3 엔티티 해석 고도화 및 선택적 롤백 (`rust/lattice-core/src/entity_resolution.rs`, `entity_resolution_ext.rs`, `/api/brain/entities/{candidates,merge,rollback}`):**
  - 타입 범위 정확 일치로 교차 타입 동음이의어 오병합을 차단하고, 퍼지·다중 신호 점수, 영속 별칭/감사/병합금지 테이블, 교차 워크스페이스 병합 차단, 엣지 마이그레이션 및 `rollback_entity_merge`를 구현했습니다.
- **P0.4 TOCTOU 방지 FD 샌드박스, 클라우드 이그레스 PII/비밀 마스킹 및 프롬프트 인젝션 방어 (`rust/lattice-agent/src/tools/safe_io.rs`, `content/untrusted.rs`, `rust/lattice-agent/tests/security_sandbox_toctou.rs`, `rust/lattice-core/src/redact.rs`, `rust/lattice-chat/src/pipeline/answers.rs`):**
  - OS 수준 `openat` + `O_NOFOLLOW` + `fstat` 루트 검증 기반 파일 I/O, 컴파일된 `OnceLock` PII+비밀 마스킹(클라우드 발신 질문·컨텍스트·`LoopTrace`·`/host/diagnostics`), 워크스페이스 범위 `DurableWorkflowStore::load_scoped`, `ingestion_jobs.workspace_id`, 심볼릭 링크 탈출 차단, 민감 경로 읽기 차단 및 한/영 비신뢰 콘텐츠 프레이밍을 구현했습니다.
- **P1.1–P1.7 시간 축 지식·관계 지능·하이브리드 검색·섀도우 임베딩·멀티에이전트·지식 학습 루프:**
  - `nodes_v2`/`edges_v2` 시간 축·근거 동기화 및 `terminate_edge`, BM25F 허브 팬아웃 제한·근접 중복 제거·재순위화·점수 설명·폴백 추적, Python↔Rust `embedding_index_contract` 수정 및 섀도우 재색인·컷오버·즉시 롤백 레지스트리, `StepErrorKind`/`PartialSuccess`/`ImpactPreview`/마스킹 트레이스 내보내기, 최소 권한 5역할 `MultiAgentSession` 및 외부 학습 업로드 차단 `knowledge_corrections` 학습 루프를 구현했습니다.
- **P2 & P3 자동 인제스트·모델 출처 UX·데스크톱 워치독·고급 KG·조직 거버넌스:**
  - `WatchBatch` 직접 소비(`moved_from_uri` 이동 연동·일시중지), 12개 패밀리 모델 출처 계층 UI(`국가 → 제조사 → 실행 위치`), 워커 워치독 자동 재시작 및 마스킹 `/host/diagnostics`, 토픽 클러스터(`/api/brain/clusters`)·지식 공백(`/api/brain/gaps`), `Modality::Video`, 감사 보존 정책(`prune_audit_events_before`) 및 오프보딩 세션 취소 영수증을 추가했습니다.

## [13.7.2] - 2026-11-24 — Living Synthesis

### 변경됨
- **정본 도메인 모듈 경로 전면 이전 (`rust/lattice-agent`, `rust/lattice-platform`, `rust/lattice-host`, `rust/lattice-chat`, `rust/lattice-retrieval`):**
  - Rust 워크스페이스 전체 77개 이상의 소스·통합 테스트 파일이 정본 도메인 경로(`lattice_platform::<domain>::*`, `lattice_agent::<group>::*`)에서 직접 임포트하도록 이전했습니다.

### 제거됨
- **구형 크레이트 루트 호환성 재내보내기 맵 및 스캐폴드 스텁 (`rust/lattice-agent/src/lib.rs`, `rust/lattice-platform/src/lib.rs`, `rust/lattice-chat/src/lib.rs`):**
  - `lattice-agent`와 `lattice-platform`의 평탄한 크레이트 루트 `pub use` 호환성 맵을 제거해 엄격한 도메인 범위 공개 API 표면만 유지합니다.
  - 미사용 `lattice_chat::crate_ready()` 스캐폴드 스텁을 삭제했습니다.

## [13.7.1] - 2026-11-24 — Living Synthesis

### 제거됨
- **죽은 레거시 `forward()` 폴백 및 호환 스캐폴딩 (`rust/lattice-ingest`, `rust/lattice-platform`, `rust/lattice-retrieval`):**
  - `POST /api/ingestion/jobs/:job_id/resume`, `POST /api/ingestion/folder`, `POST /knowledge-graph/local/index`, `POST /api/browser/read-url`의 레거시 `forward()` 폴백을 제거하고 `GraphWriter` 미연결 시 일관된 HTTP `503`을 반환하도록 통일했습니다.
  - 미사용 `local_files_api::forward`, `browser_api::forward`, `local_files_api::require_seam`, `local_files_api::http::seam_error`, `search_api::require_seam`, `lattice_platform::crate_ready()`를 삭제했습니다.
- **`13.7.0` 이전 리뷰·계획·레거시 문서 (`docs/`, `docs/ko/`):**
  - `CODE_REVIEW_2026-11-20.md`, `reviews/CODEBASE_REVIEW_AND_IMPROVEMENT_ROADMAP.md`, 구형 `v11.x` 계획 문서, `LEGACY_COMPATIBILITY.md`(및 한국어 미러)를 삭제하고, 모든 벤치마크 문서(`ADAPTIVE_HARNESS_BENCHMARK.md`, `BENCHMARKS.md`, `PERFORMANCE.md`)는 그대로 보존했습니다.

### 추가됨
- **Git 연동 및 `GraphWriter` 미연결 503 통합 테스트 (`rust/lattice-ingest/tests/local_files_replay.rs`):**
  - 임시 `git init` 저장소 대상 `source: "git"` 통합 테스트(`dry_run` + 실인제스트)와 `unwired_graph_writer_returns_503_consistently` 503 계약 테스트를 추가했습니다.

## [13.7.0] - 2026-11-24 — Living Synthesis

### 추가됨
- **네이티브 Rust Obsidian 및 Interop 브릿지 (`rust/lattice-ingest/src/local_files_api/interop.rs`, `rust/lattice-ingest/src/local_files_api/ingest.rs`, `rust/lattice-ingest/tests/local_files_replay.rs`):**
  - 폐기된 Python 워커 포워딩을 제거하고 `GraphWriter` 기반 네이티브 Obsidian 볼트(`[[wikilink]]` `LINKS_TO` 엣지, `#tags`, `dry_run` 미리보기) 및 `notion`(디렉터리·`.zip`), `git`(커밋 로그), `mail`(`.eml`·`.ics`) 연동 브릿지를 구현했습니다.

### 변경됨
- **네이티브 ESM Vite 8 / Vitest 5 설정 (`vite.config.mts`, `vitest.config.mts`, `tsconfig.json`):**
  - `vite.config.ts`와 `vitest.config.ts`를 `fileURLToPath` + `readFileSync` 기반 `.mts`로 전환해 Vite 8 `configLoader: 'native'` 경고를 제거했습니다.
- **`v13.0.0+` 릴리스 원장 정리 및 `ARCHITECTURE.md` 최신화:**
  - `v13.0.0` 미만(`v12.x`) 릴리스 노트를 모두 정리하고 `scripts/check_current_release_docs.mjs`와 `tests/unit/test_server_app_decomposition.py`의 하한을 `v13.0.0+`로 갱신했습니다.
  - `ARCHITECTURE.md`와 `docs/ko/ARCHITECTURE.md`에서 과거 프리-v13 이력을 정리하고 `13.7.0` 현재 아키텍처 기준으로 최신화했습니다.

## [13.6.0] - 2026-11-24 — Living Synthesis

### 변경됨
- **TypeScript 5 완전 제거 및 네이티브 TypeScript 7 OpenAPI 타입 생성기 (`scripts/generate_openapi_types.mjs`, `scripts/check_openapi_drift.mjs`, `package.json`, `package-lock.json`):**
  - `openapi-typescript@7.13.0`, `openapi-ts5`(`npm:typescript@^5.9.3`) 별칭, `scripts/run_openapi_typescript.mjs` 래퍼 및 `package.json` `overrides` 설정을 제거하고 결정론적 무의존성 ESM OpenAPI 3.x 타입 생성기(`scripts/generate_openapi_types.mjs`)로 대체했습니다.
  - `typecheck:frontend`를 네이티브 `typescript@7.0.2`(`tsgo`) 기반 `npx tsc -p tsconfig.json --noEmit`으로 직접 실행하도록 복원해 `package-lock.json`에서 TypeScript 5 의존성을 완전히 제거했습니다.
- **Python 단위 테스트 도메인 모듈 분할 (`tests/unit/_runtime_test_fakes.py`, `tests/unit/test_*.py`):**
  - 5개의 대형 `tests/unit/test_cov_p1b_remaining*.py` 커버리지 묶음 파일(총 3,379줄)을 공용 `tests/unit/_runtime_test_fakes.py` 기반 9개의 도메인별 소형 단위 테스트 모듈(각 170~449줄)로 분할해 45개 전체 테스트와 `96%+` Python 라인 커버리지를 유지했습니다.

## [13.5.0] - 2026-11-24 — Living Synthesis

### 추가됨
- **크로스플랫폼 원웨이 Qwen3.8 27B 4-bit 설치 및 가용 메모리 압박 자동 튜닝 (`latticeai/services/engine_adapters.py`, `latticeai/services/model_engines.py`, `latticeai/services/model_runtime/`, `rust/lattice-platform/src/modelops/`, `frontend/src/features/library/ModelsPanel.tsx`):**
  - Windows `winget`(`Ollama.Ollama`, `ggml.llamacpp`, `ElementLabs.LMStudio`) + `pip` `llama-cpp-python[server]` 폴백, Linux `curl` Ollama 설치 스크립트 + `pip` 폴백, macOS Apple Silicon `omlx` Homebrew 및 무-Homebrew GitHub Release universal2 휠 폴백(`~/.omlx/venv`)을 지원하는 `resolve_engine_installer()`를 추가했습니다.
  - 자동 크로스플랫폼 라우팅(`resolve_cross_platform_model_request`, `_recommended_with_engine_options`, Rust `probe.rs`, `scan.rs`, `probe_sysinfo.rs` Windows RAM 및 `winget` 감지), `unsloth/Qwen3.8-27B-GGUF` 공개 미러 폴백, `HF_XET_HIGH_PERFORMANCE=1` 고속 전송 기본 활성화를 적용했습니다.
  - macOS, Linux, Windows 실시간 가용 메모리 감지(`host_available_ram_gb`)를 통해 32GB 환경에서 동시 실행 앱 메모리 압박 시 `omlx_serve_args`가 자동으로 `--memory-guard safe`, `--hot-cache-max-size 1GB`, `--max-concurrent-requests 1`로 조정되도록 개선하고, GPU·양자화 KV 캐시(`q8_0`) 기반 `llamacpp_serve_args`를 추가했습니다.
  - `status.install_engine` 확인 토큰 자동 바인딩과 `ModelsPanel.tsx`의 `install_required` 동의 게이트를 연결해 원클릭 설치·다운로드·로드를 완성했습니다.

### 변경됨
- **TypeScript 7 (`tsgo`) 및 `@babel/parser` AST 전환 (`package.json`, `scripts/check_i18n_literals.mjs`, `scripts/run_openapi_typescript.mjs`):**
  - 루트 `typescript`를 `^5.9.3`에서 `^7.0.2`로 업그레이드하고, `scripts/check_i18n_literals.mjs`를 `@babel/parser` 기반으로 전환했으며, `openapi-typescript` 실행을 `scripts/run_openapi_typescript.mjs`로 격리했습니다.
- **모듈 리팩토링 및 데드코드·불필요 테스트 삭제 (`latticeai/services/{engine_adapters.py,model_engines.py,model_loading.py,model_catalog.py}`, `latticeai/core/policy.py`, `frontend/src/{routes.ts,lib/folderPicker.ts}`, `rust/Cargo.toml`):**
  - `model_engines.py`에서 `engine_adapters.py`(`EngineAdapter` 레지스트리)를 분리하고, `model_loading.py`의 동기/SSE 중복 분기를 단일 파이프라인으로 통합했습니다(`716 -> 492`줄).
  - 미사용 코드(`recommend_models_for_pc`, `capabilities_for_role`, `routeAliases`, `hasBrowserFolderPicker`, `rust/Cargo.toml`의 `walkdir`) 및 중복 테스트(`tests/unit/test_model_loading_deps.py`)를 삭제했습니다.

## [13.4.2] - 2026-11-24 — Living Synthesis

### 추가됨
- **oMLX 엔진 및 Qwen3.8 27B 4-bit 지원 (`latticeai/models/model_providers.py`, `latticeai/services/model_engines.py`, `latticeai/services/model_runtime/`, `latticeai/services/model_capability_catalog.py`):**
  - 계층형 RAM/SSD KV 캐시와 메모리 가드 자동 튜닝(`ensure_omlx_server`, `omlx_serve_args`), Hugging Face 캐시 `org--repo` 정규화, `/engines` 상태 API를 포함한 `omlx` 로컬 서버 엔진을 통합했습니다.
  - Apple M5 32GB 환경 실측 검증을 바탕으로 `mlx-community/Qwen3.8-27B-4bit`의 `recommended_ram_gb`를 `32.0`으로 조정하고, 추천 및 다운로드 카탈로그에 등록했습니다.

## [13.4.1] - 2026-11-23 — Living Synthesis

### 수정됨
- **메이저/브레이킹 의존성 업그레이드 호환성 해결 (`#58`, `#60`, `#61`):**
  - **프론트엔드 (`package.json`, `tsconfig.json`, `frontend/src/vite-env.d.ts`):** `overrides`를 통해 `openapi-typescript@7.13.0`과 `typescript@7.0.2` 피어 의존성 충돌을 해결하고, `tsconfig.json`에서 제거된 `baseUrl`을 정리하며, `vite/client` 타입 참조를 추가해 Vitest 5.1.1 100% 커버리지를 유지했습니다.
  - **Rust 워크스페이스 (`rust/`, `src-tauri/`):** `lattice-core`, `lattice-auth`, `lattice-agent`, `lattice-chat`, `lattice-ingest`, `lattice-retrieval`, `lattice-platform`을 `sha2` 0.11, `rusqlite` 0.43, `fancy-regex` 0.20, `axum` 0.8, `scrypt` 0.12, `zip` 9, `reqwest` 0.13, `tauri` 2.11.6에 맞게 업데이트했습니다.

## [13.4.0] - 2026-11-20 — Living Synthesis

### 추가됨
- **범용 적응형 에이전트 하네스 (`rust/lattice-agent/src/kernel/`):**
  - 모델별 하드코딩 분기 없이 3턴 런타임 마이크로 프로브(`probe.rs`)로 액션 계약 준수율·메뉴 선택·그라운딩 진실성을 실측(`agent_profile_probe.json` 캐시 및 런타임 강등 갱신)하도록 구현.
  - 관찰 우선 도구 순위화(`guided/ranking.rs`) 및 한/영 도메인 분류기(`guided/domain.rs`, `guided/args.rs`, `guided/suggestions.rs`)를 추가해 맹목적 실행보다 `computer_ui_inspect`, `web_search`, `web_fetch`, `read_file` 검사를 선행하도록 개선.
  - 명명된 UI 컨트롤의 바운딩 박스 중앙 좌표 `(x + w/2, y + h/2)`를 자동 산출하는 결정론적 해석(`execution/ui_resolve.rs`)과 JSON 구문 복구·ChatML 프리필(`execution/{repair.rs,mod.rs}`, `parse/action_salvage_text.rs`) 추가.
  - 폐기된(`is_superseded`) 노드를 배제하고 `[ACTIVE GROUNDED EVIDENCE]` 활성 증거만 요약·검증하는 분리 계층(`transcript/rag_grounding.rs`, `transcript/summaries.rs`) 및 폐쇄형 기권 검증 적용.
- **네이티브 웹 하네스 & 컴퓨터 유즈 브리지 정합성 (`rust/lattice-agent/src/tools/web/{mod.rs,html.rs,tests.rs}`, `latticeai/tools/{web.py,computer.py}`):**
  - Rust 웹 추출/HTML 파서 모듈화 및 Python 워커 웹·컴퓨터 유즈 스키마 패리티 완성(`tests/unit/test_web_and_cu_tools.py`, `rust/lattice-platform/tests/mcp_replay.rs`).
- **25개 태스크 실증 벤치마크 스위트 & 보고서 (`scripts/benchmark_adaptive_harness.py`, `rust/lattice-host/examples/harness_bench.rs`, `docs/ADAPTIVE_HARNESS_BENCHMARK.md`, `docs/ko/ADAPTIVE_HARNESS_BENCHMARK.md`):**
  - 로컬 `Qwen2.5-0.5B-Instruct-Q4_K_M` 대상 3군 비교 벤치마크에서 전체 통과율을 `28.0%`(Raw) / `24.0%`(비보정 Standard) → `84.0%`(`+56.0 pp`, 상대 `+200.0%` 향상, 컴퓨터 유즈 `100.0%`, RAG 그라운딩 `100.0%`, 도구 호출 `80.0%`, 웹 탐색 `80.0%`, 평균 지연 시간 `-63.3%`)로 실측·문서화(`tests/unit/test_adaptive_harness_benchmark.py`, `rust/lattice-agent/tests/adaptive_harness.rs`).
- **100% 영문 ↔ 한국어 양방향 문서 대등성 (`docs/ko/**`, `scripts/check_doc_languages.mjs`):**
  - GitHub에 노출되는 모든 마크다운 문서에 대해 순수 영문/순수 한국어 미러와 양방향 언어 전환 배지를 완성해 `npm run docs:check-languages` 100% 통과 달성.

## [13.3.1] - 2026-11-19 — Living Synthesis

### 추가됨
- `rust/lattice-ingest/src/incremental_sync.rs`를 2단계 `plan_incremental_sync` + `commit_incremental_sync`(`IncrementalSyncPlan`)로 분리하고 `rust/lattice-ingest/src/local_files_api/watch_deliver.rs`(`try_incremental_sync_async`)를 추출하여, 시맨틱 `EmbeddingIndexContract` 환경에서 감시 폴더 편집 시 변경된 청크만 비동기 `/worker/embed`를 호출하고 미변경 섹션 벡터를 재사용하도록 개선(`rust/lattice-ingest/tests/vault_watch_bridge.rs` 종단 간 검증).
- 주장 단위 근거 검증 텔레메트리(`MessageClaimVerification`, `parseGrounding` 파싱, `frontend/src/features/brain/AnswerProof.tsx` + `BrainConversation.tsx`의 이중 언어 `ClaimVerificationStrip`)를 추가하여 주장 지지율(%), 인용 정밀도(%), 수치·극성 불일치, 대체된(`superseded`) 출처 유출, 기권 권고를 100% Vitest 커버리지로 노출.
- `frontend/src/features/brain/BrainIntelligencePanel.tsx`에 이중 언어 `ConsolidationEpistemicSummary`를 추가하여 `entity_resolution`(스캔 개체, 병합 클러스터, 미리보기 후보 / 적용된 `SAME_AS` 엣지)과 `temporal_timeline`(활성·과거·미도달 사실 및 활성 시간 모순 배지)을 100% Vitest 커버리지로 표시.
- `pip`, `npm`(루트 + `vscode-extension`), `cargo`(`rust` + `src-tauri`), `github-actions` 주간 의존성 모니터링을 위한 `.github/dependabot.yml` 추가.

## [13.3.0] - 2026-11-19 — Living Synthesis

### 추가됨
- `WorkerSeamClient::post_idempotent_compute` 및 `post_idempotent_compute_with_policy`(`rust/lattice-core/src/worker.rs`)를 추가하고 `/worker/parse`, `/worker/extract`, `/worker/embed`, `/worker/render/*` 전반(`enrich.rs`, `garden_api/process.rs`, `knowledge_graph_api/ingest.rs`, `query_embed.rs`, `tools/meta.rs`, `security_dashboard/export.rs`, `lattice-chat/src/{intents,turn,worker}.rs`)에 결정적 SHA-256 `x-lattice-idempotency-key` 재시도를 연결.
- `lattice_retrieval::grounding::verify_grounding_and_abstention`을 `assess_answer_grounding`(`rust/lattice-chat/src/helpers.rs`)에 연결하여 기존 근거 판정과 함께 `claim_verification` 텔레메트리 방출.
- `lattice_core::entity_resolution`과 `lattice_core::temporal::query_temporal_timeline`을 `BrainIntelligenceService::consolidate`(`rust/lattice-retrieval/src/brain_api/consistency.rs`)에, 비차단 `DebouncedWatchEngine` + `sync_document_incremental`을 `rust/lattice-ingest/src/local_files_api/watch_bridge.rs`에, `DurableWorkflowStore` 원자적 체크포인트를 `rust/lattice-platform/src/governance/workflow_designer/executor.rs`에 연결.
- `rust/lattice-core/src/graph_write/clock.rs`에 안전한 로컬 시간 래퍼(`local_wall_parts`, `local_iso_for`, `naive_local_secs`, `local_offset_for_naive_wall`)를 추가하고 `lattice-platform` 및 `lattice-retrieval`의 중복 `unsafe libc` 블록 6개를 제거(`rust/lattice-retrieval/Cargo.toml`에서 미사용 `libc` 의존성 삭제).

### 변경됨
- `rust/lattice-platform/src/`에 남아 있던 비테스트 `.unwrap()` 호출 9개를 모두 제거(전체 Rust 워크스페이스 비테스트 `.unwrap()` `0`건 달성).
- 마지막으로 남아 있던 800줄 초과 프로덕션 소스 파일(`rust/lattice-chat/src/{cloud/provider.rs,intents.rs,helpers.rs}` → `provider_tests.rs`, `intents_tests.rs`, `helpers_tests.rs`; `lattice_brain/graph/_kg_common/extraction.py` → `extraction_triples.py`)을 분할하여 Rust·Python·프론트엔드 전반에서 800줄 초과 비테스트 파일 `0`건 달성.

### 수정됨
- `latticeai/api/worker_resilience.py`의 병합 대기자(coalesced-waiter) 오류 처리(`504`/`503` JSON), 응답 스트리밍 본문 타임아웃 커버리지, `BaseException`/`asyncio.CancelledError` 시 `_inflight` 해제를 수정하고 `tests/unit/test_worker_resilience.py`에 회귀 테스트 추가.
- `rust/lattice-ingest/src/local_files_api/ingest.rs`의 나노초 임시 파일 충돌 위험(`{pid}-{nanos}-{seq}`) 및 `persist_structure_and_multimodal_overlay` 오류 묵살(`structure_overlay_warning`)을 수정하고, `docs/releases/RELEASE_NOTES_v13.2.1.md`의 부정확한 파일명 정정.

## [13.2.1] - 2026-11-19 — Living Synthesis

### 변경됨
- `lattice-auth`, `lattice-core`, `lattice-ingest`, `lattice-retrieval`, `lattice-agent`, `lattice-platform`, `lattice-host`의 고밀도 Rust 모듈을 기능 단위로 세분화.
- `latticeai/services/model_capability_registry.py`(`model_capability_types.py`, `model_capability_catalog.py`), `latticeai/api/worker_compute.py`(`worker_compute_render.py`), `frontend/src/features/brain/brainData.ts`(`brainDataReaders.ts`, `brainDataReadiness.ts`)를 완전한 재내보내기 호환성을 유지하며 모듈화.
- Rust(`lattice-agent`, `lattice-platform`, `lattice-host`), Python(`latticeai/core/vector_index/sidecar.py`), 프론트엔드(`BrainGraphLayer`, `BrainMemoryLayer`, `BrainRelationshipLayer`, `graphLayout`, `ProductCommandCenter` 등)에서 미참조 헬퍼·빌더·폐기된 UI 레이어를 제거하면서 100% Vitest 커버리지 유지.

### 수정됨
- `.github/workflows/ci.yml` 시각 회귀 테스트 설정에서 Ubuntu `t64` Chromium 공유 라이브러리 조회를 일괄 처리하고 `15s` 미러 타임아웃 및 `mirrors.ubuntu.com` 장애 조치를 적용.

## [13.2.0] - 2026-11-19 — Living Synthesis

### 추가됨
- 이중 시간 지식 타임라인 및 충돌 진화 분류(`rust/lattice-core/src/temporal.rs`: `valid_from`..`valid_until`, `recorded_at`/`superseded_at`, `query_temporal_timeline`, `TemporalEvolution` / `ComplementaryRefinement` / `ActiveContradiction`)와 비파괴·롤백 가능한 정규 개체 통합(`rust/lattice-core/src/entity_resolution.rs`: `EntityAliasBook`, 한국어 조사 제거, `SAME_AS` 엣지, `rollback_entity_consolidation`) 추가.
- 주장 단위 근거 검증, 대체된(`superseded`) 출처 유출 차단, fail-closed 이중 언어 기권(`rust/lattice-retrieval/src/grounding.rs`) 및 `LocalEmbeddingModel`(`lattice-local-hash-v1`) 기반 검색/생성 분리 RAG 벤치마크·모델 교체 불변성 평가(`rust/lattice-retrieval/src/rag_eval_grounded.rs`) 추가.
- 이벤트 기반 디바운스 파일시스템 감시(`rust/lattice-ingest/src/incremental_watch.rs`), 청크 단위 증분 재임베딩 및 파일 이동 재배치(`rust/lattice-ingest/src/incremental_sync.rs`), 구조화된 표·페이지·슬라이드·시트·캡션 및 선택적 로컬 OCR/비전 수집(`rust/lattice-ingest/src/document_structure.rs`, `local_files_api/ingest.rs`) 추가.
- 내구성 체크포인트 DAG 에이전트 워크플로우 실행 엔진(`rust/lattice-agent/src/kernel/workflow.rs`) 추가: 비순환 검증, 읽기 병렬 / 쓰기 직렬 웨이브, SHA-256 멱등성 원장 재생, 단계 도중 크래시 복구, 재시작 간 상수 시간 `WaitingApproval` 일시 중지/재개, 쓰기 전 파일 롤백 스냅샷, 브레인 `USED_BY_AGENT` / `GENERATED_BY` 출처 내보내기 지원.
- 옵트인 멱등 워커 심 재시도(`rust/lattice-core/src/worker.rs`: `WorkerSeamClient::post_idempotent_json`, `WorkerRetryPolicy`), 무상태 Python 연산 타임아웃 격리·멱등 재생 병합(`latticeai/api/worker_resilience.py`, `worker_profile.py`), 섹션 16 종단 간 제품 검증 스위트(`rust/lattice-host/tests/roadmap_section16_suite.rs`, 16.1–16.4) 추가.

### 변경됨
- `rust/lattice-core/src/db.rs` 쓰기 소유권 문서를 네이티브 Rust `GraphWriter` 단일 쓰기 소유권과 무상태 Python 연산 구조에 맞게 갱신.

### 수정됨
- `rust/lattice-chat/src/boundary.rs`에서 외부 클라우드 문맥 페이로드의 비밀 파일 출처(`.env`, `.env.*`, `.pem`, `.key`, `.p12`, `.pfx`, `id_rsa*`, `id_ed25519*`, `credentials.json`; 단 `.example`/`.sample`/`.template` 제외)를 차단하고, `onedoor.rs` 및 `admin/{audit,handlers}.rs`에서 그래프 상태의 `empty`, `ok`, SQL 오류 `unavailable`을 명확히 구분.

## [13.1.0] - 2026-11-18 — Living Synthesis

### 추가됨
- 스코프 지정 지식 그래프 이웃 멀티홉 합성(`rust/lattice-retrieval/src/neighborhood_synthesis.rs`, `GET`/`POST /api/graph/node` `include_reasoning=true`), 대화형 `GraphNodeInspector`, `MultiHopSynthesisView.tsx`의 홉/모순 필터 필·신뢰도 바·클릭 가능한 노드 이동, `DigitalBrainExplorer.tsx`의 모순 전용 필터 및 `/` + `Escape` 단축키, `BrainIntelligencePanel.tsx`의 대화형 모순 제안/해결(`ContradictionInspector.tsx`) 추가.
- 원클릭 **브레인에 저장** 어시스턴트 인사이트 승격(`BrainConversation.tsx`), 인라인 변경 제안 diff 검사 및 승인/거절(`InlineStagedProposals.tsx`), 문맥형 `pendingChatPrompt` 전달(`BrainHome.tsx`), `AgentStepTimeline.tsx` 실시간 활성 도구 표시, `SourceChunkModal`(`AnswerProof.tsx`) 원클릭 지식 그래프 점프 및 원본 시각 증거 모달 미리보기 추가.
- `VectorFreshnessNotice`(`BrainSignals.tsx`)의 실시간 `임베딩 완료 / 전체` 진행률 시각화 및 원클릭 **지금 인덱싱**(`POST /api/index/drain`), `InstallScreen.tsx`·`ModelsPanel.tsx`(`useLibraryModels.ts`)의 읽기 쉬운 바이트/파일 지표 및 협조적 `AbortController` + `unloadModel` 다운로드 취소, `CommandPalette.tsx`의 `⌘K` 지식 그래프 노드 포커스 및 빠른 언어/그래프 액션, `WorkspaceProfileSwitcher.tsx`의 워크스페이스 전환 시 라이브 쿼리 무효화 추가.

### 수정됨
- `rust/lattice-retrieval/src/brain_api/health.rs`(`GET /api/brain/vector-freshness`)에서 `stale_embedder` 상태를 보존해 네이티브 Rust 서버에서도 임베더 교체 복구 안내가 종단 간 동작하도록 수정, `AnswerProof.tsx`의 인라인 원본 이미지 동의 버튼 클릭 이벤트 전파 차단, `InstallScreen.tsx` 폴백 오류 포맷 현지화(한국어 모드 영어 누출 0건, 100% Vitest 커버리지).

## [13.0.0] - 2026-11-18 — Sovereign Synthesis

### 추가됨
- 멀티홉 지식 그래프 추론 체인 및 이웃 모순/대체 합성(`rust/lattice-retrieval/src/bm25/reasoning_paths.rs`, `graph_rag.rs`, `fusion.rs`)과 대화형 2-Hop 합성 UI(`MultiHopSynthesisView.tsx`, `Brain.tsx`, `latticeApi.hybridSearchGraphRag`, 100% Vitest 커버리지) 추가.
- `rust/lattice-platform/src/governance/change_proposals.rs`에 자동 역방향 `folder_reorganization` 되돌리기 제안(`is_undo`, `undo_proposal_id`, `tests/reversible_reorganization.rs`)과 `ReviewCard.tsx`의 1-클릭 되돌리기 + 롤백 배지 UI 추가.
- `rust/lattice-chat/src/{documents.rs,state.rs}`에 내구성 대화 문서 세션 영속화(`chat_document_sessions.json`)와 `rust/lattice-platform/tests/domain_boundaries.rs`의 정적 크레이트/도메인 계층 경계 강제 추가.

### 변경됨
- `OnceLock` 컴파일 비밀 마스킹을 `rust/lattice-core/src/redact.rs`로 승격하고, `rust/lattice-agent/src/seam/worker.rs`를 추출해 `kernel/`과 `tools/`가 `surface/`를 임포트하지 않도록 분리했으며, `http_reply.rs`를 통해 `modelops` → `adminops` 결합을 해소하고 `lattice-chat`을 표준 `lattice_agent::{kernel,parse,content,tools,seam}` 경로로 이관.
- `review_items` 변경과 `timeline` 추가를 단일 원자적 `WorkspaceOsStore` 트랜잭션(`update_state_with_review_event`, `try_update_state_with_review_event`)으로 통합하고, `lattice-auth::messages`를 `lattice_core::messages`로 일원화(`check_server_i18n.mjs`가 146개 Rust 메시지 검증), `frontend/src/api/client.ts`(`streaming.ts`, `transfers.ts`)와 `src-tauri/src/backend.rs`(`backend_tests.rs`) 분할.
