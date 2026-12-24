[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../FEATURE_STATUS.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](FEATURE_STATUS.md)

# Lattice AI 기능 현황 (v16.0.0)

현재 릴리스: **16.0.0 — Spatial Intelligence Studio**.

| 기능 | 현재 가능한 일 |
| --- | --- |
| 파일, 폴더, 메모 추가 | 순수 Rust `.hwpx`·`.hwp` 5.0을 포함한 37개 문서 확장자를 파일당 32 MB까지 감시·수집하고, 레거시 50,000자 절단 없이 최대 4,000,000자까지 본문을 추출합니다. 폴더 감시가 변경을 감지하고, 사라진 파일의 검색 기록을 정리하려면 확인이 필요합니다. 중단된 폴더 가져오기는 처음부터 다시 하지 않고 마지막으로 저장된 페이지부터 이어 갑니다. PDF는 페이지마다 텍스트·스캔·혼합·빈 페이지로 분류하며(중첩 폼 객체 안의 글자와 깨진 글리프 포함), 스캔 페이지는 설정된 OCR 공급자로 보냅니다. 앱에 OCR 엔진은 포함되지 않습니다. |
| 키워드, 하이브리드, 그래프 검색 | 키워드 검색은 네이티브 호스트에서 실행됩니다. 하이브리드 검색은 키워드, 임베딩, 그래프 결과를 함께 쓸 수 있습니다. Global GraphRAG는 그래프 커뮤니티를 검색합니다. |
| 출처가 있는 대화 | 지원하는 모델을 연결하면 자료에 대해 질문할 수 있습니다. 답변에 인용이 표시되며, 근거가 충분하지 않으면 답변을 보류할 수 있습니다. |
| 기억과 3D 공간 탐색기 | 출처를 살펴보고 Blender 5.3.1 프로시저럴 PBR `.glb` 7종, 6종 카메라 프리셋, 커뮤니티 헐, 실시간 채팅 `event: retrieval_edges` SSE 빔으로 구동되는 결정적 3D 지식 그래프를 탐색합니다. 영구 공간 북마크를 저장하고 순수 Rust `.glb` 또는 OS 강제 샌드박스 Blender 5.3.1 `.blend` 장면을 내보낼 수 있으며(`/api/spatial/*`), Chronicle에서 시간에 따른 변화를 추적합니다. 하네스 기억의 승격과 대체는 자동으로 적용되지 않고 검토 대기열에서 기다립니다. 저장한 컬렉션은 지난 실행 이후 무엇이 바뀌었는지 알려 줍니다. |
| 문서 생성 | Rust가 DOCX, XLSX, PPTX, PDF를 생성합니다. 통합 문서에는 여러 시트, 정확한 고정소수점 값, 근거(Evidence) 시트를 담을 수 있습니다. 기존 파일 수정·삭제는 변경 제안을 거칩니다. |
| 예시로 업무 가르치기 | **작업 → 레시피 → 가르친 업무**(`TaughtTaskStudio`)에서 버전이 붙은 업무 명세를 직접 생성·조회·개선합니다. 소유자 교정으로 일반화 규칙(숫자 단위·ISO 날짜·경칭·소유자 인용)을 초안 생성하고, 규칙은 시험 사례를 통과해야 활성화되며, 실행은 판을 고정하고 이전 활성 판으로 되돌릴 수 있습니다. 근거 없는 칸은 ‘미정’으로 남고, 난독화된 한/영 문서 속 지시는 규칙으로 채택되지 않습니다. 활성 규칙은 에이전트·하네스·MCP의 `skill.*` 도구입니다. |
| ‘만약에’ 계산과 숫자 | **작업 → 워크플로우**(`WhatIfPanel`)와 `/api/brain/whatif`가 정확한 십진수로 분기점과 순위를 계산하고 시나리오를 저장·불러오며, 단위·통화가 맞지 않으면 계산을 유보합니다. 근거 확인은 천 단위 쉼표, `만`·`억` 같은 한글 단위, 회계식 음수를 정규화하고 계산 영수증을 근거로 인정합니다. |
| 워크플로우와 에이전트 | 워크플로우 스튜디오에서 흐름을 편집하고 실행 기록을 살펴볼 수 있습니다. 런타임은 실행 상태 저장, 승인 대기, `WorkerClient::llm`과 공유 블랙보드를 통한 실시간 로컬 모델 멀티 에이전트 실행(역할마다 `live`, `mock`, `unavailable`, `error`를 표시하며, 모델이 없으면 결과를 흉내 내지 않고 `unavailable`로 멈추고, 실시간 역할의 근거를 인용한 실시간 검증 역할만 실행을 완료할 수 있음)을 지원합니다. 내구 실행은 완료 단계·열린 질문·근거·승인 영수증을 체크섬으로 묶은 체크포인트로 다른 모델에 넘길 수 있습니다. 약한 모델에는 빠진 인자를 지어내지 않고 거부하는 번호 메뉴 도구 모드를 씁니다. |
| 로컬 모델과 클라우드 모델 | 기본 실행 환경은 로컬입니다. 클라우드는 명시적 옵트인으로 활성화되며, OS 키체인 및 `0600` 원자적 폴백 기반 웹 스튜디오 API 키 설정(`POST/DELETE /api/cloud/config`)과 [외부 전송과 워크스페이스 제어](TRUST_MODEL.md)가 적용됩니다. |
| 다른 도구에서 가져오기 | 로컬 Obsidian 보관소, Notion 내보내기, Git 로그, 내보낸 메일·일정 파일을 가져올 수 있습니다. |
| 이미지, 오디오, 동영상 | 직접 켜서 사용합니다. OCR, 이미지 인식, 음성 전사, 동영상 처리에는 해당 모델이나 도구 설정이 필요합니다. |
| 백업과 워크스페이스 | 데이터는 SQLite에 저장되며 암호화된 `.latticebrain` 파일로 백업과 복원이 가능하고, 이제 내구 워크플로·하네스 기억 데이터베이스와 장부 행 수도 함께 담습니다. 공유 워크스페이스에 올린 자료는 비공개로 지정할 수 있으며 기본 공개 범위는 해당 워크스페이스이고, 비공개 자료의 구조 노드도 비공개로 유지됩니다. |
| 코드 실행 샌드박스 | 에이전트 코드는 운영체제 샌드박스가 강제될 때만 실행됩니다. macOS는 Seatbelt, Linux는 bubblewrap과 seccomp-bpf, Windows는 Job Object와 실행별 AppContainer를 사용합니다. 하네스는 격리할 수 없는 실행을 거부하며, `GET /harness/status`가 준비 상태를 보고합니다. [코드 샌드박스](SANDBOX.md)를 참고하세요. |
| 엔진 켜기/끄기 및 로컬 추론 | `mlx`, `llama_cpp`, `ort`, `whisper`, `pdfium` 엔진의 메모리 사용량을 보고 켜거나 끌 수 있으며, Rust 하네스(`ExecContext`, `InferenceGateway`, 봉인 `HarnessRouter`)가 기본 활성화됩니다. 로컬 `llama.cpp`는 `1.1.1`(빌드 `12977`), 하드웨어 실측 `FitPlanner`(`POST /models/fit`), **Muse Glimmer 1.5 (30B, Apache 2.0)** + **DFlash-2** 투기 디코딩(실행 중인 `llama-server`가 `--spec-type draft-dflash2`를 제공할 때) 및 `MmprojCompatCache` 자동 1회 텍스트 폴백, 밀집 모델 `ngram-simple` 투기 디코딩, 멀티모달 Qwen4 35B A3B(Engram SSD 지연 오프로드·분할 GGUF 필터·헤더 검증 동반 `--lora`), `lattice-engine` FFI 사이드카를 지원합니다. 네이티브 `ChatWorker`는 Python 워커 없이 `NativeRuntime`으로 직접 라우팅됩니다. 선택적 MLX 워커는 `mlx_lm` 프롬프트 캐시(M5 웜 TTFT p50 −58.8%), `mlx_vlm` APC, 전체 샘플러를 지원합니다. llama.cpp나 vLLM의 마지막 모델을 내리거나 호스트를 종료하면 호스트가 띄운 서버 프로세스도 종료됩니다. |
| 앱과 연동 | 제한된 루프백 포트 폴백(`127.0.0.1:4825..=4834`)을 갖춘 Apple Silicon(`.dmg`) 및 Windows x64(NSIS `.exe` · `.msi`) 데스크톱 앱, 로컬 웹 스튜디오, SHA-256 검증 `npm install -g ltcai` CLI, VS Code 및 브라우저 확장, 네이티브 MCP를 제공합니다. |

