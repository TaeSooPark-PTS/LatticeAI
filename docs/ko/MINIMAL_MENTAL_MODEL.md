[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../MINIMAL_MENTAL_MODEL.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](MINIMAL_MENTAL_MODEL.md)

# 첫 30분에 이해하는 Lattice AI

현재 릴리스: **15.9.0 — Lean 28-Crate Core & Native Engine**.

## 1. 네이티브 Rust 호스트, 엔진 및 선택적 MLX 워커

28개 크레이트 Rust 워크스페이스의 진입점인 `lattice-host`부터 살펴보세요. Rust 호스트는 제품 API와 웹 스튜디오를 제공하고, 요청 정책을 적용하며, 작업 공간 상태를 소유합니다. 또한 ONNX Runtime 텍스트·이미지 임베딩 및 재랭킹과 네이티브 Whisper 음성 전사를 직접 실행하고, `lattice-backends`를 통해 `llama-server` 또는 opt-in 네이티브 `lattice-engine` 사이드카(`LATTICEAI_NATIVE_ENGINE=1`)로 로컬 GGUF 모델을 기동합니다. Apple Silicon에서는 MLX 추론에 한해 선택적 Python `latticeai.worker_app` 사이드카를 루프백으로 호출합니다. Python 워커가 꺼져 있어도 호스트는 문서 수집과 하이브리드 검색을 모두 실행할 수 있습니다. [아키텍처](ARCHITECTURE.md)

## 2. 단일 쓰기 지식 그래프

그래프 변경은 `GraphWriter`를 통해 처리합니다. 호스트는 쓰기를 직렬화하고, 커밋된 그래프와 파생 뷰를 동기화합니다. 세대 에포크는 현재 활성 그래프 세대를 식별합니다. 복원이나 재투영으로 세대가 바뀌면 해당 세대에 묶인 상태를 다시 사용하기 전에 갱신하세요. [그래프 스키마](kg-schema.md) · [하위 시스템](architecture-overview.md)

## 3. PermissionMode와 NetworkBoundary

`PermissionMode`는 작업 공간에서 에이전트가 할 수 있는 일을 제어합니다. 기본값인 `strict`는 민감한 작업에 승인 절차를 적용하고, 기존 파일 편집을 검토 제안으로 등록합니다. `trusted`는 일반 편집을 자동으로 적용할 수 있고, 파괴적 작업에는 승인 절차를 유지합니다. `bypass`는 감사 로그를 기록하면서 작업 공간의 파괴적 작업을 허용합니다. `NetworkBoundary`는 외부 네트워크 접근을 별도로 제어합니다. 기본값은 `local_only`입니다. [권한 모드](PERMISSION_MODE.md) · [보안](SECURITY.md)

## 4. 제안 우선과 검토 센터

`strict` 모드에서는 기존 사용자 콘텐츠의 편집과 삭제를 제안으로 등록합니다. 사용자는 검토 센터에서 변경 내용을 확인하고 승인하거나 거절할 수 있습니다. 승인하면 검토한 변경이 적용됩니다. 검증할 수 없었던 에이전트 실행 결과도 검토 센터에서 확인할 수 있습니다. [신뢰 모델](TRUST_MODEL.md)

## 5. 적응형 에이전트 하네스

호스트는 선택한 모델이 동작 형식을 얼마나 잘 따르는지 시험하고, 그 결과에 따라 `standard`, `compact`, `guided` 중 하나를 고릅니다. 모든 프로필은 동일한 도구 권한과 결과 검증을 사용합니다. 루프 추적에는 모델 호출, 형식 교정, 도구 실행 결과, 재시도가 기록됩니다. [하위 시스템](architecture-overview.md) · [하네스 벤치마크](ADAPTIVE_HARNESS_BENCHMARK.md)
