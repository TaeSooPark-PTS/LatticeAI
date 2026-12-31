[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../OPERATIONS.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./OPERATIONS.md)

# Lattice AI — 운영 가이드 (v16.2.0)

> **상태: 정본 (16.2.0)** — 현재 릴리스와 동기화됩니다. 아래 저장소 구조는
> 초기 노드별 Markdown 그래프가 아니라 SQLite 라이브 Brain 스토어와 워크스페이스
> 스코핑을 반영합니다.

## 1. 데이터 파일 위치

| 파일 | 용도 |
|------|------|
| `~/.ltcai/users.json` | 사용자 계정 (scrypt 해시 저장) |
| `~/.ltcai/knowledge_graph.sqlite` | Brain 라이브 스토어 — Knowledge Graph 노드/엣지/청크, 대화 히스토리, 프로비넌스 (`workspace_id` 스코프) |
| `~/.ltcai/knowledge_graph_blobs/` | 업로드 원본/blob 저장소 |
| `~/.ltcai/cag.sqlite` | 바뀌지 않은 질문에 다시 쓸 수 있는 답변. 호스트를 멈춘 상태에서 지워도 됨 |
| `~/.ltcai/backups/pre-upgrade/` | 업그레이드 전에 만든 Brain 저장소의 검증된 사본(최신 세 개) |
| `~/.ltcai/vault/` | 암호화한 데이터 폴더의 잠긴 키와 백업 설정. 폴더와 함께 복사해야 합니다 |
| `~/.ltcai/capsules/` | 다른 폴더를 고르지 않았을 때 암호화 백업이 저장되는 곳 |
| `~/.ltcai/audit.json` | 감사 로그 (agent 실행, 사용자 변경 등) |
| `~/.ltcai/chat_history.json` | 레거시 대화 히스토리 — 최초 1회 SQLite로 idempotent 임포트 후 미사용 |
| `~/ltcai-agent/` | Agent workspace 기본 베이스 경로 — 인증 시 서버 측 `IsolatedRootSpec` 으로 사용자/테넌트/워크스페이스별 격리 |
| `~/.ltcai/agent_runs/` | 승인 대기 중인 에이전트 런 (재시작 생존, 토큰은 해시로만 저장) |
| `~/.ltcai/project_sessions/` | 프로젝트 세션 (v9.9.6) — 프로젝트가 만든 파일, 남은 할 일, 마지막 검증 결과 |
| `~/.ltcai/local_model_discovery.json` | 로컬 모델 허브 탐색 설정(`custom_dirs` 및 기본 꺼짐 `include_downloads`; `LATTICEAI_MODEL_DIRS`, `LATTICEAI_ALLOW_DOWNLOADS_MODELS`, `LATTICEAI_MAX_LOCAL_MODELS`와 함께 동작) |

## 2. 백업 및 복구

### 2.1 전체 백업
```bash
tar -czf ltcai-backup-$(date +%Y%m%d).tar.gz ~/.ltcai ~/ltcai-agent
```

### 2.2 복구
```bash
tar -xzf ltcai-backup-YYYYMMDD.tar.gz -C ~
```

인앱 백업(`.latticebrain` / `VACUUM INTO` 스냅샷)은 암호화·무결성 검증이 완료된
이식 경로이며(**RFC 7914 scrypt 또는 X25519 + HKDF-SHA256 + SHA256-CTR/HMAC-SHA256**,
`export` / `inspect` / `verify` / `restore` dry-run·`confirm` / `import` 지원),
**v12.0.0부터 즉시 반영됩니다 — 복원 뒤 재시작이 필요 없습니다.** 스토어가
세대(generation) 에폭을 들고 있어서, 복원이 에폭을 올리면 이전 세대에서
열린 풀 커넥션은 다음 체크아웃에서 낡은 것으로 판정되어 닫히고, 그다음
읽기는 복원된 바이트를 봅니다.

복원 도중 앱이나 컴퓨터가 멈추면 다음에 시작할 때 데이터 폴더를 읽기 전에
복원을 되돌립니다. DB, 보조 파일, 첨부 파일이 복원 전 상태로 돌아갑니다. 그 뒤
복원을 다시 실행하세요. 되돌리기도 실패하면 반만 복원된 데이터를 쓰지 않도록
호스트가 이유를 알리고 시작하지 않습니다. 디스크 공간이나 데이터 폴더 접근
권한을 확보한 뒤 다시 시작하세요.

SQLite 라이브 DB 옆에 생성되는 일시 WAL/SHM 파일(`*.db-wal`, `*.db-shm`) 및
`/scratchpad/` 검증 출력은 `.gitignore` 로 제외되어 저장소에 커밋되지 않습니다.

삭제된 파일 정리 및 단건 노드 삭제도 일관되게 통합되었습니다:
`POST /api/ingestion/folder/prune` 는 `confirm` 없이 dry-run을 반환하고,
`confirm` 시 `delete_document_tree` 를 통해 서브트리를 제거합니다. 단건
`GraphWriter::delete_node` 역시 동일한 `delete_node_subgraph` 경로를 사용해
양방향 엣지(`PART_OF` 포함), 청크, 벡터, 고아 `Source` 노드, BM25 통계,
프로비넌스를 함께 정리합니다. 어느 경로도 디스크의 원본 파일을 지우지 않습니다.

### 2.3 히스토리만 초기화
```bash
rm ~/.ltcai/history.json
```

### 2.4 감사 로그 보관 (90일 보관 예시)
```bash
# crontab -e 에 추가
0 2 * * * find ~/.ltcai -name "audit*.json" -mtime +90 -delete
```

## 3. 로그 관리

서버 로그는 stdout/stderr로 출력됩니다. systemd 환경에서는 journald가 관리합니다.

### 3.1 로그 확인
```bash
# systemd 사용 시
journalctl -u ltcai -f

# 직접 실행 시 파일로 redirect
ltcai serve > /var/log/ltcai.log 2>&1
```

### 3.2 로그 보관
`logrotate` 예시 (`/etc/logrotate.d/ltcai`):
```
/var/log/ltcai.log {
    daily
    rotate 30
    compress
    missingok
    notifempty
}
```

## 4. 감사 로그 이벤트 유형

