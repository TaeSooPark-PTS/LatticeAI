[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../kg-schema.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./kg-schema.md)

# Knowledge Graph 스키마

현재 릴리스: **16.1.0 — Trusted Local Workspace**.

명세 출처: `lattice_ai_full_spec.pptx` 슬라이드 20·21·22  
구현: `rust/lattice-graph-store/src/graph_write/` (`schema.rs`, `spatial_schema.rs`, `spatial.rs`, `taxonomy.rs`)

> **16.0.0 공간 스튜디오 원장**: 16.0.0은 `KG_DB_FORMAT_VERSION`을 `4`로 유지했습니다. 트리거 없는 두 추가형 로컬 테이블(`spatial_bookmarks` 소프트 삭제 지원, `spatial_export_jobs` 멱등 키 고유 인덱스)이 3D 카메라 북마크와 `.glb`/`.blend` 내보내기 상태를 저장하며, 결정적 `graph_revision(conn)` 해시와 `.latticebrain` 아카이브 원장 집계에 포함됩니다.
>
> **16.1.0, 포맷 5**: 계보 ID가 있는 커밋 로그, 범위별 시계와 아웃박스, 한국어 용어 색인, 범위 철회 기록을 더합니다. 스키마는 `lattice-graph-store`가 소유합니다. 업그레이드 전에 호스트가 검증한 사본을 `backups/pre-upgrade/`에 만들고 최신 세 개를 보관합니다. 업그레이드한 저장소는 16.0.0에서 열 수 없으므로, 되돌리려면 사본을 복원하세요.

---

## 한 줄 요약

> **점(노드)은 워크스페이스의 모든 *명사*. 선(엣지)은 모든 *동사*.**
> 모든 노드는 임베딩 벡터를 가지고, 모든 엣지는 (방향 · 타입 · 가중치 · 신뢰도 · 근거)를 가진다.

---

## 점 (Node)

```
Node {
  id          string          // ULID, 영속, 전역 유일 ("node:01HX…")
  type        NodeType        // 아래 10가지 중 하나
  label       string          // 사람이 읽는 짧은 이름 (≤240자)
  attrs       object          // 타입별 구조화 메타데이터
  embedding   float[1024]?    // 의미 벡터 (옵셔널, 권장)
  owner_id    string?         // 소유 사용자
  visibility  Visibility      // private | internal | shared | public
  created_at  ISO8601 UTC (오프셋 없는 YYYY-MM-DDTHH:MM:SS, Rust ↔ Python 통일)
  updated_at  ISO8601 UTC (오프셋 없는 YYYY-MM-DDTHH:MM:SS, Rust ↔ Python 통일)
}
```

### 노드 타입 카탈로그

| 타입 | 의미 | 대표 `attrs` |
|------|------|--------------|
| `CONVERSATION` | 대화 세션 전체 | `started_at`, `model_id`, `mode` |
| `MESSAGE` | 단일 발화 | `role`, `tokens`, `parent_id` |
| `FILE` | 업로드/연결된 파일 | `mime`, `sizeBytes`, `pageCount`, `lang` |
| `CHUNK` | 파일의 분할 청크 | `parent_file`, `offset`, `length` |
| `CODE_SYMBOL` | 함수·클래스·모듈 | `path`, `lang`, `signature` |
| `CONCEPT` | 추출된 개념 / 태그 | `aliases[]`, `extractor` |
| `PERSON` | 사용자·협업자 | `email`, `role` |
| `MODEL` | 로컬/원격 LLM | `provider`, `runtime`, `quantization` |
| `TOOL` | MCP 서버·외부 도구 | `scope`, `version`, `capabilities[]` |
| `PROJECT` | 주제별 작업 공간 | `description`, `members[]` |

---

## 선 (Edge)

```
Edge {
  id           string          // ULID ("edge:01HX…")
  source       string          // 출발 노드 id
  target       string          // 도착 노드 id (방향 있음)
  type         EdgeType        // 아래 12가지 중 하나
  weight       float [0..1]    // 관계의 ‘강도’
  confidence   float [0..1]    // 추출/추론의 ‘신뢰도’
  evidence     string[]        // 근거 (메시지/청크 ID 리스트)
  created_by   string          // extractor:llm-gemma-4-12b | rule:regex | user
  created_at   ISO8601 UTC
}
```

### 엣지 타입 카탈로그