구현은 [아키텍처](ARCHITECTURE.md)와 [39개 크레이트 역할 및 변경 영향도 가이드](CRATE_MAP.md), 하드웨어와 엔진 요구 사항은 [모델 가이드](MODEL_POLICY.md), 개발 계획은 [로드맵](ROADMAP.md)을 참고하세요.

## 16.0.0 구현 경계

Rust 워크스페이스는 6개 강제 계층의 39개 크레이트로 책임을 명확히 분리합니다([`docs/ko/CRATE_MAP.md`](CRATE_MAP.md)). `lattice-engine`은 네이티브 모델 실행, `lattice-backends`는 모델 수명 주기·`POST /models/fit`·DFlash-2·`MmprojCompatCache`, `lattice-harness`는 정책 기반 실행 조정, `lattice-render::spatial::glb`는 외부 의존성 없는 바이너리 glTF 내보내기, `lattice-host::gateway::spatial`은 OS 강제 샌드박스 Blender 5.3.1 `.blend` 내보내기를 포함한 12개 `/api/spatial/*` 라우트를 담당합니다. 웹 스튜디오는 10개 전면 개편 화면과 백엔드-프런트엔드 100% 패리티를 제공합니다. 미배포 16.1.0 작업에서 Brain 저장소는 `KG_DB_FORMAT_VERSION = 5`로 올라가며, 16.0.0 저장소는 검증한 사본을 만든 뒤에 업그레이드합니다. 업그레이드 전에 호스트를 종료하고 전체 데이터 디렉터리를 백업하며 롤백을 위해 이전 설치 파일과 백업을 보관하세요.