| `event_type` | 발생 시점 |
|------------|-----------|
| `login` | 로그인 성공/실패 |
| `user_update` | 관리자가 사용자 수정 |
| `user_delete` | 관리자가 사용자 삭제 |
| `history_delete` | 대화 히스토리 삭제 |
| `agent_exec` | Agent가 medium/high risk 도구 실행 |
| `agent_blocked` | Agent가 시스템 경로 쓰기 시도하여 차단됨 |
| `model_load` | 모델 로드 |
| `model_switch` | 모델 전환 |
| `device_sync_changed` | 관리자가 연결된 기기, 공유, 중계 서버 변경 |
| `device_work` | 다른 기기가 색인 계산을 처리함 (영수증 포함) |

### 4.1 감사 로그 조회
```bash
python3 -c "
import json, os
events = json.load(open(os.path.expanduser('~/.ltcai/audit.json')))
for e in events[-20:]:
    print(e['timestamp'], e['event_type'], e.get('user_email',''))
"
```

## 5. 사용자 관리

### 5.1 첫 번째 사용자 (admin) 생성
서버 첫 실행 시 `/register` API 또는 웹 UI를 통해 등록합니다.  
최초 등록 사용자는 자동으로 `admin` 역할이 부여됩니다.

### 5.2 사용자 목록 확인 (admin 전용)
```
GET /admin/users
Cookie: session_id=<admin-session>
```

### 5.3 비밀번호 정책
- 최소 8자
- scrypt 해시로 저장
- 평문은 저장되지 않음

## 6. 업그레이드 마이그레이션

### 6.1 npm 패키지 업그레이드
```bash
npm install -g ltcai@latest
```

### 6.2 PyPI 패키지 업그레이드
```bash
pip install --upgrade ltcai
```

### 6.3 데이터 마이그레이션 주의사항
- `users.json` 스키마 변경 시: 서버가 자동으로 누락 필드를 기본값으로 보완합니다.
- 대화 히스토리: SQLite 라이브 스토어에 저장됩니다. 레거시 `chat_history.json`은
  최초 실행 시 1회 idempotent 임포트된 뒤 사용되지 않습니다.
- `knowledge_graph.sqlite` Knowledge Graph: SQLite 스키마 마이그레이션은 부팅 시
  적용되며 읽기 호환성/롤백/동등성 테스트로 보호됩니다.