| 타입 | 허용 source → target | 의미 |
|------|---------------------|------|
| `CONTAINS`      | `FILE → CHUNK` | 파일이 청크를 포함 |
| `MENTIONS`      | `MESSAGE`·`FILE`·`CHUNK` → `CONCEPT`·`PERSON`·`MODEL`·`TOOL` | 언급/등장 |
| `REFERENCES`    | `FILE`·`MESSAGE`·`CHUNK` → 동일 | 명시적 참조/링크 |
| `REPLIES_TO`    | `MESSAGE → MESSAGE` | 답글 |
| `AUTHORED_BY`   | `FILE`·`MESSAGE`·`CONVERSATION` → `PERSON` | 작성자 |
| `USES`          | `PROJECT`·`CONVERSATION` → `TOOL`·`MODEL` | 도구/모델 사용 |
| `DERIVED_FROM`  | `CHUNK`·`FILE` → 동일 | 요약·재가공 출처 |
| `SIMILAR_TO`    | ANY ↔ ANY | 코사인 유사도 기반 (자기 자신 허용) |
| `DEPENDS_ON`    | `CODE_SYMBOL → CODE_SYMBOL` | 코드 의존 관계 |
| `TAGGED_AS`     | ANY → `CONCEPT` | 태깅 |
| `VERSION_OF`    | `FILE → FILE` | 버전 히스토리 |
| `GRANTS_ACCESS` | `PERSON → FILE`·`CONVERSATION`·`PROJECT` | 접근 권한 부여 |

**엔드포인트 룰은 권고 사항이다 (스키마 문서 기준).** 코드에는 엔드포인트 페어
검증기가 존재하지 않는다 — `validate_endpoints` 는 구현된 적이 없으며, 쓰기
경로는 타입 페어를 거부하지 않는다. 현재 쓰기 정규화는 *타입 어휘* 를
강제한다: `_upsert_edge` 가 모든 엣지 타입을 canonical `EdgeType` 값으로
정규화하므로 자유 문자열 타입은 더 이상 생성되지 않는다.

---

## 현재 Knowledge Graph First 엔티티/관계

8.4.0 은 "모든 데이터 소스가 Knowledge Graph 로 수렴한다"는 원칙을 1급 스키마로
승격한다. 아래 타입은 **추가형(additive)**이다 — 기존 enum/legacy 매핑을 깨지 않고
`from_legacy` 가 무손실로 정규화하며, 알 수 없는 타입은 여전히 `CONCEPT`/`MENTIONS` 로
폴백한다. 스키마는 **확장 가능**하게 유지한다: 새 도메인 엔티티는 enum 멤버 1개 +
`_LEGACY_NODE_MAP`/`_LEGACY_EDGE_MAP` 별칭만 추가하면 된다.

### 추가 노드 타입

| 타입 | 의미 | 대표 `attrs` / 출처 |
|------|------|--------------------|
| `SOURCE` | 수집 출처(파일/URL/브라우저 탭/git 등)의 **출처 노드** | `source_type`, `source_uri`, `content_hash`, `captured_at` |
| `REPOSITORY` | git 저장소 | `remote`, `branch`, `head` |
| `MEETING` | 회의 / 미팅 | `started_at`, `attendees[]` |
| `ORGANIZATION` | 조직 / 회사 / 팀 | `domain`, `members[]` |
| `WORKFLOW` | 워크플로우 정의/실행 | `workflow_id`, `status` |
| `AGENT` | 에이전트(역할/실행 주체) | `role`, `model_id` |
| `SECTION` | 문서의 한 절 (제목 하나가 덮는 범위) | `heading_path`, `depth`, `document` — v12.0.0부터 실제로 쓰인다 |

### 추가 엣지 타입

| 타입 | 허용 source → target | 의미 |
|------|---------------------|------|
| `INDEXED_FROM` | ANY → `SOURCE` | 이 노드가 **어떤 출처에서 색인**됐는가 (provenance) |
| `MODIFIED_BY` | ANY → `PERSON` | 마지막 수정자 |
| `BELONGS_TO_PROJECT` | ANY → `PROJECT` | 프로젝트 귀속 |
| `PART_OF` | ANY → ANY | 구성요소 관계 |
| `HAS_CHUNK` | `SECTION` → `CHUNK` | 이 절에 속한 텍스트 |
| `CONTRADICTS` | ANY ↔ ANY | 두 진술이 서로 상충함 |
| `DISCUSSED_IN` | `CONCEPT`·`DECISION` → `MEETING`·`CHAT` | 어디에서 논의됨 |
| `DECIDED_BY` | `DECISION` → `PERSON` | 결정 주체 |
| `GENERATED_BY` | ANY → `AGENT`·`MODEL`·`WORKFLOW` | 생성 주체 |
| `USED_BY_AGENT` | ANY → `AGENT` | 에이전트가 사용함 |

