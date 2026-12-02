[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../FEATURE_STATUS.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](FEATURE_STATUS.md)

# Lattice AI 기능 현황 (v15.3.1)

현재 릴리스: **15.3.1 — Native Runtime, Living Studio**.

| 기능 | 현재 가능한 일 |
| --- | --- |
| 파일, 폴더, 메모 추가 | 문서와 로컬 폴더를 가져옵니다. 폴더 감시가 변경을 감지하고, 사라진 파일의 검색 기록을 정리하려면 확인이 필요합니다. |
| 키워드, 하이브리드, 그래프 검색 | 키워드 검색은 네이티브 호스트에서 실행됩니다. 하이브리드 검색은 키워드, 임베딩, 그래프 결과를 함께 쓸 수 있습니다. Global GraphRAG는 그래프 커뮤니티를 검색합니다. |
| 출처가 있는 대화 | 지원하는 모델을 연결하면 자료에 대해 질문할 수 있습니다. 답변에 인용이 표시되며, 근거가 충분하지 않으면 답변을 보류할 수 있습니다. |
| 기억과 Brain Explorer | 출처를 살펴보고 2D 또는 3D 그래프를 탐색하며 Chronicle에서 시간에 따른 변화를 볼 수 있습니다. |
| 문서 생성 | Rust가 DOCX, XLSX, PPTX, PDF를 생성합니다. 기존 파일 수정·삭제는 변경 제안을 거칩니다. |
| 워크플로우와 에이전트 | 워크플로우 스튜디오에서 흐름을 편집하고 실행 기록을 살펴볼 수 있습니다. 런타임은 실행 상태 저장, 승인 대기, 역할별 멀티 에이전트 실행을 지원합니다. |
| 로컬 모델과 클라우드 모델 | 기본 실행 환경은 로컬입니다. 클라우드를 활성화하면 [외부 전송과 워크스페이스 제어](TRUST_MODEL.md)가 적용됩니다. |
| 다른 도구에서 가져오기 | 로컬 Obsidian 보관소, Notion 내보내기, Git 로그, 내보낸 메일·일정 파일을 가져올 수 있습니다. |
| 이미지, 오디오, 동영상 | 직접 켜서 사용합니다. OCR, 이미지 인식, 음성 전사, 동영상 처리에는 해당 모델이나 도구 설정이 필요합니다. |
| 백업과 워크스페이스 | 데이터는 SQLite에 저장되며 암호화된 `.latticebrain` 파일로 백업과 복원이 가능합니다. 공유 워크스페이스에 올린 자료는 비공개로 지정할 수 있으며 기본 공개 범위는 해당 워크스페이스입니다. |
| 코드 실행 샌드박스 | 에이전트 코드는 운영체제 샌드박스가 강제될 때만 실행됩니다. macOS는 Seatbelt, Linux는 bubblewrap과 seccomp-bpf, Windows는 Job Object와 실행별 AppContainer를 사용합니다. 하네스는 격리할 수 없는 실행을 거부하며, `GET /harness/status`가 준비 상태를 보고합니다. [코드 샌드박스](SANDBOX.md)를 참고하세요. |
| 엔진 켜기/끄기 | `mlx`, `llama_cpp`, `ort`, `whisper`, `pdfium` 엔진의 메모리 사용량을 보고 켜거나 끌 수 있습니다. 엔진을 로드하는 동안에도 상태 조회가 바로 응답하며, 토글에 실패하면 다시 시도할 수 있는 조치 안내가 열립니다. |
| 앱과 연동 | Apple Silicon(`.dmg`) 및 Windows x64(NSIS `.exe` · `.msi`) 데스크톱 앱, 로컬 웹 스튜디오, CLI, VS Code 및 브라우저 확장, 네이티브 MCP를 제공합니다. |

구현은 [아키텍처](ARCHITECTURE.md), 하드웨어와 엔진 요구 사항은 [모델 가이드](MODEL_POLICY.md), 개발 계획은 [로드맵](ROADMAP.md)을 참고하세요.