### 6.4 14.2.0 업그레이드
- 임베더가 바뀌면 `reindex_required`가 보고됩니다.
- 14.2.0에서 도입된 `auto` 임베딩 제공자와 `ltcai[rag]` extra는 이후 제거되었습니다. 현재 모델 설정은 6.5를 참고하세요.
- 기존 문서는 다음 동기화 때 한 번 다시 임베딩됩니다. 파괴적 마이그레이션은 없습니다.
- 새 검색 설정 전체는 [14.2.0 릴리스 노트](./releases/RELEASE_NOTES_v14.2.0.md#환경-변수)를 참고하세요.

### 6.5 네이티브 ONNX 검색 및 재랭킹 (15.1.0)
- torch, torchvision, sentence-transformers, transformers는 더 이상 설치하거나 사용하지 않으며 `rag` pip extra도 없어졌습니다. 텍스트 임베딩과 cross-encoder 재랭킹은 `lattice-host`에서 ONNX Runtime으로 네이티브 실행됩니다.
- 모델은 `POST /harness/models/setup`으로 한 번 설치합니다. `<data dir>/models`에 저장되며 질의 시점에는 다운로드하지 않습니다.
- `LATTICEAI_HARNESS_EMBEDDING=native|http|off`로 임베딩 경로를, `LATTICEAI_ONNX_PROVIDER=auto|cpu`로 ONNX 실행 제공자를 선택합니다. 명시적인 `LATTICEAI_EMBEDDING_PROVIDER=hash|ollama|openai`는 네이티브에서 계속 동작합니다.
- 제거된 설정: `LATTICEAI_RERANKER`, `LATTICEAI_RERANKER_MODEL`, `LATTICEAI_EMBEDDING_CUSTOM_TARGET`, 그리고 `LATTICEAI_EMBEDDING_PROVIDER`의 `auto`, `huggingface`, `mlx`, `custom` 값.
- 네이티브 벡터 인덱스 ID는 `onnx:<name>:<dim>`입니다. 다른 모델이 쓴 벡터는 오래된 것(`needs_reindex`)으로 보고되며 섞이지 않습니다. 모델을 바꾼 뒤에는 재인덱싱하세요.
- 모델이 설치되지 않았으면 검색은 BM25/키워드만 사용하고 `unavailable`을 보고합니다(재랭크 사유 `rerank_unavailable`, 질의 임베딩 `query_embed_unavailable`).
- 이미지 검색은 네이티브로 동작합니다. `vision` 모델(이미지 인코더 `model.onnx`, 텍스트 인코더 `text_model.onnx`, `tokenizer.json`, 그리고 `size`, `resize` = `shortest_edge_crop`(CLIP) 또는 `squash`(SigLIP), `mean`, `std`를 담은 `image` 블록)을 `POST /harness/models/setup`으로 설치합니다. 모든 파일은 설치 시와 로드 시 SHA-256으로 검증됩니다. 이후 `POST /harness/images/index`(base64 이미지, 요청당 최대 16개, 개당 20 MiB), `POST /harness/images/search`(`query` 텍스트 또는 `image`), `POST /harness/images/remove`를 사용하고, `GET /harness/images/status`가 모델과 인덱스 크기를 보고합니다. 비전 모델이 없으면 이 라우트는 `503 vision_model_unavailable`을 반환하며 아무것도 다운로드하지 않습니다.
- 15.2.0부터 네이티브 ONNX 이미지 캡셔닝과 텍스트-이미지 생성을 지원합니다. `GET /harness/models/recommended`와 `GET /harness/modalities`로 추천 모델과 모달리티 준비 상태를 확인하고, `POST /harness/models/setup`(`GET /harness/models/setup/progress`로 실시간 진행률 조회, `POST /harness/models/setup/cancel`로 취소)으로 SHA-256 검증을 거쳐 `caption` 또는 `image_gen` 모델을 설치하세요. 설치 후 `POST /harness/images/caption`과 `POST /harness/images/generate`(상태는 각 `/status`)를 사용할 수 있습니다. 모델이 없으면 질의 시 다운로드하지 않고 추천 모델 목록을 포함한 구조화 `ActionableError`(`caption_model_unavailable`, `image_gen_model_unavailable`)를 반환합니다.
- Python 워커는 더 이상 `POST /worker/embed`, `POST /worker/rerank`, `GET /api/embeddings/status`를 제공하지 않습니다. 마지막 경로는 `lattice-retrieval`이 네이티브로 제공합니다. 워커 허용 목록은 `GET /health`, `GET /mlx/sysinfo`, `POST /mlx/{load,unload,generate,stream}`의 6개 라우트입니다.

### 6.6 코드 샌드박스 사전 요구 사항 (15.3.1)
- 모든 `sandbox_exec` 실행은 하네스를 거치며, 플랫폼 백엔드가 격리할 수 없는 실행은
  거부합니다(`sandbox_denied`). 업그레이드 후 `GET /harness/status`의
  `sandbox.ready`와 `sandbox.unmet`을 확인하세요.
- Linux: `bwrap`이 `/usr/bin/bwrap`, `/bin/bwrap`, `/usr/local/bin/bwrap` 중 한 곳에
  있도록 `bubblewrap`을 설치하고 비특권 사용자 네임스페이스를 허용하세요. Ubuntu 24.04
  이상에서는 AppArmor가 이를 막을 수 있습니다(`kernel.apparmor_restrict_unprivileged_userns`).
  `bwrap`이 샌드박스를 만들지 못하면 실행이 실패하며, 샌드박스 없이 실행하는 대체 경로는
  없습니다. seccomp-bpf 필터는 항상 적용됩니다.
- Windows: 실행마다 `lattice.sandbox.<실행 ID>` AppContainer 프로필을 만들었다가
  삭제하고, 그동안 해당 컨테이너에 워크스페이스 루트 접근 권한을 부여합니다. 실행 파일은
  `ALL APPLICATION PACKAGES`가 읽을 수 있거나 워크스페이스 루트 안에 있어야 합니다.
- Linux와 Windows 백엔드는 호스트 허용 목록을 강제할 수 없으므로
  `NetworkPolicy::Allowlist`는 거부합니다.
- 자세한 내용: [코드 샌드박스](SANDBOX.md).

### 6.7 15.4.0으로 업그레이드
- 스키마 변경은 모두 추가형입니다. `task_specs`, `task_spec_revisions`,
  `task_spec_events`, `whatif_scenarios`, `collection_runs`, `memory_reviews`와
  `ingestion_jobs`의 `plan_json`, `cursor`, `cursor_path` 열은 처음 사용할 때
  만들어지며 기존 행은 다시 쓰지 않습니다.
- 폴더 가져오기는 이제 16개 파일마다 체크포인트를 남깁니다. 충돌이나 재시작 뒤에는
  `POST /api/ingestion/jobs/{job_id}/resume`으로 마지막 완료 경로부터 이어 가세요. 15.4.0 이전에
  만든 작업은 `not_resumable`로 보고됩니다.
- `.latticebrain` 백업에 `durable_workflows.sqlite`와 `harness_memory.sqlite`가
  포함됩니다. 교체 복원은 바꾸기 전에 라이브 사본을
  `<데이터 디렉터리>/sidecar_backups/<이름>.pre-restore-<시각>`에 저장합니다. 필요 없어진
  스냅샷은 직접 지우세요.
- `ltcai`는 Apple Silicon에서 `LATTICEAI_ENABLE_MLX=1`일 때만 Python MLX 환경을
  만듭니다. 다른 기기에서는 워커를 직접 고정하지 않았다면
  `LATTICEAI_WORKER_MODE=disabled`로 설정합니다.
- llama.cpp나 vLLM의 마지막 모델을 내리면 이제 호스트가 띄운 서버 프로세스도
  종료되며, 다음 로드 때 다시 시작됩니다.
- 하네스 기억 승격은 검토 대기열에서 기다립니다. 대기 중인 항목은 승인되기 전까지
  회상 결과를 바꾸지 않습니다.

### 6.8 하네스 기본값과 모델 엔진 설정

- 하네스는 이제 기본으로 시작합니다. `LATTICEAI_LEGACY_INFERENCE=1` 또는 `LATTICEAI_HARNESS=0`으로 끌 수 있으며, 이 스위치는 한 릴리스 동안 유지합니다. 켜져 있는 동안 `/agent/llm`과 문서 추출은 추론 관문을 거치며, 관문은 반복 루프를 감지하면 샘플링을 조정해 한 번 다시 시도합니다.
- `/host/metrics`는 네이티브 런타임(`surface="runtime"`)과 채팅(`surface="chat"`)의 `lattice_inference_calls_total{surface, path}`를 보고합니다. 하네스가 켜져 있으면 모든 호출이 `path="gateway"`로 집계됩니다. `path="direct"`가 0이 아니면 하네스가 꺼져 있거나 관문을 건너뛴 호출이 있다는 뜻입니다. MLX 모델에 보낸 이미지 질문과 CLI로 로그인한 클라우드 제공자(`cli_oauth`)도 포함됩니다.
- `/host/metrics`는 `lattice-base::resource::tasks`로 시작한 백그라운드 작업(예: `chat.answer`, `ingest.watch`, `harness.run`, `sandbox.io`)의 `lattice_tasks_live{name}`과 `lattice_tasks_started_total{name}`도 보고합니다. `live` 값이 계속 늘면 끝나지 않는 작업이 있다는 뜻입니다. 스레드는 프로파일러와 충돌 보고서에 `lattice-<이름>`으로 나타납니다.
- `/host/health`, `/host/metrics`, 정적 셸 자산을 뺀 모든 HTTP 응답에는 요청 `ExecContext`의 ID인 `x-lattice-run-id`가 붙습니다. 문제를 보고할 때 이 값을 함께 알려 주세요. `/host/metrics`는 `lattice_http_exec_contexts_total{scope="created"|"exempt"|"cancelled"}`와 `lattice_http_exec_contexts_live`를 보고합니다. `cancelled`는 클라이언트가 마지막 프레임 전에 버린 응답 수이며, 그런 요청 아래의 채팅 차례는 생성을 멈춥니다. 클라이언트는 `x-lattice-priority: agent` 또는 `background`로 요청 우선순위를 낮출 수 있지만, 어떤 헤더로도 높일 수는 없습니다.
- 처음 시작할 때 호스트는 데이터 디렉터리의 `agent_profile_probe.json`과 `backend_profile_probe.json`을 `capability_store.json`으로 복사합니다. 이전 파일은 계속 읽을 수 있습니다.
- llama.cpp는 빈 루프백 포트와 실행별 API 키로 시작합니다. 8080 포트에 기대던 방화벽 규칙이나 프록시는 지우세요. 고정 엔진 빌드는 `LATTICEAI_ENGINE_DIR`(기본 `<데이터 디렉터리>/engines`)에 두고, `LATTICEAI_LLAMACPP_READY_TIMEOUT_SECS`로 600초 로드 한도를 늘릴 수 있습니다.
- `LATTICEAI_MLX_PROMPT_CACHE_BYTES`는 MLX 프롬프트 캐시 예산을 정합니다(`0`이면 끔). `LATTICEAI_MLX_WIRED_LIMIT_BYTES`, `LATTICEAI_MLX_MEMORY_LIMIT_BYTES`, `LATTICEAI_MLX_CACHE_LIMIT_BYTES`는 MLX 메모리 한도를 정합니다.
- 채팅 요청은 시스템 프롬프트를 고정하고 이전 차례를 메시지로 보내며, 검색한 출처는 마지막 사용자 차례에 넣습니다. `LATTICEAI_LEGACY_CHAT_LAYOUT=1`이면 최근 대화와 출처를 다시 시스템 프롬프트에 넣으며, 이 스위치는 한 릴리스 동안 유지합니다.
- 에이전트 실행 단계는 고정 시스템 메시지 뒤에 이전 단계를 어시스턴트·사용자 메시지로 보내고, `LATTICEAI_AGENT_CONTEXT_CHARS`(기본 24,000)의 75%에 닿으면 오래된 단계를 요약으로 접습니다. `LATTICEAI_LEGACY_AGENT_LAYOUT=1`이면 이전의 미끄러지는 단일 문맥을 보내며, 이 스위치는 한 릴리스 동안 유지합니다. `LATTICEAI_AGENT_REPLAY_SENT_TURNS=1`은 실행 중에만 이전 사용자 지시문과 축약 예산 안에 드는 원래 응답을 보존하는 실험 옵션입니다. 두 옵션을 함께 켜면 이전 배치가 우선합니다.

### 6.9 Brain 저장소 포맷 5와 복구

- 처음 시작할 때 Brain 저장소를 복사하고 사본을 검증한 뒤에만 업그레이드합니다. 사본을 둘 공간이 없으면 저장소를 열지 않습니다. `knowledge_graph.sqlite` 크기 이상의 빈 공간을 확보하세요.
- `ltcai doctor --backups`는 사본 목록을 보여 줍니다. 호스트를 멈춘 뒤 `ltcai doctor --restore-upgrade latest`를 실행하면 최신 사본으로 되돌립니다.
- `ltcai doctor --repair`는 손상된 색인을 나열만 합니다. `--apply`를 붙이면 저장소를 따로 복사한 뒤 기록에서 색인을 다시 만듭니다. 기록은 고치지 않으며, 호스트가 실행 중이면 거부합니다.
- `LATTICEAI_ANSWER_CACHE=0`이면 답변을 다시 쓰지 않습니다. 재사용은 같은 사람, 작업 공간, 권한, 모델, 문맥에서만 최대 7일 동안 적용합니다. 표현이 다른 질문은 높임말, 조사, 군말만 다를 때 같은 질문으로 보고, 이름, 숫자, 부정, 조건이 다르면 새로 답합니다. 새 글을 써 달라는 요청은 항상 새로 답합니다. 프롬프트에 들어간 기록이 바뀌거나 지워지거나 읽을 수 없게 되면 그 답변은 끝납니다. 저장한 기록을 묻는 질문은 그 기록이 그대로인 동안 다시 쓰고, 일반 질문은 검색에서 똑같은 지식이 다시 나올 때만 다시 씁니다. 같은 질문이나 그 답을 되풀이할 뿐인 지난 대화는 그 검색에서 뺍니다.
- 모델 공급자, MCP 서버, 워커로 가는 인터넷 주소의 평문 HTTP는 거부합니다. HTTPS를 쓰세요. 루프백과 사설망 주소는 설정이 허용하는 곳에서 계속 쓸 수 있습니다.
- 관리자·에이전트 동작은 감사 기록이 저장된 뒤에 실행합니다. 감사 대기열이 가득 차면 기록 없이 실행하지 않고 `503`으로 답합니다.
- 백그라운드 정리는 컴퓨터가 한가하고 전원에 연결됐을 때 합니다. 예약 워크플로는 최대 40초쯤 늦게 시작할 수 있습니다.

### 6.10 연결된 기기

1. 관리자로 설정의 내 기기를 열고 두 컴퓨터에서 모두 켭니다. 운영체제가 들어오는 연결을 허용할지 물을 수 있습니다. 포트는 처음에 한 번 정해지고 그대로 유지됩니다. 두 컴퓨터는 같은 네트워크에 있어야 합니다.
2. 한 컴퓨터에서 코드를 보고 다른 컴퓨터에 입력한 뒤, 숫자 6자리를 비교하고 양쪽에서 확인합니다.
3. 작업 공간을 공유하면서 보낼 내용을 고르고 다른 컴퓨터에서 받습니다. 받으면 그 컴퓨터에 열려 있는 작업 공간에 합쳐집니다.

변경 내용은 몇 초 안에 전달되고 각 기기를 1분마다 다시 확인합니다. 충돌은 검토함과 내 기기에 나타납니다. 파일은 가져오기 전까지 원래 기기에 있으며 설정한 용량까지만 받습니다. 옮긴 워크플로는 다른 컴퓨터를 잃어버려도 저절로 돌아오지 않습니다.

**중계 서버.** `plugins`에서 `cargo build --release -p zk-relay`로 빌드합니다. 기기에 `https://` 주소를 입력하고 `relay.json`을 저장한 뒤 초대를 다른 컴퓨터에 입력합니다. 주소의 포트를 연 서버에서 `zk-relay relay.json`을 실행합니다. 중계 서버는 그 포트에서 자체 프로토콜을 쓰므로 앞에 웹 서버나 인증서를 두지 않습니다. 프로세스 하나가 기기 한 쌍을 맡습니다. 파일에 비밀이 들어 있으니 실행 계정만 읽을 수 있게 하세요. 컴퓨터 연결이 끊긴 뒤 다시 만나는 데 90초쯤 걸릴 수 있습니다.

**백업.** `device_sync.sqlite`, `device_sync.key`, `device_sync.json`, `device_files/`는 한 컴퓨터에만 속하며 `.latticebrain` 아카이브에 들어가지 않습니다. 다른 컴퓨터로 복사하지 마세요. 새 장비에 복구했다면 이전 기기를 해제하고 다시 연결하세요. 동기화한 지식은 Brain 저장소에 있으므로 함께 백업됩니다.

### 6.11 조직 정책, 오프라인 컴퓨터, 공평한 분배

**서명된 정책.** 조직이 키를 보관하고, 그 키로 정책에 서명한 뒤 서명된 파일을 각 컴퓨터에 설치합니다. 그때부터 관리자를 포함해 그 컴퓨터의 모든 계정이 정책을 따릅니다.

```bash
ltcai org keygen acme acme.key > acme.pub.json
ltcai org sign policy.json --key acme.key > policy.signed.json
ltcai org install policy.signed.json --public-key acme.pub.json
ltcai org status
```

`acme.key`는 정책을 적용할 컴퓨터에 두지 마세요. 정책에는 제한할 것만 적고, 적지 않은 것은 열려 있습니다.

```json
{
  "format": 1,
  "organization_id": "acme",
  "sequence": 1,
  "issued_at": 1798156800,
  "cloud_models": false,
  "outside_network": true,
  "outside_hosts": ["huggingface.co"],
  "models": ["mlx-community/Qwen3-4B-4bit"],
  "audit_retention_days": 365,
  "audit_forward": {"url": "https://siem.example.com/events"},
  "deny": [
    {"id": "no-exports", "paths": ["/api/knowledge-graph/export*"], "except_roles": ["owner"]},
    {"id": "office-hours", "paths": ["/agent*"], "roles": ["viewer"],
     "hours": {"from": 1080, "to": 540, "utc_offset": 540}}
  ],
  "tenants": {
    "research": {"requests": 4, "memory_mb": 8192, "weight": 2},
    "sales": {"requests": 2}
  }
}
```

- `sequence`는 정책마다 커져야 합니다. 그래서 예전 정책으로 되돌릴 수 없습니다.
- `hours`는 자정부터 센 분입니다. 위 규칙은 서울 시각 18:00부터 09:00까지 적용됩니다.
- 규칙은 세션 뒤의 계정을 기준으로 판단합니다. 요청의 헤더나 작업 공간 선택으로 바뀌지 않습니다. 거절은 `403`으로 답하고 감사 로그에 남깁니다. 에이전트, 도구 화면, MCP, 작업 흐름이 쓰는 도구도 같은 규칙을 따르며, 거절된 도구는 실행되지 않습니다.
- `expires_at`이 지나도 제한은 그대로이고 상태에 만료로 표시됩니다.
- `"release": true`인 정책은 조직의 관리를 끝냅니다.
- 정책 파일이 손상됐거나 키를 고정한 컴퓨터에 정책이 없을 때는 관리자가 올바른 정책을 설치할 때까지 모델이 돌지 않고 외부에 연결하지 않습니다.

**키 고정.** 고정하지 않으면 앱이 꺼져 있을 때 데이터 폴더의 파일을 지울 수 있는 사람이 정책도 없앨 수 있습니다. `keygen`의 출력을 `org-key.json`이라는 이름으로 컴퓨터 관리자만 쓸 수 있는 폴더에 두세요. Linux는 `/etc/latticeai`, macOS는 `/Library/Application Support/LatticeAI`, Windows는 `%ProgramData%\LatticeAI`입니다. 관리되는 서비스라면 `LATTICEAI_ORG_KEY=acme:<공개 키>`도 같은 역할을 합니다.

**한계.** 도구가 하는 일은 같은 일을 하는 HTTP 요청으로 판단합니다. 그래서 규칙에 있는 경로와 같은 일을 하지 않는 도구는 에이전트 경로의 규칙만 따릅니다. 모델은 파일 내용이 아니라 이름으로 허용하고, 언어 모델만 확인합니다. 아직 화면은 없고 명령과 `/admin/org-policy`만 있습니다.

**소버린 프로필.** 같은 폴더에 `sovereign`이라는 빈 파일을 두거나 `LATTICEAI_NETWORK_MODE=sovereign`을 설정하면 앱이 다른 컴퓨터에 연결하지 않습니다. 공급자, 다운로드, 업데이트 확인, 이름 조회가 모두 없습니다. 시작할 때 한 번 읽고, 어떤 설정이나 정책으로도 끌 수 없습니다. Linux에서 root로 빌드를 확인하려면 다음을 실행합니다.

```bash
python3 scripts/check_sovereign_packets.py rust/target/release/lattice-host
```

이 스크립트는 정해진 요청을 보내는 동안 호스트에서 나가는 패킷을 셉니다. 먼저 일반 모드에서 패킷이 보여야 하고, 다음으로 프로필에서는 하나도 없어야 합니다. Linux에서는 `GET /admin/offline-bundle`의 `programs_confined`가 `true`이면 MCP 서버처럼 Lattice AI가 시작한 프로그램도 막습니다([필요한 조건](SECURITY.md)). Windows에서는 막지 않습니다. Linux 전용 장비에서는 systemd로 서비스 전체도 함께 막으세요.

```ini
[Service]
Environment=LATTICEAI_NETWORK_MODE=sovereign
IPAddressDeny=any
IPAddressAllow=localhost
```

**오프라인 번들.** 이런 컴퓨터에는 모델, 팩, 데이터를 서명된 폴더로 가져옵니다.

```bash
ltcai bundle create contents.json ./bundle-1 --key acme.key
ltcai bundle verify ./bundle-1 --public-key acme.pub.json
ltcai bundle install ./bundle-1 --public-key acme.pub.json
```

```json
{
  "name": "January",
  "models": [{
    "repo": "mlx-community/Qwen3-4B-4bit",
    "revision": "0123456789abcdef0123456789abcdef01234567",
    "folder": "./qwen"
  }],
  "packs": ["./finance.latticepack"],
  "data": [{"path": "./reranker.onnx", "to": "models/onnx/reranker.onnx"}],
  "other": ["./LatticeAI-installer.pkg"]
}
```

`revision`은 폴더에 든 모델의 커밋입니다. 데이터는 데이터 폴더의 `engines/whisper`, `models/onnx`, `pdfium`, `speech` 아래에만 놓습니다. `other`의 파일은 전달만 하고 설치하지 않습니다.

모든 파일을 체크섬과 비교한 뒤에야 제자리에 놓습니다. 한 키의 번들은 컴퓨터가 기억하는 기록으로 이어지므로, 바뀌었거나 더 오래됐거나 갈라진 번들은 거절합니다. 다음 번들을 위해 키 파일과 `create`가 그 옆에 쓴 `.log.json` 파일을 함께 보관하세요.

**공평한 분배.** 정책에 `tenants`가 있으면 테넌트끼리 번갈아 모델 답변을 시작하고, 컴퓨터를 가장 적게 차지한 쪽이 먼저입니다. 자기 한도를 넘은 테넌트는 기다립니다. 저장된 답변은 같은 테넌트 안에서만 다시 씁니다. 테넌트가 없는 작업은 별도의 한 묶음으로 셉니다. 파일 읽기와 검색은 나누지 않고, 진행 중인 답변은 끊지 않으며, 모델 가중치는 모두가 함께 씁니다. 60초 동안 아무것도 받지 않는 쪽은 답변을 잃습니다.

### 6.12 호환성을 지키는 범위

- 16.0.0 이후의 백업은 같은 아카이브 포맷을 쓰는 이후 버전에서 행이나 파일을 잃지 않고 복원됩니다. 테스트는 16.0.0이 만든 백업을 복원합니다.
- 그래프 저장 형식 5는 16.1.0이 배포한 그대로 고정합니다. 테스트가 새 저장소의 표, 색인,
  트리거를 `graph-format-5.sql`과 모두 비교하고, 16.1.0이 만든 백업을 복원해 봅니다. 형식을
  바꾸려면 번호를 올리고 새 파일을 더해야 합니다.
- 더 새 버전의 백업은 아무것도 바꾸지 않고 거절하며, 업데이트하라고 알려 줍니다. 더 새 아카이브 포맷도 같습니다.
- 프로토콜 3.x 팩은 프로토콜 3을 쓰는 모든 빌드에서 설치되고 실행됩니다. 팩 매니페스트와 WIT 인터페이스의 새 버전은 추가만 할 수 있습니다.
- 한 설치의 프로세스는 프로토콜의 메이저 버전이 같으면 서로 받아들입니다.
- 이전 릴리스의 파일은 `rust/fixtures/compat`에 보관하며 다시 만들지 않습니다.

릴리스 전에 릴리스 빌드로 1시간 연속 시험을 실행하세요.

```bash
python3 scripts/soak_host.py rust/target/release/lattice-host 60
```

노트를 추가하고 찾고, 암호화 백업을 만들어 복원하고, 호스트를 다시 시작합니다. 노트가 없어지거나 요청이 실패하거나 메모리, 열린 파일, 스레드가 계속 늘면 실패합니다.

### 6.13 암호화, 보안 키, 백업

모두 관리자가 켜기 전에는 꺼져 있습니다. 설정의 **데이터 잠금과 보안 키**,
**암호화 백업**, **작업 공간 완전 삭제**, **가린 문서 공유**에 있습니다.

**암호화 켜기.** 복구 코드를 한 번 보여 줍니다. 꼭 적어 두세요. 코드는 어디에도
저장되지 않으며, 코드와 이 기기를 모두 잃으면 개발자를 포함해 누구도 자료를 열 수
없습니다. 기존 파일은 다음 시작 때 옮깁니다. 데이터베이스마다 새 암호화 파일을 만들어
검사한 뒤에야 예전 파일과 바꾸므로, 가장 큰 데이터베이스만큼은 빈 공간이
있어야 합니다. 도중에 꺼지면 다음 시작 때 이어서 하고, 옮기지 못한 파일도 그대로 쓸 수
있습니다. 암호화를 끌 때도 같은 방법으로 되돌립니다.

**폴더를 여는 방법.** `vault/keys.json`에 주 키의 잠긴 사본이 여는 방법마다 하나씩
있습니다. 이 기기, 복구 코드, 그리고 지원하는 보안 키입니다. 기기 키는 macOS에서는 Secure
Enclave나 키체인, Windows에서는 TPM이나 DPAPI, Linux에서는 Secret Service에 둡니다. 아무것도
없으면 데이터 폴더 안의 파일에 두며, 이때는 폴더 전체를 복사할 수 있는 사람을 막지
못합니다. 어느 것을 쓰는지는 설정에 나옵니다. `LATTICEAI_VAULT_KEYSTORE`로 `secure_enclave`,
`tpm`, `system_keystore`, `software` 중 하나를 지정할 수 있습니다. Secure
Enclave는 M5 맥에서 시험했습니다. 개발자 팀 서명이 없는 빌드는 칩이 봉한 키를 키체인에 두며,
이 키는 같은 칩에서만 쓸 수 있습니다. 이런 빌드를 다른 빌드로 바꾸면 macOS가 키를
내주기 전에 로그인 암호를 묻고, 답할 때까지 앱이 기다립니다. TPM은 아직 실제 기기에서 시험하지 않았습니다. Secret Service는 CI에서 GNOME 키링으로 시험하며 KWallet으로는 시험하지 않았습니다. 폴더를 열 수 없는
컴퓨터에서는 복구 코드나 보안 키를 묻는 화면이 먼저 나옵니다.

**암호화하지 않는 것.** 직접 내보낸 파일, 로그 파일, 내려받은 모델, 팩과 에이전트가
작업하는 폴더, 다른 프로그램과 함께 쓰는 노트 폴더, 서명된 조직 정책(`org_policy.json`), `cloud_provider.json`,
`install_token`입니다. 옮긴 뒤에도 SSD나 예전 판을 보관하는 파일 시스템에는 평문 파일의
조각이 남을 수 있습니다. 이 부분은 디스크 전체 암호화로 막으세요.

**보안 키.** **위험한 작업마다 보안 키로 확인하기**를 켜면 에이전트 단계나 권한 승인, 기기
연결, 복원, 삭제, 키 변경 요청은 등록한 키가 바로 그 요청에 서명할 때까지 `428`로
답합니다. 키는 등록한 주소에서만 쓸 수 있습니다. `127.0.0.1`이 아니라
`http://localhost:4825`나 `https` 이름으로 여세요. 데스크톱 앱 창에서는 쓸 수 없으므로 같은
주소를 브라우저로 엽니다. 키 등록은 2분 안에 마쳐야 하며, 지나면 `410`으로 답하고 화면이
다시 시작하라고 알립니다. 키를 저장한 곳이 지원할 때만(WebAuthn PRF) 데이터 폴더를 열 수
있고, 그렇지 않은 키는 목록에 **서명만**으로 나옵니다. 키를 잃어버려도 복구 코드로 이 요구를 끌 수 있습니다. 화면을
조작하는 권한은 지금처럼 운영체제 창에서 묻습니다.

**백업.** 암호화를 켜야 쓸 수 있습니다. 파일을 조각으로 나누고 이미 저장한 조각은 다시
저장하지 않습니다. 색인은 메모리에 있으며 평균 64KiB 조각 하나에 약 48바이트, 10GiB면 약
7.5MiB를 씁니다. 기본 위치는 데이터 폴더 안이라 폴더와 함께 사라지므로 다른 디스크의
폴더를 고르세요. 백업은 만들 때 쓰던 복구 코드로 다른 컴퓨터에서도 열립니다. 복원은 앱이
켜져 있을 때 준비하고, 지금 상태를 백업한 다음 시작에 실행합니다. 연결된 기기도 이를
따라가므로 그때 없던 자료는 그 기기에서도 지워집니다. `ltcai backup`과 `.latticebrain`
아카이브는 암호화한 폴더에서도 전과 같이 쓸 수 있고, 암호화 전에 만든 아카이브도 복원할 수
있습니다.

**작업 공간 완전 삭제.** 한 작업 공간의 대화, 문서, 기억을 지우고 그 키를 없애며, 복구
코드를 새로 바꾸고, 다음 시작 때 모든 파일을 새 키로 다시 씁니다. 그 작업 공간이 든 백업은
지울 때까지 목록에 남고, 그런 백업을 복원하면 작업 공간을 다시 지웁니다. 다른 곳에 복사한
파일, 연결된 기기, 전에 내보낸 파일, 예전 `keys.json`과 예전 복구 코드를 함께 가진 사본에는
닿지 않습니다. 삭제한 사실은 감사 로그에 남습니다. 문서 하나를 완전히 없애려면 문서를
지우고, 데이터 키를 바꾸고, 그 문서가 든 백업을 지우세요.

**가린 문서 공유.** 고른 글만 보여 주면서 그 글이 바뀌지 않았음을 증명하는 파일을
만듭니다. 받은 사람은 **받은 파일 확인**에서 검사하고, 기기 지문을 보낸 사람과 비교해야
합니다. 그 기기에 있던 내용이라는 뜻이지 글이 사실이라는 뜻은 아닙니다. 가린 조각의 수는
보이며, 같은 문서로 만든 두 파일은 서로 비교될 수 있습니다.

**프롬프트 슬롯.** 암호화한 폴더에서는 로컬 `llama-server` 모델과 나누던 대화가 다시 시작한
뒤에도 프롬프트 전체를 다시 읽지 않고 이어집니다. 슬롯은 메모리에 있는 폴더를 거쳐 작업
공간의 키로 암호화해 저장합니다. 엔진, 모델 파일, 작업 공간의 내용이 바뀌면 버립니다.
Windows에는 그런 폴더가 없어 꺼져 있습니다.

## 7. 공개 서버 체크리스트

공개 인터넷에 노출할 경우 반드시 확인:

- [ ] `LATTICEAI_MODE=public` 및 HTTPS에서 Secure cookie 동작 확인
- [ ] 초대 게이트 사용 시 랜덤 invite code 또는 생성된 설치별 secret 영구 보관
- [ ] `LATTICEAI_ENABLE_GRAPH=false` (불필요 시 Graph 비활성화)
- [ ] `HTTPS` 종단 프록시 설정 (nginx / Caddy)
- [ ] `LATTICEAI_CSRF_TRUSTED_ORIGINS` 화이트리스트 설정
- [ ] `ALLOWED_COMMANDS` 검토 — python3/node 등 불필요한 실행 도구 제거
- [ ] 방화벽으로 4825 포트를 프록시만 접근 허용

> **참고**: Telegram 브리지와 외부 SSO OIDC 로그인/콜백 플로우는 Rust 호스트
> 전환과 함께 제거되어 `LATTICEAI_TELEGRAM_*`는 더 이상 읽히지 않습니다.
> 설정 표면은 남아 있고 패스워드 로그인은 네이티브(`lattice-auth`)입니다.

## 8. 사용자 데이터 격리 및 임베딩/모델 운영

- 대화 히스토리는 `user_email` 필드로 필터링됩니다.
- 인증이 필수인 환경에서는 대화 파생 그래프 노드도 소유자 기준으로 필터링합니다. 문서와 업로드는 워크스페이스 범위로만 구분됩니다.
- **사용자별 `AGENT_ROOT` 격리**: 에이전트 작업 디렉터리는 더 이상 단일 공유
  디렉터리가 아닙니다. Rust 호스트/에이전트 런타임(`IsolatedRootSpec`,
  `resolve_isolated_agent_root`, `LoopRoutesState::isolated`)이 서버 측에서
  `(user_id, tenant_id, workspace_id)` 단위로 격리된 `AGENT_ROOT`를 산출하며,
  공유 워크스페이스는 멤버십 인가(`workspace_access_denied`)를 통과하지 못하면
  fail-closed 로 거부됩니다.
- Knowledge Graph는 `workspace_id`로 스코프됩니다. 알 수 없는 스코프의 노드는
  기본 비공개(fail-closed)이며, 레거시 글로벌 읽기는 명시적 호환성 옵트인이
  있을 때만 허용됩니다. 지식 노드는 `KnowledgeLifecycleState`(`active`,
  `superseded`, `deprecated`, `disputed`, `pending_verification`)를 추적하며
  기본 검색에서는 `superseded`/`deprecated` 노드를 제외합니다.
- **임베딩 계약 및 인제스트 상태**: Rust(`lattice_knowledge::embeddings`)가 `EmbeddingIndexContract`
  (`provider`, `model_id`, `model_revision`, `dimension`, `normalization`,
  `passage_mode`, `query_mode`, `index_version`, `grade`, `semantic`)를 소유합니다.
  계약이 불일치하거나 인덱스 재구축이 필요하면 `IngestStatus::ReindexRequired`
  (`complete` / `partial` / `pending` / `failed` / `reindex_required`)로 보고됩니다.
- **Hugging Face 모델 카탈로그 및 캐시 검증**:
  - `.venv/bin/python scripts/verify_hf_model_registry.py` 는 가중치 다운로드
    없이 Hub 메타데이터/파일 크기를 정적 검증합니다.
  - 텍스트 임베딩·재랭킹 모델은 `POST /harness/models/setup`으로
    `<data dir>/models`에 한 번 설치되고 ONNX Runtime으로 네이티브 로드됩니다.
    `from_pretrained` 경로는 남아 있지 않습니다. 관리형 채팅 모델 다운로드는
    커밋 고정과 SHA-256 검증을 유지합니다.
  - PostgreSQL / pgvector 마이그레이션 경로는 `Planned` (사전 점검/드라이런)
    상태이며 공식 라이브 스토어는 SQLite 입니다.

## 9. 서버 시작 / 종료

```bash
# 시작
ltcai serve

# 환경변수와 함께 시작
LATTICEAI_ENABLE_GRAPH=true ltcai serve

# 컨테이너 등 외부 인터페이스 바인딩 (LATTICEAI_REQUIRE_AUTH=true 필수, 미설정 시 기동 거부)
LATTICEAI_REQUIRE_AUTH=true lattice-host --bind 0.0.0.0 --port 4825

# 종료
Ctrl+C  또는  kill <pid>
```

`lattice-host` 는 기본적으로 루프백(`127.0.0.1:4825`)에만 바인딩하며, 비-루프백 주소(`0.0.0.0` 등)는 `LATTICEAI_REQUIRE_AUTH=true` 가 활성화된 경우에만 허용됩니다. 프로덕션 Tauri는 `127.0.0.1:4825..=4834`에서 4825를 우선 선택합니다. CSP에는 후보 포트가 포함됩니다. 기본 창의 원격 IPC는 선택한 숫자 루프백 주소에만 허용하며 다른 서비스로의 이동은 차단합니다. 후보가 모두 사용 중이면 시작할 때 `gateway_error`를 표시합니다. Rust와 Python은 모두 오프셋 없는 UTC(`YYYY-MM-DDTHH:MM:SS`) 타임스탬프를 사용합니다. 종료 시에는 진행 중인 HTTP 요청과 워커 프로세스를 안전하게 정리한 뒤 종료합니다.

## 10. 릴리스 증거 캡처 순서 (레이아웃·UI 변경 후)

`scripts/capture_release_evidence.mjs` 의 `assertNotOverwritingTaggedRelease()` 는
`package.json` 버전과 동일한 git 태그(`vX.Y.Z`)가 이미 있으면 **즉시 exit 1** 한다.
레이아웃/UI를 바꾼 뒤 스크린샷을 다시 찍을 때는 반드시 아래 순서를 지킨다.

1. **버전 범프 먼저** — `cargo xtask bump-version X.Y.Z`
   (또는 동등한 package/pyproject/extension 버전 일괄 상향). 캡처 **전에** 한다.
2. `npm run build:assets` — 캡처는 빌드된 `static/app` 을 본다.
3. `npm run release:evidence` — `output/release/v<새버전>/` 에만 기록한다.
   캡처 → 오래된 버전 정리 → **픽셀 델타 검사**까지 한 번에 돈다.
4. 결속 검사 — `SCREENSHOT_INDEX.md` 의 `asset-manifest.sha256` 과
   `mock-server.sha256` 이 각각 `static/app/asset-manifest.json`,
   그리고 목 API 표면 전체(`tests/visual/mock_server.cjs` +
   `tests/visual/mock_server/*.cjs`) 와 일치해야 `npm run lint` 가 통과한다.
   v11.3.0 부터 지문이 진입 파일 하나가 아니라 라우트 모듈까지 덮으므로,
   v11.3.0 이전에 찍은 증거는 재캡처 전까지 불일치로 보고된다
   (지문 계산은 `scripts/lib/mock_server_fingerprint.mjs` 한 곳에만 있다).

직전 릴리스와 픽셀 차이를 비교하던 Python 검사는 15.3.0에서 Python 스크립트
트리와 함께 폐기되었고, `release:evidence`는 더 이상 이 검사를 호출하지 않는다.
레이아웃 변경을 내세우는 릴리스라면 태그 전에 새 캡처를 직전
`output/release/vX.Y.Z/` 디렉터리와 눈으로 비교한다.

이미 태그가 찍힌 버전의 `output/release/vX.Y.Z/` 를 WIP UI로 덮으면 그 릴리스
증거가 영구히 거짓이 된다. 미리보기만 필요하면
`LTCAI_RELEASE_EVIDENCE_DIR=/tmp/lattice-preview npm run release:evidence` 로
게시 경로 밖을 쓴다. 태그된 버전의 원본 증거가 오염됐다면 태그 시점 트리에서
해당 디렉터리를 복원한 뒤, 새 버전 디렉터리에 다시 캡처한다.

사용자, 세션, 초대, 권한, 훅, 에이전트, MCP, SSO, VPC 및 퍼널 상태는 비공개 `local_state.sqlite`의 버전별 행에 저장됩니다. 기존 JSON은 최초 읽기에서 가져오고 쓰기 시 호환용 복사본을 유지합니다. 세션 토큰은 해시 처리 후 저장합니다. 이 데이터베이스에는 인증 정보가 있어 공유용 Brain 내보내기에 포함하지 않습니다. 복구하려면 호스트를 종료한 뒤 데이터 디렉터리 전체를 백업하고 함께 복원하세요.

## 검토한 조작 규칙 표

`rust/lattice-control-core/guardrails/`에는 앱의 버튼을 누르면 무슨 일이 생기는지 적은 표가
있습니다. 표는 릴리스의 배포 키로 서명하고 제어 도우미 옆 `guardrails/`에 설치해야 쓰입니다.
아직 그렇게 하는 릴리스가 없으므로 화면의 모든 누르기는 여전히 사람에게 묻습니다.

| 표 | 검토자 | 날짜 | 확인한 환경 | 판단 |
| --- | --- | --- | --- | --- |
| `apple-calculator` 1 | Claude Code (사람이 아닌 AI) | 2026-12-25 | 계산기 12.0, macOS 27.2.1 | 버튼 20개는 화면의 계산만 바꿈 |

이름표는 실행 중인 앱에서 읽었습니다. 그다음 사람의 승인을 받아 앱이 7, 더하기, 8, 등호를 눌렀고
화면에 합이 나왔습니다. 나머지 16개는 이름으로 판단했습니다. 모드 버튼, 사이드바 버튼, 창 버튼은
표에서 빼서 사람이 정하게 했습니다. 표는 12.1 앞까지만 적용되므로 계산기가 업데이트되면 다시
검토해야 합니다.

## 복원 도중 중단된 경우

오프라인 수리 또는 `doctor --restore-upgrade` 전에 호스트를 중지합니다. 데이터베이스와 WAL, `.maintenance.lock`, `.upgrade-pending`, `backups/pre-restore`를 같은 데이터 디렉터리에 보존하세요. 다음에 그래프를 열 때 데이터베이스 생성 전에 저널을 검사합니다. 활성 데이터베이스가 없으면 보관한 동반 파일을 먼저 돌려놓고 원래 데이터베이스를 복원합니다. 충돌이 남으면 열기를 차단합니다. `.latticebrain` 롤백이 실패하면 준비 디렉터리와 저널을 보존하고 파일 시스템 오류를 해결한 뒤 재시작하세요. 복구 대기 중에는 두 번째 복원을 시작하지 마세요.