### 섹션 트리 (v12.0.0)

`Section` 노드 타입과 `PART_OF` / `HAS_CHUNK` 엣지는 이전부터 분류 체계에
있었지만 **쓰는 사람이 없었다**. v12.0.0부터 타입드 청커의 `heading_path`
(`" > "`로 이어 붙인 제목 자취, 예: `아키텍처 > 저장소`)가 청크 메타데이터
문자열에서 멈추지 않고 그래프의 나무가 된다:

```
Document ──◄PART_OF── Section(아키텍처) ──◄PART_OF── Section(아키텍처 > 저장소)
                                                          │
                                                          HAS_CHUNK
                                                          ▼
                                                        Chunk
```

| 요소 | 규칙 |
|------|------|
| `Section` 노드 | `label`은 그 절의 제목(마지막 마디), 전체 자취는 `attrs`에. id는 (문서, 제목 자취)의 결정적 해시라 재수집이 멱등이다 |
| `Section —PART_OF→ Section`·`Document` | 목차의 등뼈. 부모가 없는 최상위 절은 문서에 직접 붙는다 |
| `Section —HAS_CHUNK→ Chunk` | 어느 텍스트가 이 제목 아래 있는가 |
| 제목이 없는 문서 | **섹션을 만들지 않는다.** 파일마다 "제목 없는 절"을 하나씩 지어내면, 저자가 쓴 적 없는 것의 이름을 그래프에 넣는 셈이다 |
| 쓰기 경로 | 문서가 먼저 착지한 뒤 공개 `GraphWriter::upsert_nodes` / `upsert_edges` 문으로만 — 스키마는 넓어지지 않는다 |

이로써 「이 사실은 어느 절에서 나왔나」와 「그 절에 또 뭐가 있나」가 둘 다
답 가능한 질문이 된다. 릴리스 코퍼스 실측: 트리플 **555개 중 549개**가
섹션 출처를 가진다.

### 상충 관계와 근거 분류 (v12.0.0)

`CONTRADICTS`도 어휘에만 있던 타입이었다. v12.0.0부터 추출이 `PART_OF`와
`CONTRADICTS`를 **실제로 생산**하고, 엣지는 방향과 타입을 갖고 쓰이며,
`evidence`는 그 관계가 동사에서 왔는지 공기(co-occurrence)에서 왔는지로
분류되어 저장된다. 상충 자체는 자동으로 해소되지 않는다 — Review Center
제안으로 올라가고, 사람이 승인해야 `valid_from`/`valid_to`가 찍힌다.

### 통합 수집 형태 (Unified Ingestion)

모든 출처는 동일한 형태로 그래프에 들어온다:

```
SOURCE ──INDEXED_FROM◄── Document/File ──CONTAINS──► Chunk[]
   ▲                          │
   │                          └──(언급/포함)──► Concept / Task / Decision …
provenance(source_type, source_uri, content_hash, captured_at, modified_at,
           owner, workspace_id, permissions, pipeline, embedded, linked)
```

- **콘텐츠 노드**(Document/File/web 노드)는 `content_hash` 로 멱등(idempotent) 처리된다 —
  같은 콘텐츠를 다시 수집하면 새 노드를 만들지 않고 갱신/링크한다.
- 모든 콘텐츠 노드는 `SOURCE` 노드로 `INDEXED_FROM` 엣지를 가져 **출처를 항상 설명 가능**하다.
- provenance 는 노드 `metadata.provenance` 에 임베드되며, 동시에 감사 가능한
  `ingestion_provenance` 테이블에 기록된다 (`KnowledgeGraphStore.get_provenance(node_id)`).
- 로컬 폴더 수집은 Computer/Drive/Folder/File/Chunk/Concept/semantic 노드 전체에
  동일한 `workspace_id`를 투영하고 신규 ID도 워크스페이스별로 분리한다. 기존
  범위 없는 로컬 폴더는 개인 Brain으로 재투영하되 기존 노드 ID는 보존하며,
  같은 폴더를 다른 워크스페이스로 조용히 재할당하지 않는다.

구현: 단일 진입점은 v11.6.0부터 Rust의 네이티브 ingest 문
(`lattice-ingest` → `lattice_knowledge::graph_write`)이며, 파일/로컬폴더/URL/
브라우저 탭/텍스트를 모두 이 형태로 정규화한다. HTTP 라우트는 `lattice-ingest`에 있다. 라우트 핸들러는 `lattice-ingest-pipeline`가 계산한 콘텐츠 해시와 추출 품질 점수를 사용한다. Python `lattice_brain/` 패키지는 15.3.0에서 제거되었다.

---

## 예시 (PPT 슬라이드 22 와 동일)

```json
{
  "node": {
    "id":         "node:01HX7K…",
    "type":       "FILE",
    "label":      "LatticeAI_기획서.pdf",
    "embedding":  [0.014, -0.231, "…", 0.082],
    "attrs":      { "mime":"application/pdf",
                    "pageCount":24, "lang":"ko" },
    "owner_id":   "user_seoljun",
    "visibility": "private",
    "created_at": "2026-05-20T05:30:00Z"
  },
  "edge": {
    "id":         "edge:01HX7M…",
    "source":     "node:01HX7K…",        // FILE
    "target":     "node:01HX5A…",        // CONCEPT  'MCP'
    "type":       "MENTIONS",
    "weight":     0.82,
    "confidence": 0.91,
    "evidence":   ["chunk:01HX7K…#p3", "chunk:01HX7K…#p11"],
    "created_by": "extractor:llm-gemma-4-12b"
  }
}
```

---

## 마이그레이션 (legacy → v2)

v2 이전 릴리스가 만든 `nodes` / `edges` 테이블은 자유 문자열 타입을 사용해 왔다.
`rust/lattice-graph-store/src/graph_write/taxonomy.rs`의 `LEGACY_EDGE_MAP`·`LEGACY_NODE_MAP`이 이를 정식 enum으로 변환한다.

| legacy 타입 (한글 동사) | → v2 `EdgeType` |
|------------------------|------------------|
| `언급함`, `설명함`, `관련됨` | `MENTIONS` |
| `포함함` | `CONTAINS` |
| `해결함`, `연결함`, `발생함` | `REFERENCES` |
| `의존함` | `DEPENDS_ON` |
| `비교함` | `SIMILAR_TO` |
| `사용함`, `지원함` | `USES` |
| `확장함` | `DERIVED_FROM` |
| `생성함` | `AUTHORED_BY` |
| `대체함` | `VERSION_OF` |

| legacy 타입 (노드, 자유 문자열) | → v2 `NodeType` |
|-------------------------------|------------------|
| `Code` | `CODE_SYMBOL` |
| `Concept`, `Feature`, `Error`, `Tag` | `CONCEPT` |
| `Person`, `User` | `PERSON` |
| `File`, `Document`, `Page`, `Sheet`, `Slide` | `FILE` / `CHUNK` |
| `Message`, `AIResponse` | `MESSAGE` |
| `Model` | `MODEL` |
| `Tool`, `MCP` | `TOOL` |
| `Project`, `Workspace` | `PROJECT` |

### 실행

마이그레이션은 별도 CLI 없이 **호스트 기동 시 자동으로** 일어난다:
`GraphWriter::bootstrap`이 실행되면 `graph_write::schema::bootstrap`이 v2 스키마를
생성/치유하고(추가 컬럼은 `ALTER`로 in-place 치유, edges_v2 식별자 변경은
create→copy→swap으로 재구축, 오래된 투영 버전은 legacy 테이블에서 재투영),
legacy 데이터를 v2로 백필한다. 기존 `nodes` / `edges` 테이블은 삭제하지 않는다. v4 에서는
`nodes_v2` / `edges_v2` 가 쓰기 마스터이며, legacy 테이블은 이전 import/API
소비자를 위한 compatibility projection 으로 같은 트랜잭션에서 갱신된다.
기존 그래프 데이터가 있는 DB는 전환 전 `backups/*.pre-v2-write-master.*.sqlite`
스냅샷을 한 번 생성하고, `PRAGMA user_version=4` 와 `kg_meta.db_format_version=4`
를 기록한다. 더 높은 포맷의 DB는 fail-closed 로 열리지 않는다.

---

## 시간 상태와 parent 청크 (v14.2.0)

- `chunk_parents(id, source_node, parent_index, text, metadata_json, created_at)`는 첫 parent 기록 시 생성되는 추가형 테이블이며 `source_node` 삭제 시 함께 삭제됩니다. child 청크는 메타데이터에 `parent_id`를 가집니다.
- `SUPERSEDES` 엣지는 새 버전에서 이전 버전을 가리킵니다. 검색은 노드 메타데이터, 수명주기, 들어오는 엣지에서 `status`(`active` / `superseded`), `valid_from`, `valid_until`, `superseded_by`를 읽습니다.
- 감시 폴더 문서는 `document_version`을 기록하고 교체된 리비전의 청크를 삭제합니다. 노트, 브라우저 탭, 업로드 재수집은 이전 버전을 보존하고 superseded로 표시합니다.

### 지난 날의 상태 읽기

`lattice_graph_store::as_of::snapshot`은 아무것도 쓰지 않고 두 가지 시간으로 그래프를 읽습니다. 유효 시간은 그 내용이 사실인 날이고, 기록 시간은 그래프가 그 내용을 언제까지 알게 되었는지입니다. 나중에 저장한 교체나 종료는 아직 반영하지 않으므로 예전 답이 그대로 유지됩니다. 시작일이 적혀 있지 않은 내용은 저장한 날부터로 봅니다. 사람, 조직, 프로젝트처럼 `ENTITY_NODE_TYPES`에 있는 유형은 시작일이 없는 것으로 다룹니다. `Chunk` 노드는 해당 문서의 대목으로 읽습니다. `POST /api/brain/as-of/ask`는 `question`, `valid_at`, `known_at`을 받습니다.

---

## 임베딩

- 차원: 활성 임베더가 결정(설치된 ONNX 텍스트 모델의 차원, 해시 대체는 384). `LATTICEAI_VECTOR_DIM`으로 재지정
- 저장: SQLite `BLOB` 컬럼, 리틀 엔디언 `f32` 값 직렬화(`lattice-knowledge::embeddings`)
- 검색: 기본은 정확한 코사인 재채점을 수행하는 네이티브 HNSW(`hnsw+rescore`)입니다.
  워크스페이스와 수명 주기 필터는 재채점 질의에도 적용됩니다.
  후보가 부족하거나 인덱스를 사용할 수 없으면 정밀 스캔을 사용합니다.
  기존 `*.hnsw` 파일은 디스크에 보존됩니다.
- 임베더: `POST /harness/models/setup`으로 텍스트 모델을 설치하면
  (`<data dir>/models`에 저장, 질의 시점에는 다운로드하지 않음) `lattice-host`가
  ONNX Runtime으로 네이티브 실행한다. 인덱스 ID는 `onnx:<name>:<dim>`이다.
  명시적인 `LATTICEAI_EMBEDDING_PROVIDER=hash|ollama|openai`는 계속 적용되며,
  해시 벡터는 `grade='fallback'`로 표기되고 의미 벡터로 부르지 않는다. 모델이
  없으면 검색은 BM25/키워드만 사용하고 `unavailable`을 보고한다. 벡터 정체성은
  `(model, dim)`으로 필터되며, 다른 모델의 벡터는 오래된 것(`needs_reindex`)으로
  보고되고 조용히 섞이지 않는다.
- 키워드 검색: v4 부터 FTS5 trigram 인덱스(`node_fts`) 가 LIKE 스캔을
  대체한다 (한국어 부분 문자열 리콜 유지). FTS5/trigram 이 없는 SQLite
  빌드에서는 LIKE 경로가 그대로 동작하며 `index_status().storage.fts_enabled`
  로 정직하게 보고된다.

---

## 사용 (Rust)

모든 그래프 쓰기는 단일 작성자 `GraphWriter`(`lattice_knowledge::graph_write`)를
거친다. 수집·대화·큐레이션·가져오기는 타입이 있는 메서드(`upsert_nodes`,
`upsert_edges`, `upsert_graph_overlay`)를 호출하며, 엣지 타입은 정식
`EdgeType`으로 정규화되고 자유 문자열은 거부된다. 읽기는 `lattice_knowledge::read`와
검색 크레이트가 담당한다. 셸에서는 호스트를 통해 같은 경로를 쓸 수 있다:

```bash
lattice-host ingest --port 14825 ./meeting-notes.md
lattice-host search --port 14825 --mode keyword Aurora
```

`graph_write::schema::schema_versions()`가 투영·DB 포맷 버전을, `GET /api/index/status`가
색인과 FTS 준비 상태를 보고한다.

## 사실 그래프 밖의 장부 (15.4.0)

다음 추가형·로컬 전용 테이블은 같은 SQLite 파일에 있지만 그래프 노드로 투영되지
않으므로, 시나리오나 규칙이 사실로 검색되는 일은 없다:

- `task_specs`, `task_spec_revisions`, `task_spec_events`: 가르친 업무 명세,
  변경 불가 리비전, 활성화 이력(`lattice-knowledge::task_spec`). 규칙을 만든 정정은
  `knowledge_corrections`에 대상 종류 `task_spec`으로 기록된다.
- `whatif_scenarios`: 입력과 계산 영수증을 포함한 ‘만약에’ 계산
  (`lattice-knowledge::scenario_store`).
  `branch_json`이 있는 행은 갈라진 시나리오로, 바꾼 값, 계산식, 일정, 틀렸다고 가정한
  노드를 담고 `parent_id`로 어디서 갈라졌는지 남긴다(`lattice-knowledge::branch`).
  `lattice-graph-store::impact`가 그 노드에 기대는 것을 따라간다. 둘 다 읽기 전용 연결에서
  계산한다.
- `entity_merge_audit`, `entity_do_not_merge`: 병합마다 어느 연결을 옮겼는지(간선 테이블과
  예전 SAME_AS 링크 포함), 그리고 사람이 다르다고 표시한 쌍. 제안, 연결, 병합은 모두
  `entity_resolution_ext::Separations`로 이 둘을 읽는다.
- `collection_runs`: 결과 ID 해시와 기준 시점이 담긴 소유자별 컬렉션 실행 기록
  (소유자당 128건).

`.latticebrain` 아카이브는 이 장부들의 행 수를 매니페스트 `ledgers`에 기록한다.

## 결정 장부

- `decision_records`: 결정마다 한 행. 선택지, 고른 것, 이유, 가정, 기대 결과, 확인할 날,
  고정한 근거를 담는다(`lattice-graph-store::decision_store`, 규칙은
  `lattice-knowledge::decision`).
- `decision_outcomes`: 보고한 실제 결과. 마지막 결과가 유효하고 이전 결과도 남는다.

두 테이블의 행은 SQLite 트리거가 수정과 삭제를 거부하며, 행마다 해시가 있어 읽을 때
확인한다. 아카이브 복원은 앱의 트리거와 내용이 똑같은 것만 받아들인다. 고정한 근거에는 제목과
발췌, 전체 글의 해시, 유효 시간, 기록한 시각, 그래프 리비전이 들어 있고 상세 화면이 이를
현재 상태와 비교한다.

결정은 근거로 이어지는 `REFERENCES` 엣지를 가진 `Decision` 노드이기도 하다. 노드에
`local_only` 표시가 있어 공유, 연결된 기기, 클라우드 답변에서 빠지고, 적어 둔 확률은 노드에
넣지 않는다. `GET /api/brain/calibration`은 확률이 얼마나 맞았는지 물을 때마다
계산하며 저장하지 않는다. 결과를 적거나 결정을 바꾸는 것은 본인만 할 수 있다. 본인이 공유하면 작업 공간
구성원이 읽을 수 있지만, 볼 권한이 없는 근거의 글은 빠진다.

### v4 컬럼 (T3b/T3c)

- `nodes_v2.workspace_id` — `NULL` = legacy-global (스코프 도입 이전 데이터).
  9.1.0부터 일반 workspace 읽기에는 자동 포함하지 않으며
  `include_legacy_global=True`를 명시한 호환 읽기에서만 포함
- `nodes_v2.visibility` — 신규 스코프 쓰기는 `workspace`/`private`,
  스코프 없는 쓰기는 `legacy` (기존 공유 데이터를 몰래 private 으로
  만들지 않는다)
- `nodes_v2.superseded_by` — 개정 체인 (`mark_superseded`)
- `edge_occurrences` — 관계의 모든 관측 기록 (observed_at/weight/source)

workspace projection 조회가 실패하거나 node의 scope를 확인할 수 없으면 해당
node는 비공개로 취급해 빈 결과를 반환하거나 오류를 전파합니다. projection 장애를
legacy-global로 해석해 다른 workspace에 노출하는 fail-open 경로는 허용하지
않습니다.
