[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../PERFORMANCE.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./PERFORMANCE.md)

# 지식 그래프 및 검색 성능 (Knowledge Graph & Retrieval Performance)

> **상태: 현재 Rust 검색 아키텍처 + 라벨링된 과거 베이스라인.**
> Python 기반의 `scripts/profile_kg.py`(v9.6.0) 및 `scripts/bench_vector_index.py`(v11.1.0) 스크립트는 Knowledge Graph 저장소와 검색 엔진이 Rust(`lattice-knowledge` 및 `lattice-retrieval`)로 이전되면서 퇴역했습니다. 아래의 과거 표들은 버전 세대 간 비교를 위한 참고 베이스라인으로만 보존되며 오늘날 직접 실행 가능한 벤치마크가 **아닙니다**.

## 모델 없이 호스트 메모리 비교

macOS 27.2.1, Apple M5, 32 GiB에서 디버그 심볼을 끈 오프라인 개발 빌드 두 개를 번갈아 세 번씩 실행했습니다. 매회 임시 홈, 에이전트, Brain, 데이터 폴더를 분리하고 루프백에 새 호스트를 시작합니다. 작업 스케줄러와 워커를 끄고 모델을 로드하지 않습니다. `workspace_os.json`에 ASCII 200,000바이트 파일 수정 제안 40건을 대기 상태로 넣거나 비교군에서는 파일을 만들지 않습니다. 상태 확인 후 2초를 기다리고 합성 마크다운 파일 하나를 `ltcai ingest`로 가져와 `ltcai search --mode keyword Aurora`로 검색합니다. 결과를 확인한 뒤 직접 시작한 호스트만 종료합니다. 아래 값은 호스트 PID에 대한 `vmmap -summary`의 물리 메모리 중앙값이며 표시 단위 M을 유지했습니다.

| 호스트 측정 구간 | 기준 `3e677f1c` | 변경 후 |
| --- | ---: | ---: |
| 제안 대기, 수집 전 | 17.7 | 17.8 |
| 제안 대기, 검색 3초 후 | 552.9 | 61.9 |
| 제안 대기, 위 시점까지의 최댓값 | 667.7 | 62.0 |
| 대기 제안 없음, 검색 3초 후 | 27.2 | 26.8 |

작업공간을 항목별로 읽고 써서 SQLite가 전체 JSON을 반복 조립하는 비용을 줄였습니다. 큰 데이터의 첫 가져오기에 해당하는 수치이며 빈 비교군의 작은 차이는 반복 측정의 편차 범위 안에 있었습니다. 셸은 게이트웨이를 소유하고 자식 호스트를 감독하거나 외부 호스트에 연결합니다. 셸과 WebContent, GPU, 네트워크 프로세스는 각각 측정해야 합니다. 아래 데스크톱 표는 과거 측정치입니다.

별도 `allocator_system` 개발 빌드는 문서 수별로 세 번씩 교차 실행하고 해제 후 2초를 기다렸습니다. 사용 중 `macos_phys_footprint` 중앙값은 문서 500개에서 139,395,888바이트에서 132,809,448바이트로, 1,000개에서 293,159,896바이트에서 226,820,960바이트로 바뀌었습니다. 해제 2초 뒤에는 각각 46,498,536에서 67,814,096바이트로, 19,465,056에서 44,319,536바이트로 늘었습니다. 사용 중 복사본이 줄어도 할당자가 즉시 페이지를 반환한다고 보장할 수 없습니다. 이 비교에서는 모델, GUI, 소용량 장치 메모리를 측정하지 않았습니다.

## 로컬 추론 측정

설치한 GGUF와 로컬 llama.cpp 서버 실행 파일을 준비하고 호스트 예제를 빌드한다. 모델 배포자가 제공한 다이제스트를 지정하면 실행기가 먼저 파일을 검증한 뒤 임시 루프백 포트에서 실행별 API 키로 엔진을 시작한다. `schema` 명령으로 결과의 JSON 스키마를 출력할 수 있다.

```sh
cargo build --manifest-path rust/Cargo.toml --release -p lattice-bench --example perf_bench
rust/target/release/examples/perf_bench schema
rust/target/release/examples/perf_bench run --llama-server "$LLAMA_SERVER" --model-file "$GGUF" --model-sha256 "$MODEL_SHA256" --engine-arg --parallel --engine-arg 1
```

이미 실행 중인 엔진에는 `--base-url`과 해당 서버의 모델 ID를 지정한다. 단일 디렉터리 구조의 MLX 스냅샷은 디렉터리와 검증한 매니페스트 다이제스트를 지정할 수 있다. 파일명을 사전순으로 정렬한 뒤 각 UTF-8 이름의 8바이트 리틀엔디언 길이, 이름, 파일의 원시 SHA-256을 차례로 해시에 넣는다. 서버를 시작하기 전에 배포자의 고정 리비전과 스냅샷을 대조한다.

기본 실행은 한·영 혼합 10턴 대화와 같은 프리필 프롬프트 재전송을 세 번씩 측정한다. 원본 표본, 엔진 빌드, 계획·모델 다이제스트, 하드웨어 지문, 사분위수를 `output/perf/<UTC 날짜>/`에 저장한다. 하드웨어 프로필은 `lattice-sys`가 OS 인터페이스를 직접 읽어 만들며 보조 프로세스를 띄우지 않는다. Apple Silicon에서는 Metal의 권장 GPU 작업 세트도 들어간다. 지문은 OS 주 버전, 칩, 전체 RAM, GPU, 모델 파일이 있는 저장 장치를 묶으므로 모델을 다른 디스크로 옮기면 새 기준선이 시작된다. 웜 TTFT는 각 세션의 두 번째 단계부터 집계한다. macOS에서는 열 상태, 관리형 엔진의 물리 메모리 점유량·최고점·페이지인을 기록한다. 원본에서 제공하지 않는 지표는 null로 표시한다. 실패한 반복은 진단을 보존하고 종료 코드를 실패로 반환한다.

**M5 32 GiB 실측.** 개발 기기는 AC 전원과 정상 열 상태에서 시작했다. 온도 0, 시드 42, 출력 한도 64토큰으로 모델당 웜 대화 27턴을 측정했다. llama.cpp 빌드 9270 (7ea23ddf7)은 Q4_K_M, 슬롯 1개, 문맥 8,192토큰, 플래시 어텐션 켜짐, 생각 모드 꺼짐으로 실행했다. 27B 스냅샷은 mlx-lm 0.31.3 및 MLX 0.31.2에서 생각 모드를 껐다. 모델과 엔진, 시간 측정 주체가 서로 다르므로 행 간 직접 비교에 제한이 있다.

| 모델과 엔진 | 웜 대화 TTFT 중앙값 | 디코드 tok/s 중앙값 | 디코드 시간 출처 |
| --- | ---: | ---: | --- |
| Qwen3.5-9B, llama.cpp | 992.8 ms | 20.5 | 엔진 |
| Qwen3.6-35B-A3B, llama.cpp | 671.9 ms | 31.3 | 엔진 |
| Qwen3.8-27B 4비트, mlx-lm | 731.8 ms | 7.8 | 클라이언트 |

MoE 배치 실험은 `python3 scripts/benchmark_moe.py --help`를 참조한다. 각 조합에서 목표 메모리와 CPU 전문가 층 수를 지정해 벤치를 새로 실행한다. 도우미는 의사난수로 채운 메모리를 주기적으로 접근하며, 시스템 메모리 압력이 위험 단계가 되면 종료한다. macOS에서는 부모 프로세스가 도우미의 상주 바이트가 할당량에 미치는지도 확인한다. 실패한 조합은 행렬에 별도 기록된다. GPU 작업 세트 한도는 물리 기기의 값을 유지한다.

**채팅 프롬프트 배치.** `chat-legacy`와 `chat-turn` 작업은 제품의 채팅 코드로 요청을 만든다. 이전 배치는 최근 대화와 검색한 출처를 시스템 프롬프트에 넣는다. 차례 배치는 시스템 프롬프트를 고정하고 이전 차례를 메시지로 보내며, 약 450토큰의 출처를 마지막 차례에 넣는다. M5에서 Qwen3.5-9B Q4_K_M, llama.cpp 빌드 9270, 8,192토큰 문맥, `--engine-arg --cache-ram --engine-arg 0`으로 쟀을 때 차례 배치는 반복별 웜 TTFT 중앙값을 1,721–1,812 ms에서 1,317–1,326 ms로, 웜 9차례의 프리필 토큰을 6,900개에서 5,392–5,477개로 줄였다. 엔진 로그의 공유 접두사는 웜 프롬프트 토큰의 19.9%에서 46.7%로 늘었다. 엔진이 실제로 다시 쓴 비율은 31–32%에 그쳤는데, Qwen3.5에 순환 층이 있어 llama.cpp가 저장한 체크포인트로만 되감을 수 있기 때문이다. `--checkpoint-every-n-tokens 128`로도 달라지지 않았다. 이전 차례의 출처는 남기지 않으므로 이 작업에서 재사용률은 채팅 목표 70%에 못 미친다. `--cache-ram 0` 없이 재면 뒤 반복이 llama.cpp 호스트 프롬프트 캐시에서 같은 프롬프트를 그대로 불러와 재사용률이 거의 100%로 나온다.

**투기적 디코딩.** `spec-code` 작업은 Rust, Python, TypeScript 파일 하나씩을 작은 변경 하나만 넣어 그대로 다시 쓰게 하는 단일 차례 편집 세 개다. 출력이 프롬프트와 많이 겹치는 작업이다. 단계마다 엔진의 `draft_n`, `draft_n_accepted` 계수와, 요청 메시지 및 생각·답변 텍스트의 SHA-256 다이제스트를 기록한다. `--draft-model`과 `--draft-sha256`은 검증한 초안 GGUF를 붙이고, `--engine-arg --spec-type --engine-arg <종류>`는 n-gram 또는 MTP 초안 방식을 고른다. `--thinking off`는 채팅 템플릿에 `enable_thinking: false`를 보내고, `--session-nonce`는 세션별 시스템 프롬프트 표지를 고정해 두 보고서가 바이트 단위로 같은 프롬프트를 보내게 한다. `python3 scripts/compare_speculative.py BASELINE.json CANDIDATE.json...`은 엔진, 모델, 하드웨어, 조건, 투기 디코딩 외 실행 인자가 다르면 비교를 거부한다. 작업마다 디코드·벽시계 속도 향상, 초안 수락률 중앙값, 출력 동일성을 보고한다. 동일성은 프롬프트가 같은 단계에서만 세므로, 어긋난 채팅 차례 하나가 그 뒤 차례에서 다시 세어지지 않는다. 디코드 속도 향상이 1.1배 이상인 작업에만 투기 디코딩을 권한다.

**투기적 디코딩 실측(D7).** M5 32 GiB, llama.cpp 빌드 9270, Qwen3.5-9B Q4_K_M(unsloth, SHA-256 `03b74727…b7e8`), 문맥 16,384토큰, 플래시 어텐션 켜짐, 생각 모드 꺼짐, 온도 0, 시드 42, 출력 한도 768토큰, 3회 반복, 고정 표지 `d7-fixed`로 쟀다. 기준선 디코드는 21.2–21.9 tok/s였다. 이 GGUF에는 MTP 텐서가 없어 MTP는 재지 못했다. 배율은 기준선 대비 디코드 tok/s이고, 동일 출력은 프롬프트가 같은 단계만 센다.

| 초안 방식 | 코드 편집 | 대화(10차례) | 에이전트 단계 | RAG 답변 | 동일 출력 | 엔진 최고 점유 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 없음 | 1.00× | 1.00× | 1.00× | 1.00× | — | 5.79 GB |
| `ngram-simple` | 3.96× | 1.00× | 0.99× | 1.00× | 72 / 72 | 6.05 GB |
| `ngram-mod` | 5.86× | 4.61× | 1.00× | 1.00× | 61 / 63 | 6.04 GB |
| Qwen3.5-0.8B 초안, n_max 16 | 2.39× | 0.43× | 0.70× | 1.50× | 62 / 65 | 8.51 GB |
| Qwen3.5-0.8B 초안, n_max 4 | 2.05× | 0.89× | 1.32× | 1.78× | 54 / 57 | 8.46 GB |

모든 단계에서 기준선과 출력이 같았던 초안 방식은 `ngram-simple`뿐이다. `ngram-mod`는 더 빨랐지만 프롬프트가 같은 채팅 차례 두 개에서 출력이 갈렸고, 보고서에 로짓이 없어 그 차이가 배치 검증에서 뒤집힐 수 있는 근소한 차이인지 보일 수 없다. 초안 모델은 채팅을 느리게 했고, 에이전트 단계에서 출력이 갈렸으며, 상주 메모리를 약 2.7 GB 더 썼다. 보고서는 `output/perf/d7-fixed/`에 `d7-comparison.json`과 함께 있다.

## llama.cpp 실행

Lattice는 `rust/lattice-backends/data/llama_server_pin.json`에 고정한 빌드로 `llama-server`를 실행한다. 이 파일에는 상류 저장소, 커밋, 빌드 번호가 들어 있다. `scripts/build_llama_server.py`도 같은 고정값을 읽는다. 이 스크립트는 macOS arm64에서는 Metal, Windows·Linux x64에서는 Vulkan으로 llguidance를 켜고 서버를 빌드한다. 결과는 `<out>/<target>/<revision>/<sha256>/`에 실행 파일과 `manifest.json`으로 남는다. 매니페스트에는 다이제스트, 크기, CMake 플래그, 도구 버전, `--help`에 나온 모든 옵션을 기록한다. `--help`가 제거되었다고 표시한 옵션은 넣지 않는다.

```sh
python3 scripts/build_llama_server.py --out "$HOME/.ltcai/engines/llama-server"
```

호스트는 `LATTICEAI_ENGINE_DIR/llama-server`에서 고정 빌드를 찾는다. 이 변수가 없으면 `<데이터 디렉터리>/engines/llama-server`를 본다. 실행할 때마다 매니페스트의 스키마, 저장소, 리비전, 대상, 실행 파일 이름을 확인한 다음 실행 파일의 크기와 SHA-256을 대조한다. 하나라도 어긋나면 그 실행 파일은 시작하지 않는다. 고정 빌드가 없으면 `PATH`의 `llama-server`를 외부 엔진으로 쓴다. 이때 `--help`와 `--version`을 읽고, 버전이 고정 커밋과 같은지 보고한다.

인자는 타입이 있는 실행 계획에서 만든다. 계획에는 모델, 별칭, 포트, 문맥, GPU 층, 플래시 어텐션, KV 캐시 형식, 프로젝터, CPU 전문가 층, 슬롯, 투기적 디코딩이 들어 있다. 컴파일러는 탐지한 빌드가 지원하는 옵션만 내보내고, 폐기 예정이 아닌 철자를 먼저 고른다. `--api-key`, 프로젝터, `--n-cpu-moe`처럼 계획이 반드시 필요로 하는 옵션이 빌드에 없으면 실행하지 않는다. 빌드에 없는 선택 옵션은 빼고, 실행 보고서에 이유를 남긴다. 플래시 어텐션 없이 양자화한 V 캐시는 엔진이 거부하는 조합이므로 뺀다. 스냅샷 사례는 `rust/lattice-backends/tests/fixtures/llama_server/`에 있으며, 고정 빌드의 실제 `--help`와 이전 빌드를 함께 다룬다.

실행마다 빈 루프백 포트와 256비트 무작위 API 키를 쓴다. 키는 명령행이 아니라 `LLAMA_API_KEY` 환경 변수로 엔진에 전달한다. 호스트는 모델 로드가 끝날 때까지 250 ms 간격으로 `/health`를 확인한다. 로드 중 엔진이 종료되면 로그 끝부분과 함께 바로 보고한다. 상한은 600초이며 `LATTICEAI_LLAMACPP_READY_TIMEOUT_SECS`로 바꿀 수 있다. 엔진 출력은 `<데이터 디렉터리>/logs/engines/llama-server.log`에 최대 8 MiB까지 저장하고, 이전 로그는 `.log.1`로 남긴다. 포트와 키는 런타임 자신의 요청에만 쓴다. 키 없는 요청은 401을 받는다.

문맥 크기는 llama.cpp, LM Studio, Ollama가 같은 계획기에서 받는다. RAM이 24 GiB 미만이면 8,192토큰, 24 GiB 이상이면 16,384토큰, 48 GiB 이상이면 32,768토큰이다. `LATTICEAI_<ENGINE>_CTX_SIZE` 값이 512 이상이면 그 값을 쓴다. LM Studio 모델은 고정값 4,096 대신 이 문맥으로 로드한다. Lattice가 직접 Ollama를 시작할 때는 사용자가 정하지 않았다면 `OLLAMA_CONTEXT_LENGTH`를 넘긴다. 네이티브 Ollama 백엔드는 설정에 문맥 크기가 있으면 `num_ctx`를 보낸다. 사용자가 직접 시작한 Ollama 서버는 자신의 설정을 유지한다. `LATTICEAI_LLAMACPP_N_CPU_MOE`는 적합 계획기가 전문가를 CPU에 두는 층 수를 바꾼다.

투기적 디코딩은 위 로컬 추론 측정 절의 D7 결과를 따른다. 밀집 모델이면 적합 계획기가 채팅과 에이전트 작업에 `--spec-type ngram-simple`을 켠다. 잰 출력을 하나도 바꾸지 않은 초안 방식은 이것뿐이었다. MTP 텐서가 있는 GGUF를 슬롯 하나로 쓰면 대신 `draft-mtp`를 켠다. 일괄 작업과 전문가 혼합(MoE) 모델은 재지 않았으므로 초안 방식을 켜지 않는다. 계획기는 이제 옆에 있는 `eagle3-*.gguf`를 고르지 않는다. 빌드 9270은 `draft-eagle3`를 목록에 올리지만 구현이 없어, 그 헤드를 일반 초안 모델로 불러올 뻔했다. `LATTICEAI_LLAMACPP_SPECULATIVE`에 `off`, `ngram-simple`, `ngram-mod`, `mtp`를 주면 계획보다 우선하며, `off`는 설정한 초안 모델도 끈다. `LATTICEAI_LLAMACPP_DRAFT_MODEL`은 초안 GGUF를 지정하고 한 번에 최대 4토큰을 초안으로 낸다. 잰 두 한도 중 채팅·에이전트·RAG 작업에서 나은 값이다. 기본으로는 켜지 않는다.

**하드웨어 사실과 적합 거부.** 실행 계획은 측정한 하드웨어 프로필에서 시작한다. 프로필에는 RAM, 코어, ISA 외에 Metal 권장 작업 세트, GPU별 전용 VRAM(Linux는 `/sys/class/drm`의 `mem_info_vram_total`, Windows는 디스플레이 어댑터의 `HardwareInformation.qwMemorySize` 레지스트리 값이며, 512 MiB 미만 어댑터와 소프트웨어 렌더러는 뺀다), 전원 연결 여부, STREAM triad 표본(성능 코어에서 64 MiB 배열로 0.5초, 프로세스당 한 번 측정), 64 MiB 이상인 가장 큰 가중치 파일의 캐시 우회 읽기가 들어 있다. 이 읽기는 4초 안에 256 MiB를 순차로, 4 MiB 블록 64개를 무작위 위치에서 읽는다. macOS는 `F_NOCACHE`, Linux는 `O_DIRECT`(파일 시스템이 거부하면 `POSIX_FADV_DONTNEED`), Windows는 `FILE_FLAG_NO_BUFFERING`로 열고, 결과는 저장 장치마다 캐시한다. 측정은 비동기 런타임이 아니라 CPU 풀에서 돈다. 맞는 배치가 없으면 엔진을 시작하기 전에 HTTP 422로 로드를 멈춘다. 응답 본문은 `code: model_too_large`, `action: change_request`, `capability: model_fit`, 영어·한국어 `explanation`, 최소 RAM이 이 기기에 맞는 카탈로그 모델 최대 3개를 담은 `ActionableError`다. 기기가 비어 있으면 맞지만 지금 다른 앱이 남긴 메모리에는 맞지 않는 모델은 다르게 다룬다. macOS가 보고하는 메모리 압박이 정상이면 빈 기기 예산으로 계획하고 로드한다. 그래서 바꾸려는 이전 모델이 차지한 메모리 때문에 모델 전환이 막히지 않는다. 그렇지 않으면 HTTP 503, `code: insufficient_memory`, `action: free_memory`, `retryable: true`로 로드를 멈추고, 설명에서 앱을 닫거나 더 작은 모델을 고르라고 안내한다. 빈 기기에도 맞지 않는 모델은 그 기기 예산을 기준으로 거부한다. 라이브러리 화면은 날것의 오류 대신 화면 언어로 된 설명과 그 모델 목록을 보여 준다. 맞는 실행은 계획 설명을 보고하고, 라이브러리는 이를 실행 계획으로 보여 준다.

## MLX 모델 실행

Python 워커(`latticeai/worker_app.py`)는 같은 6개 허용 목록 라우트 뒤에서 Apple Silicon용 MLX 모델을 실행한다. `config.json`에 `vision_config`, `vision_tower`, `image_token_index`, `image_token_id` 중 하나가 있거나 프로세서 설정 파일이 있으면 `mlx_vlm`으로, 아니면 `mlx_lm`으로 로드한다. 고른 로더가 실패하면 다른 로더를 시도한다. `/mlx/load`는 쓴 로더와 고른 이유를 보고한다.

MLX는 배열을 만든 스레드에 묶으므로 스레드 하나가 모델 로드, 언로드, 실행을 모두 맡는다. 템플릿에는 생각하지 않도록 요청하고(`enable_thinking=False`), 그래도 모델이 쓴 추론 글은 답변에서 뺀다(`latticeai/mlx_thoughts.py`). 호스트는 `LATTICEAI_WORKER_HOST_PID`로 자신의 프로세스 번호를 넘긴다. macOS와 Linux에서 워커는 2초마다 부모를 확인하고, 호스트가 사라지면 끝난다. Windows에서는 호스트가 워커를 Job Object에 넣고, 호스트가 사라지면 Windows가 워커와 워커가 시작한 프로세스를 모두 끝낸다. 이 설정에 실패해도 워커는 시작하며 로그에 남긴다. Windows 부분은 CI의 Windows 컴퓨터에서 Python 워커 대신 시험용 프로세스로 확인했다.

워커는 그 밖의 일을 하지 않는다. 불러온 모델 정보, 채팅, 에이전트 답변, 음성, 문서 분석은 호스트가 프로세스 안에서 직접 답한다(`runtime_api/in_process.rs`). 두 번째 호스트처럼 다른 종류의 워커에는 호스트에 모델이 없을 때만 묻는다.

MLX 로드가 워커에 닿기 전에 호스트는 모델 디렉터리의 safetensors 헤더를 읽고 같은 적합 계획기를 MLX 엔진으로 돌린다. 모든 층을 GPU에 두고, F16 캐시와 슬롯 하나를 쓴다. 가중치와 캐시가 메모리 예산을 넘는 모델은 나중에 메모리 부족으로 실패하는 대신 같은 HTTP 422 `model_too_large` 본문과 MLX 카탈로그 대안으로 거부한다. 맞는 로드는 결과에 `fit_plan`과 `explanation`을 함께 돌려준다. 헤더를 읽을 수 없는 디렉터리는 이전처럼 로드한다.

로드한 텍스트 모델마다 프롬프트 캐시(`latticeai/mlx_prompt_cache.py`)를 둔다. 요청은 이전 요청과 겹치는 가장 긴 토큰 접두부를 재사용하고 나머지만 프리필한다. 모델에는 항상 한 토큰 이상을 넣는다. 캐시는 모델당 최대 4개 항목을 두며, 바이트 예산을 넘으면 가장 오래 쓰지 않은 항목부터 버린다. 예산은 물리 메모리의 8분의 1이며 0.5 GiB에서 4 GiB 사이다. `LATTICEAI_MLX_PROMPT_CACHE_BYTES`로 바꿀 수 있고 `0`이면 캐시를 끈다. 요청에서 `"prompt_cache": false`를 보내도 된다. 3B 4비트 모델에서 직전 요청과 2,552토큰을 공유하는 2,565토큰 프롬프트의 첫 토큰 지연 중앙값은 1,240 ms에서 약 127 ms로 줄었다. 시험한 5개 사례 모두 캐시 사용 여부와 관계없이 그리디 출력이 같았다.

워커는 생성할 때마다 macOS 메모리 압박 수준(`kern.memorystatus_vm_pressure_level`)을 읽는다. `warning`이면 모델마다 가장 최근 캐시 항목만 남기고, `critical`이면 모든 프롬프트 캐시를 버린다. 두 경우 모두 MLX 버퍼 캐시도 비운다. `/mlx/sysinfo`는 최근 8번의 완화 조치와 현재 캐시 크기를 보여 준다.

요청은 `top_p`, `top_k`, `min_p`, `repetition_penalty`, `repetition_context_size`, `presence_penalty`, `frequency_penalty`, `seed`를 받는다. 텍스트 모델은 `mlx_lm`의 샘플러와 로짓 프로세서로 이 값을 받고, 비전 모델은 자신의 `stream_generate`가 받는 매개변수만 받는다. `LATTICEAI_MLX_WIRED_LIMIT_BYTES`, `LATTICEAI_MLX_MEMORY_LIMIT_BYTES`, `LATTICEAI_MLX_CACHE_LIMIT_BYTES` 또는 `/mlx/load` 본문의 같은 필드로 MLX 메모리 한도를 정한다. wired 한도는 장치의 권장 작업 세트를 넘지 않는다. `/mlx/generate`는 프롬프트·캐시·프리필 토큰 수, 프롬프트와 생성 속도, 최대 메모리, 종료 이유를 담은 `metrics`를 돌려준다. `/mlx/stream`은 `[DONE]` 앞에 같은 객체를 `metrics` 이벤트로 보낸다.

## 데스크톱 화면 메모리

화면은 편집한 필드를 약한 참조 집합으로 관리합니다. 셸이 화면 해제 가능 여부를 물으면 현재 연결된 입력란에서 저장하지 않은 변경을 확인합니다. 양식을 제거한 뒤 추적기가 강한 참조를 보유하지 않습니다. 편집한 입력란을 다시 붙이면 화면을 해제하지 않습니다. 포커스 복귀, 제거, 재연결과 사용자 입력에 따른 스크롤 복원 중단을 테스트합니다. 이 변경에 따른 WebView 메모리 수치는 별도로 측정하지 않았습니다.

창을 닫으면 바로 숨깁니다. 5초 뒤, 그다음에는 15초마다 셸(`src-tauri/src/rest.rs`)이 화면(`frontend/src/features/shell/rest.ts`)에 닫아도 되는지 묻습니다. 괜찮으면 화면이 상태를 넘기고 셸이 창을 없애 화면 프로세스를 끝냅니다. 앱, 트레이, 백엔드, Python 워커, 단축키는 계속 돕니다. 다시 열면 새 창을 만들고 주소, 대화, 쓰던 글, 붙인 이미지, 그래프 초점, 스크롤 위치, 창 크기와 위치를 되돌립니다.

다음 중 하나라도 해당하면 화면을 유지합니다.

- 답변이 나오는 중, 음성 대화나 회의 중, 녹음이나 파일 전송 중, 자료를 바꾸는 요청이 끝나지 않은 때
- 대화 상자가 열려 있거나, 처음 설정이 끝나지 않았거나, 되돌릴 수 없는 입력이 칸에 남은 때. 이때는 그 입력을 저장하거나 지운 뒤에 메모리를 돌려줍니다.
- 로그인 화면처럼 화면이 답하지 않는 때

긴급 정지와 화면·마이크 끄기는 셸과 호스트에 있어 화면이 없어도 동작합니다.

넘겨받은 상태와 세션 쿠키는 앱 메모리에만 두고 디스크에 쓰지 않습니다. 앱을 끝내면 사라집니다.

M5 맥 한 대에서 임시 자료 폴더로, 모델을 올리지 않고 쟀습니다. 값은 앱 프로세스와 그 앱의 WebKit 프로세스가 차지한 메모리(footprint)이며 상태마다 한 번 쟀습니다.

| 상태 | 고치기 전 | 고친 뒤 |
| --- | ---: | ---: |
| 창을 연 상태 | 523MB | 515MB |
| 닫고 25초 뒤 | 439MB | 308MB |
| 다시 연 상태 | 522MB | 510MB |

숨어 있는 동안 124MB를 쓰던 화면 프로세스가 없어졌습니다. 다시 열면 약 40ms 뒤 창이 보이고, 58~71ms에 페이지를 불러오며, 쓰던 글은 약 0.45초 뒤 입력칸에 돌아옵니다(세 번 측정). Windows(WebView2)와 Linux(WebKitGTK)도 같은 코드를 쓰지만 이 변경은 두 곳에서 컴파일도 측정도 하지 않았습니다.

## 데스크톱 앱 메모리

화면이 없어진 뒤에도 앱 프로세스가 약 288MB를 썼습니다. 대부분은 두 가지 때문이었습니다.

- 이전 빌드는 권한마다 원격 주소 패턴을 컴파일했습니다. 현재 셸은 시작할 때 선택한 백엔드 주소 하나로 원격 권한을 만듭니다. 정적 권한은 로컬 콘텐츠에 적용합니다. 페이지에서는 이벤트, 셸 토글 두 개, 호스트 상태와 주소 조회 및 폴더 선택 명령을 사용합니다. 아래 표는 이전 측정값입니다.
- 모델을 올릴 때 메모리 속도를 한 번 재면서 200MB를 씁니다. macOS 할당기는 다 쓴 이 공간을 돌려주지 않고 앱 몫으로 남겨 두었습니다. 이제 `rust/lattice-sys/src/scratch.rs`가 이 공간을 운영체제에서 직접 빌리고, 재고 나면 바로 돌려줍니다. 재는 크기와 방법은 같습니다.

같은 맥에서 같은 임시 자료로 상태마다 한 번 쟀습니다. 합계에는 WebKit 프로세스가 들어갑니다.

| 상태 | 고치기 전 합계 | 고친 뒤 합계 | 고치기 전 앱만 | 고친 뒤 앱만 |
| --- | ---: | ---: | ---: | ---: |
| 창을 연 상태 | 558MB | 330MB | 293MB | 61MB |
| 닫고 25초 뒤 | 318MB | 82MB | 293MB | 57MB |
| 다시 연 상태 | 552MB | 316MB | 295MB | 55MB |
| 모델을 올리고 두 번 답한 뒤 | 재지 않음 | 재지 않음 | 510MB | 72~76MB |

| 시간 | 고치기 전 | 고친 뒤 |
| --- | ---: | ---: |
| 앱을 켜고 서버가 답할 때까지 | 900~951ms | 228~281ms |
| 모델 올리기(Llama 3.2 3B, MLX) | 1.47~1.58초 | 1.48~1.57초 |
| 첫 답변의 첫 글자 | 321~347ms | 323~353ms |
| 두 번째 답변의 첫 글자 | 160~172ms | 156~174ms |

시간은 빌드마다 3~6번 켜서 쟀습니다. 새로 빌드한 앱을 맨 처음 켤 때 걸린 1.8초는 뺐습니다. 링크 최적화를 끈 로컬 시험 빌드의 값입니다. Python 워커와 모델의 메모리는 넣지 않았습니다.

창을 닫았을 때 남는 것과 그 이유입니다.

| 부분 | 크기(약) | 남는 이유 |
| --- | ---: | --- |
| 한국어 검색, 개인정보 가리기, 개념 추출에 쓰는 단어·패턴 판정기 | 14MB | 요청마다 다시 만들면 답변이 느려집니다. |
| 트레이, 메뉴, 창에 쓰는 macOS 프레임워크 객체 | 12MB | 시스템 라이브러리가 가지고 있습니다. |
| 시스템 라이브러리의 데이터, 스레드 스택, 페이지 표 | 10MB | AppKit과 WebKit을 쓰는 앱에는 모두 있습니다. |
| 서버의 경로, 설정과 그 밖의 상태 | 8MB | 트레이에서도 서버가 계속 돕니다. |
| SQLite 페이지 캐시 | 7MB | 줄이면 검색이 느려집니다. |
| WebKit의 공용 GPU·네트워크 프로세스 | 25MB | macOS가 앱을 위해 띄우고, 앱이 도는 동안 유지합니다. |

나머지는 할당기가 쓰는 블록 사이에 잡아 둔 공간입니다. 부분별 크기는 따로 돌린 분석에서 얻어 합이 꼭 맞지는 않습니다.

## 현재 Rust 검색 아키텍처 (`lattice-retrieval` & `lattice-knowledge`)

### 1. 사전 토큰화된 BM25F 사이드카 (`Bm25SidecarIndex` & `bm25_node_stats`)

- **사전 토큰화된 역색인 포스팅 리스트** (`rust/lattice-search/src/bm25/sidecar.rs`):
  `Bm25SidecarIndex`는 역색인 포스팅 리스트(`term -> TermPostings`), O(1) 문서 빈도 `df(t)` 조회, 사전 집계된 평균 필드 길이(`avgdl_title`, `avgdl_tags`, `avgdl_body`, `avgdl_meta`), 그리고 캐시된 위키링크, 해시태그, 제목, 엣지 인접 맵(`MAX_CACHED_EDGES = 50_000`)을 유지합니다. 채점에는 문서 인덱스와 필드별 빈도 네 개를 사용합니다. 공개 포스팅 API는 처음 조회할 때 노드 ID가 포함된 목록을 만들고 변경 시 폐기합니다. 갱신할 때는 변경된 레코드의 저장 통계 소유권을 넘겨받습니다.
- **영속적 필드 통계 하이드레이션 (`bm25_node_stats`)**: `bm25_node_stats` 테이블이 존재하면 사이드카가 사전 토큰화된 노드 필드 통계를 직접 로드하며, `bm25_node_stats`가 없는 읽기 전용 골든 픽스처에서는 스키마를 변경하지 않고 메모리에서 투명하게 통계를 계산합니다.
- **증분 동기화(Incremental sync)**: 쿼리마다 전체 코퍼스를 다시 토큰화하는 대신 `(node_id, updated_at, content_hash)`를 기준으로 변경된 노드만 증분 조정합니다.
- **수명 주기 인식 스코어링(Lifecycle-aware scoring)**: `Bm25SidecarIndex::score`는 내부적으로 `score_with_options(..., include_historical = false)`를 호출하여 대체된(`superseded`) 노드와 사용 중단된(`deprecated`) 노드를 기본 활성 검색에서 배제합니다(`include_historical = true`가 명시적으로 요청된 경우에만 가중치를 낮추어 포함).

### 2. 동시성 사이드카 스냅샷 캐시 (`SidecarCachePool`)

`rust/lattice-search/src/bm25/sidecar_cache.rs`에 구현되어 있습니다.

- **공유 읽기 동시성**: 각 캐시 엔트리는 `RwLock<Arc<Bm25SidecarIndex>>`를 저장합니다. 동시 쿼리 및 GraphRAG 리더들은 `Arc<Bm25SidecarIndex>` 스냅샷을 복제(clone)하여 순회나 점수 계산 동안 쓰기 락을 잡지 않고 병렬로 실행됩니다.
- **용량 제한 및 LRU 축출(Eviction)**:
  - 최대 캐시 엔트리 수: `MAX_CACHED_SIDECARS = 64`
  - 기본 최대 바이트 용량: `DEFAULT_MAX_CACHE_BYTES = 256 * 1024 * 1024` (256 MiB, `LATTICEAI_SIDECAR_CACHE_MAX_BYTES`로 재정의 가능)
  - 축출 로직은 엔트리 개수와 추정 메모리 사용량을 모두 고려하며 `SidecarCacheStats` 카운터(`cache_hits`, `cache_misses`, `incremental_updates`, `tokenized_nodes`, `sidecar_table_hits`, `subword_computed_nodes`)를 추적합니다.

### 3. GraphRAG 1-Hop 및 2-Hop 구조적 확장 (`graph_rag.rs`)

`rust/lattice-search/src/bm25/graph_rag.rs`에 구현되어 있습니다.

- **스냅샷 안전 확장**: `expand_knowledge_graph_with_snapshot`은 불변 `Bm25SidecarIndex` 스냅샷에서 직접 엣지 인접성을 읽고, 캐시되지 않은 노드 행은 SQL 수준의 워크스페이스 스코프 및 `KnowledgeLifecycleStatus` 필터를 통해 가져옵니다.
- **기본 순회 파라미터** (`GraphRagConfig::default()`):
  - `max_hops = 2`
  - `max_seeds = 12`
  - `max_neighbors = 40`
  - `hop1_decay = 0.68`
  - `hop2_decay = 0.38`
  - `include_historical = false`
- **관계 가중치**: `PART_OF` (1.00), `RELATES_TO` (0.95), `DEPENDS_ON` (0.92), `USES` / `IMPLEMENTS` (0.90), `MENTIONS` / `REFERENCES` (0.85), `DERIVED_FROM` / `SUMMARIZES` (0.82), `HAS_TAG` / `WIKILINK` / `SHARED_CONCEPT` (0.80), 기본 폴백 (0.68).

### 4. 벡터 검색 및 `EmbeddingIndexContract` (`vector.rs` & `embeddings.rs`)

- **네이티브 HNSW**는 SQLite 벡터를 사용하고 데이터베이스, 임베딩 모델, 차원별로 그래프를 캐싱합니다. SQLite 변경 감지로 쓰기 후 그래프를 갱신합니다. 최대 256개 후보를 조회하고 워크스페이스와 수명 주기 범위 안에서 정확한 코사인 유사도로 재채점합니다. 범위가 좁으면 제한된 정밀 스캔으로 전환합니다. `LATTICEAI_NATIVE_HNSW=0` 또는 `LATTICEAI_VECTOR_INDEX=brute`로 정밀 검색을 선택할 수 있습니다. 메모리에서는 단위 벡터를 1,024행 고정 폭 블록에, 0층 이웃을 48칸 고정 `u32` 행에 두고, 위층은 그 층에 오르는 노드에만 만들며, ID는 `Arc<str>`로 공유합니다. 스냅샷은 `LATHNSW1` 바이트를 그대로 유지하되 SQLite 블롭으로 바로 스트리밍해 저장·적재할 때 전체 페이로드를 버퍼에 담지 않습니다. 384차원 벡터 20,000개에서 측정한 결과, 벡터를 뺀 노드당 부가 메모리는 948바이트에서 450바이트로, 스냅샷 저장에 드는 추가 메모리는 67.8MB에서 64KiB로, 적재에 드는 추가 메모리는 35.7MB에서 67KiB로 줄었습니다(`hnsw_memory_footprint`). 배치 시험은 갱신·삭제가 섞인 그래프의 스냅샷 SHA-256과 질의 결과를 이전 배치가 만든 값에 고정합니다. 캐시된 그래프는 메모리 원장에 `native_hnsw_cache`로 등록되며, 경고 이상의 압력에서는 가장 큰 그래프부터 내보내고 다음 질의 때 스냅샷에서 다시 만듭니다.
- **계약으로 보호되는 검색**: `EmbeddingIndexContract`(`lattice-knowledge::embeddings`; 텍스트 임베딩은 ONNX Runtime으로 네이티브 실행되며 인덱스 ID는 `onnx:<name>:<dim>`)가 `provider`, `model_id`, `dimension`, `normalization`, `passage_mode`, `query_mode`, `index_version`의 일치 여부를 강제하여, 호환되지 않는 벡터 공간을 섞는 대신 `IngestStatus::ReindexRequired`를 보고합니다. 다른 모델의 벡터는 오래된 것(`needs_reindex`)으로 보고됩니다. 텍스트 모델이 설치되지 않았으면 BM25/키워드 검색만 실행하고 `unavailable`을 보고합니다.

### 활성 성능 및 계약 검증

v12.7+ Rust 사이드카에 대한 별도의 엔드투엔드 처리량/지연 시간 스윕은 이 문서에 새로 캡처되어 있지 않으므로 아래의 과거 v9.6.0/v11.1.0 Python 수치를 Rust `SidecarCachePool` 경로로 외삽하지 마십시오. 활성 BM25F, GraphRAG 및 벡터 계약 동작은 다음 명령어로 검증할 수 있습니다.

```bash
cargo test --manifest-path rust/Cargo.toml -p lattice-retrieval --tests
```

---

## 네이티브 경로 벤치마크

`npm run bench:native`는 최적화된 Rust 벡터 검색을 측정하고 고정된 Python 응답과 추출 및 파싱 결과를 비교합니다. macOS arm64에서 결정적으로 생성한 64차원 벡터 10,000개로 후속 질의 40회의 지연 시간을 14.8.0 Python 워커 기준값과 비교합니다. 목표는 후속 질의 p50을 3배 이상 개선하는 것입니다. 측정 범위는 후보 조회이며, 기준값에는 워커의 루프백 HTTP 지연이 포함됩니다. 첫 호출에는 인덱스 구축이 포함됩니다.

폴더 수집은
LLM 없이 영어, 한국어, 혼합 언어, 코드 픽스처로 만든 Markdown 파일 1,000개를
비어 있는 그래프에 저장합니다. 별도의 실행에서는 수집 도중 워커를 중지한 뒤
네이티브 규칙이 계속 개념을 추출하는지 확인합니다. 파서는 DOCX, PPTX 및
50,000셀 XLSX로 측정합니다. 웜 p50 기준은 폴더 수집 2배, DOCX 및 PPTX
5배, 대형 XLSX 10배입니다.

- [14.8.0 워커 기준선](../../output/bench/v14.9.0/baseline_14.8.0.json)
- [네이티브 벡터 측정값](../../output/bench/v14.9.0/native_vector_14.9.0.json)
- [네이티브 추출 및 문서 파싱 측정값](../../output/bench/v14.9.0/native_paths.json)
- [고정된 추출 및 파싱 테스트 데이터](../../rust/fixtures/native_parity/FROZEN.md)

## 빌드 프로필

Rust 워크스페이스는 일상 릴리스 빌드, 벤치, `perf_bench`에 크레이트 간 ThinLTO와 코드 생성 단위 16개를 지정한 `release` 프로필을 쓴다. `cargo build --profile dist`는 여기에 Fat LTO와 코드 생성 단위 1개를 더한다. 데스크톱 셸 `src-tauri`는 별도 Cargo 루트라서 워크스페이스 프로필을 상속하지 않는다. 배포 설치 파일은 `tauri build`가 이 셸의 `release` 프로필로 만들기 때문에, 그 프로필에 Fat LTO와 코드 생성 단위 1개를 넣었다. tokio는 패닉한 태스크를 되감기로 격리하므로 `panic = "abort"`는 쓰지 않는다.

M5 32 GiB에서 Rust 1.100.0으로 빈 대상 디렉터리에 `lattice-host`를 빌드해 잰 값이다.

| 프로필 | 클린 빌드 | `lattice-platform` 수정 후 재빌드 | 스트립한 실행 파일 | 1만 벡터 웜 p50 | 1만 색인 구축 | 그래프 배치 p50 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 기본 release | 96초 | 24초 | 84.3 MB | 0.152 ms | 826 ms | 5.75 ms |
| Thin LTO | 112초 | 64초 | 85.0 MB | 0.154 ms | 840 ms | 5.59 ms |
| Fat LTO, 단위 1개 | 241초 | 178초 | 69.6 MB | 0.131 ms | 721 ms | 5.62 ms |

시간은 `perf_native_paths`를 세 번 실행한 중앙값이다. 이 실험에서 ThinLTO를 적용하자 재빌드 시간은 두 배 넘게 늘었고 런타임 측정값의 차이는 3% 이내였다. Fat LTO는 벡터 검색과 색인 구축을 13~16% 빠르게 했고 실행 파일을 17% 줄였다. 이 정도면 배포 빌드에서만 빌드 시간을 치를 만하다.

처음에는 macOS에서 LTO 빌드가 링크에 실패했다. ONNX Runtime의 CoreML 객체가 `__isPlatformVersionAtLeast`를 호출한다. LTO가 없으면 Rust 표준 라이브러리의 약한 정의가 이를 채운다. LTO에서는 네이티브 코드만 이 정의를 참조하므로 정의가 제거되었다. 이제 `rust/lattice-rag/build.rs`가 macOS에서 Xcode의 `libclang_rt.osx.a`를 링크하며, 그 강한 정의가 약한 정의보다 우선한다. Fat LTO 데스크톱 셸은 macOS arm64와 `cargo xwin`을 통한 Windows x64에서 빌드된다.

## 명령어 수 벤치

`rust/lattice-bench`에는 결정적인 픽스처와 Valgrind 기반 벤치가 있다. 벤치는 [gungraun](https://crates.io/crates/gungraun) 0.20.1로 작성했으며, 노드 2,000개 BM25F 질의, 벡터 5,000개 HNSW 질의, Markdown 1 MiB 청크 분할, 모델 행동 100건 파싱, SSE 프레임 2,000개, 프롬프트 컴파일을 다룬다. 픽스처 준비 비용은 세지 않는다. Valgrind는 macOS와 Windows에서 돌지 않으므로, 고정한 도구 사슬을 담은 Ubuntu 24.04 컨테이너에서 실행한다.

```sh
scripts/instruction_bench.sh check
scripts/instruction_bench.sh update
```

`check`는 벤치별 명령어 수를 `rust/lattice-bench/baselines/<host>.json`과 비교하며, 기록한 허용 오차(1%)를 넘으면 실패한다. 컴파일러가 바뀌면 명령어 수도 바뀌므로 `rustc` 버전이 다르면 비교하지 않는다. `update`는 의도한 변경이나 도구 사슬 갱신 뒤에 기준선을 새로 기록한다. 픽스처가 각 경로를 여전히 실행하는지는 어디서든 `cargo test -p lattice-bench`로 확인한다.

arm64 Linux 기준값은 수집 크레이트 분리 전 제품 커밋 `17aa37c5`에 현재 벤치 래퍼와 ThinLTO를 적용해 측정했다. 체크아웃마다 Docker 타깃 볼륨을 따로 사용하므로 대조군과 변경 트리가 상대편에서 빌드된 크레이트를 재사용할 수 없다. Callgrind는 Gungraun 래퍼에 진입하면 계수를 시작한다. 래퍼 안에서 반복자 코드가 계수를 다시 전환하지 않도록 행동·SSE 파싱 루프를 인라인되지 않는 함수로 옮겼다. 이전 래퍼는 같은 제품 빌드에서 행동 100건을 151개, SSE 2,000프레임을 38개 명령으로 기록했다. 계측 경계를 고친 뒤 각각 11,159,441개와 24,088,516개가 측정됐다. 이 제품 커밋의 프롬프트 컴파일은 안정 접두사 해시도 계산하므로 이전 기준 5,542개에서 84,558개 명령으로 늘었다.

HNSW 층 탐색은 방문한 노드를 표준 무작위 해셔를 쓰는 `HashSet<usize>`에 기록했다. 그래서 명령어 수가 프로세스마다 다른 시드에 따라 달라졌고, 같은 트리를 두 번 측정해도 3.2% 차이가 나 1% 허용 오차를 넘었다. 이제 탐색은 그래프 크기에 맞춘 비트셋(`native_hnsw/visited.rs`)에 방문한 슬롯을 표시한다. 연속 두 번 측정한 5,000벡터 질의가 모두 554,747개 명령으로 1,548,424개에서 줄었고, 배치 동등성 시험이 결과와 스냅샷 바이트가 같음을 확인한다. 기준선은 이 항목만 다시 기록했다.

같은 15개 세그먼트를 두 가지 경로로 컴파일한다. 기존 컴파일러(`3c1c2114`)는 메시지만 반환할 때 84,558개, 보고서까지 반환할 때 89,495개 명령을 실행했다. 쓰이지 않는 해시를 생략한 결과 메시지 전용 경로는 5,385개(93.6% 감소)가 됐다. 컴파일 보고서는 두 해시를 담고 관문은 세션 해시를 추적에 기록한다. 세션 구간을 한 번 해시하고 그 상태에서 안정된 접두사 끝까지 이어서 계산하면 72,639개(18.8% 감소)다. 이 픽스처는 프롬프트 조립의 CPU 작업량을 잰다. 엔진 캐시 재사용률과 첫 토큰 지연은 별도로 측정한다.

그 뒤 작업 공간을 검색 엔진, 수집 코어, 추론, 저장소, 플랫폼 코어, 플랫폼 상태, 플랫폼 지식 크레이트로 나누었고, 모든 HTTP 요청이 자기 `ExecContext`를 갖게 했다. `4669a632`에서 `scripts/instruction_bench.sh check`를 다시 돌린 결과 일곱 벤치 모두 기록된 기준선과의 차이가 0.073% 이내였다. 가장 큰 변화는 BM25 질의(+0.073%)와 Markdown 청크 분할(+0.034%)이다. 크레이트 계획이 1차 분할에 둔 ±2% 한도를 충족하며, 이때 임계 크레이트 경로는 104,774줄이다(`cargo xtask layers`).

이어진 2차 분할(WP2.5)에서는 마지막 L3→L3 `layers` 경고 2건을 해소하고 `lattice-retrieval-eval`, `lattice-perf`, `lattice-retrieval-state`, `lattice-api-brain`, `lattice-hnsw`, `lattice-gateway-core`, `lattice-platform-tools`, `lattice-chat-core`, `lattice-api-memory`, `lattice-graph-integrity`를 분리했다. `10fa90af` 기준 `cargo xtask layers`는 47개 워크스페이스 크레이트 전체 경고 0건, 임계 경로 75,772 / 304,137줄(24.9%, 초기 170,186줄 60.2% 대비 단축)을 보고한다(`lattice-base -> lattice-store -> lattice-inference -> lattice-core -> lattice-retrieval-engine -> lattice-chat -> lattice-host`). M5 32 GiB에서 `CARGO_INCREMENTAL=0`, `cargo check -j 4 -p lattice-host --timings`로 실측한 결과, `lattice-base` 수정 후 워크스페이스 34개 유닛 전체 재검사는 벽시계 6.79초(사용자 CPU 16.08초; 최장 단일 유닛 `lattice-agent` 1.68초, `lattice-backends` 1.60초, `lattice-core` 1.51초, `lattice-platform-core` 1.06초, `lattice-retrieval-engine` 1.04초)였고, 증분 재검사는 `lattice-chat` 수정 시 1.83초, `lattice-platform-tools` 수정 시 2.07초, `lattice-graph-integrity` 수정 시 2.07초였다.

3차 분할(WP3.4)에서는 `lattice-supervisor`, `lattice-extract`, `lattice-harness-support`를 추가로 분리했다. `776d5f90` 기준 `cargo xtask layers`는 50개 워크스페이스 크레이트 전체 경고 0건, 임계 경로 69,972 / 304,507줄(23.0%)을 보고한다(`lattice-harness-api -> lattice-resource -> lattice-agent -> lattice-platform-tools -> lattice-host`). 같은 M5 환경에서 `CARGO_INCREMENTAL=0`, `cargo check -j 4 -p lattice-host --timings`로 다시 실측한 결과, `lattice-base` 수정 후 워크스페이스 37개 유닛 전체 재검사가 6.79초에서 5.91초로 줄었다(최장 단일 유닛 `lattice-agent` 1.63초, `lattice-backends` 1.40초, `lattice-core` 1.35초, `lattice-platform-core` 0.97초, `lattice-retrieval-engine` 0.89초).

## 추론 관문 지연

기준 장비에서 `cargo bench --locked --manifest-path rust/Cargo.toml -p lattice-bench --bench gateway`를 실행한다. 같은 15개 세그먼트를 제품 추론 포트에 보내고 프로세스 안에서 준비한 응답을 반환한다. 각 호출의 측정 구간에는 라우팅, 프롬프트 컴파일, 샘플링 설정, 출력 검사, 토큰 집계, 유한 추적 버퍼 기록이 들어간다. 픽스처 생성, 토큰화, 전송, 실제 모델 실행은 측정 구간에서 제외한다.

방식별로 256회 예열한 뒤 개별 호출 10,000건을 시간순이 아닌 소요 시간 기준으로 정렬해 9,900번째 값(p99)을 출력하고 Criterion을 실행한다. Apple M5 32 GiB에서 컴파일된 메시지와 요청 옵션의 소유권을 백엔드로 옮겼을 때 단일 응답 p99는 13.08 µs, 한 조각 스트림은 10.17 µs였다. 둘 다 관문 예산 1,000 µs 이내다. 같은 픽스처에서 변경 전(`c151356c`) 값은 각각 13.96 µs, 7.79 µs였다. 스트림의 Criterion 중심 추정치는 7.76→7.00 µs로 줄었지만 이번 측정에서 p99는 증가했다. 단일 응답은 재시도에 쓸 백엔드 요청 사본 하나를 유지한다. 같은 장비에서 다시 실행하자 단일 응답 p99는 20.67 µs, 스트림 p99는 9.12 µs였고 Criterion 추정치는 7.74 µs와 7.46 µs였다. 개별 호출의 꼬리 지연은 실행마다 달라지므로 회귀 여부는 Criterion 중심 추정치로 비교하고, p99는 1,000 µs 예산 충족 여부 판단에만 쓴다.

## 할당자 벤치마크 (D5)

릴리스 모드로 `lattice-bench` 할당자 예제 세 가지(`allocator_system`, `--features allocator-mimalloc --example allocator_mimalloc`, `--features allocator-jemalloc --example allocator_jemalloc`)를 실행해 유휴 물리 점유량, 문서 5,000건 증분 수집·BM25 색인(10,000청크, 20,000노드) 중 피크 점유량, 해제 직후 및 60초 안정화 뒤 점유량, 수집 시간, BM25 처리량을 비교한다.

**M5 32 GiB 실측(macOS arm64, AC 전원, 정상 열 상태).**

| 할당자 | 유휴 `phys_footprint` | 피크 `phys_footprint` | 해제 직후 `phys_footprint` | 60초 후 `phys_footprint` | 5,000건 수집 | BM25 QPS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `system` (`libmalloc`) | 2.92 MiB | 898.69 MiB | 9.88 MiB | 9.88 MiB | 62.00 s | 27.08 |
| `mimalloc` (`0.1.52`) | 3.94 MiB | 1,026.55 MiB | 979.64 MiB | 979.64 MiB | 60.93 s | 36.97 |
| `jemalloc` (`0.7.0`) | 4.09 MiB | 1,353.72 MiB | 1,272.13 MiB | 1,272.13 MiB | 62.14 s | 32.83 |

macOS에서는 `system`(`libmalloc`)이 해제 직후 피크 물리 점유량의 98.9%를 즉시 OS에 반환(`898.69 MiB -> 9.88 MiB`)한 반면, `mimalloc`과 `jemalloc`은 명시적 퍼지 없이 60초 뒤에도 각각 979.64 MiB, 1,272.13 MiB를 유지했다. `system` 할당자로 이어서 실행한 5주기 혼합 수집·질의 시험(`--documents 1000 --settle-seconds 5 --mixed-seconds 30`)에서도 해제 직후 `phys_footprint`가 5주기 모두 정확히 `5.13 MiB`(`5,374,744 B`, 주기당 증가 `0 B`)로 유지되었다. 따라서 macOS에서는 로컬 LLM 가중치와 KV 캐시에 최대 통합 메모리를 남기기 위해 기본 시스템 할당자를 유지한다.

**Linux 실측(`ubuntu-latest`, x86_64, 커널 `7.0.0-1020-azure`, AMD EPYC 9V74, RAM 15.61 GiB, 4 vCPU, 지표 `linux_pss`, GitHub Actions 실행 `47618161450`).**

| 할당자 | 유휴 `linux_pss` | 피크 `linux_pss` | 해제 직후 `linux_pss` | 60초 후 `linux_pss` | 5,000건 수집 | BM25 QPS | 혼합 부하 (`1,000`건, `30 s`) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `system` (`glibc`) | 1.32 MiB | 1,897.29 MiB | 1,642.11 MiB | 1,642.22 MiB | 140.19 s | 12.47 | 3주기 (`354.76 -> 354.76 MiB`) |
| `mimalloc` (`0.1.52`) | 5.70 MiB | 1,331.80 MiB | 1,082.15 MiB | 1,082.15 MiB | 140.28 s | 18.14 | 3주기 (`252.58 -> 251.84 MiB`) |
| `jemalloc` (`0.7.0`) | 2.09 MiB | 1,608.20 MiB | 1,313.26 MiB | 1,313.26 MiB | 141.51 s | 15.69 | 3주기 (`234.42 -> 242.41 MiB`) |

Linux(`glibc`)에서는 `system`이 60초 후에도 `1,642.22 MiB`를 유지한 반면, `mimalloc`은 피크 PSS를 `29.8%`(`1,897.29 -> 1,331.80 MiB`), 60초 안정화 PSS를 `34.1%`(`1,642.22 -> 1,082.15 MiB`) 낮추고 BM25 처리량을 `45.5%`(`12.47 -> 18.14 qps`) 높였으며 3주기 혼합 부하 PSS도 안정적(`252.58 -> 251.84 MiB`)으로 유지했다. Linux에서는 `mimalloc`이 가장 우수하며 `--features allocator-mimalloc`으로 선택할 수 있다.

**Windows 실측(`windows-latest`, x86_64, Windows 26100 24H2, AMD EPYC 9V45, RAM 15.99 GiB, 4 vCPU, 지표 `windows_private_commit`, GitHub Actions 실행 `47618161450`).**

| 할당자 | 유휴 커밋 | 피크 커밋 | 해제 직후 커밋 | 60초 후 커밋 | 5,000건 수집 | BM25 QPS | 혼합 부하 (`1,000`건, `30 s`) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `system` (Windows Heap) | 1.11 MiB | 1,243.72 MiB | 12.90 MiB | 12.90 MiB | 686.84 s | 11.91 | 1주기 (`6.96 MiB`) |
| `mimalloc` (`0.1.52`) | 4.62 MiB | 1,088.02 MiB | 1,043.91 MiB | 1,044.08 MiB | 643.95 s | 19.63 | 1주기 (`229.13 MiB`) |

Windows에서는 `system`이 해제 직후 피크 프라이빗 커밋의 `99.0%`를 즉시 OS에 반환(`1,243.72 MiB -> 12.90 MiB`, 혼합 부하 `6.96 MiB`)한 반면, `mimalloc`은 피크 커밋(`−12.5%`)과 BM25 처리량(`+64.8%`)에서는 앞섰으나 명시적 퍼지 없이 60초 뒤에도 `1,044.08 MiB`를 유지했다. 따라서 Windows에서도 로컬 LLM 가중치와 KV 캐시에 최대 호스트 메모리를 남기기 위해 기본 `system` 할당자를 유지한다.

## 실기기 Metal GPU 게이트 실측 (M5 32 GiB)

아래 측정은 모두 Apple M5(통합 메모리 32 GiB, macOS arm64, AC 전원, 정상 열 상태)에서 온도 `0`, 시드 `42`, 검증된 로컬 모델 다이제스트로 실행했다.

### MLX 워커 다회차 프롬프트 캐시 (WP1.4)

`latticeai/worker_app.py`(`mlx 0.31.2`, `mlx_lm 0.31.3`, `mlx_vlm 0.5.0`)와 `perf_bench run --engine-kind mlx-worker --workloads w1 --repetitions 3 --max-tokens 64`로 측정했다.

| 모델 | 로더 | 프롬프트 캐시 | TTFT p50 | 웜 TTFT p50 | 웜 TTFT 변화 | 웜 재사용률 | 디코드 tok/s |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| `Llama-3.2-3B-Instruct-4bit` | `mlx_lm` | `off` | 280.3 ms | 282.4 ms | — | 0.0% | 58.7 |
| `Llama-3.2-3B-Instruct-4bit` | `mlx_lm` | `on` | 116.5 ms | 116.3 ms | **−58.8%** | 94.1% | 59.7 |
| `Qwen3.8-27B-4bit` | `mlx_vlm` (APC) | `off` | 2,879.2 ms | 3,047.0 ms | — | 0.0% | 7.8 |
| `Qwen3.8-27B-4bit` | `mlx_vlm` (APC) | `on` | 2,501.0 ms | 2,698.7 ms | −11.4% | 15.4% | 7.5 |

`mlx_lm` 경로는 WP1.4의 다회차 채팅 TTFT p50 50% 이상 감소 기준을 충족한다(웜 −58.8%, 전체 −58.4%). 하이브리드 순환+어텐션 VLM인 `Qwen3.8-27B-4bit`의 APC 캐시는 웜 TTFT −11.4%, 재사용률 15.4%로 측정되어 한계와 함께 별도 기록한다.

### 엔진 카탈로그 대조 (Phase 0 D3) 및 KV 양자화 행렬 (Phase 0 D4)

- **D3 카탈로그 스냅샷 (M5 32 GiB)**: `llama-server` 9270에서 `Qwen3.5-9B-Q4_K_M`은 W1 웜 TTFT 992.8 ms / 디코드 20.5 tok/s, `Qwen3.6-35B-A3B-Q4_K_M`은 671.9 ms / 31.3 tok/s를 기록했다. `mlx-lm`/`mlx-worker`에서는 `Qwen3.8-27B-4bit`이 731.8 ms(`mlx-lm` 서버) / 7.5–7.8 tok/s, `Llama-3.2-3B-Instruct-4bit`이 116.3 ms(캐시 켬) / 59.7 tok/s였다. 동일 아키텍처의 GGUF+MLX 쌍이 로컬에 아직 없어 엔진 간 직접 순위 확정은 열어 둔다.
- **D4 KV 양자화 (짝지은 33건: RAG 27 + 16k 바늘 3 + 32k 바늘 3, 최대 128토큰)**:

| 모델 및 엔진 | 정밀도 | 바늘 (16k+32k) | RAG 통과 | 바뀐 응답 | 회귀 | 최대 메모리 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `Qwen3.6-35B-A3B-Q4_K_M` (`llama-server` 9270, 36,864 문맥, FA 켬) | `f16` | 6/6 | 12/27 | 기준 | 0 | 2.56 GB (`peak_physical_bytes`) |
| `Qwen3.6-35B-A3B-Q4_K_M` (`llama-server` 9270, 36,864 문맥, FA 켬) | `q8_0` | 6/6 | 12/27 | 3/27 (`q-037`) | 0 | 2.22 GB |
| `Qwen3.6-35B-A3B-Q4_K_M` (`llama-server` 9270, 36,864 문맥, FA 켬) | `q4_0` | 6/6 | 12/27 | 0/33 | 0 | 2.02 GB |
| `Llama-3.2-3B-Instruct-4bit` (`mlx_lm 0.31.3`, 28 KV층) | `f16` | 6/6 | 12/27 | 기준 | 0 | 6.09 GB (`mlx_peak_bytes`) |
| `Llama-3.2-3B-Instruct-4bit` (`mlx_lm 0.31.3`, 28 KV층) | `q8` | 6/6 | 12/27 | 0/33 | 0 | 6.42 GB |
| `Llama-3.2-3B-Instruct-4bit` (`mlx_lm 0.31.3`, 28 KV층) | `q4` | 6/6 | 9/27 | 9/27 | 6 (`q-006`, `q-037`) | 5.47 GB |

MLX에서는 `q8`이 `f16`과 바이트 단위로 동일(0/33 변동)하지만 최대 Metal 메모리가 오히려 늘어(`6.09 -> 6.42 GB`) 기본값으로 `f16`을 유지할 근거가 되었고, `q4`는 RAG 회귀(`12/27 -> 9/27`)가 발생해 압력 전용으로 유지한다. `llama-server` 9270의 `Qwen3.6-35B-A3B-Q4_K_M`에서는 `q8_0`과 `q4_0` 모두 회귀가 0건이었다.

### 모델별 정답률 (16.1.2)

`datasets/rag_eval_v1.json`의 320문항 가운데 같은 80문항을 온도 `0`, 최대 256토큰으로 풀었다. "정답", "출처", "둘 다"는 정해진 JSON 형식을 지킨 답만 센다. 마지막 열은 코드 블록 안의 JSON도 인정한 값이다.

| 모델 | 엔진 | 정답 | 출처 | 둘 다 | 정답(코드 블록 인정) |
| --- | --- | ---: | ---: | ---: | ---: |
| `Gemma-4-e2b-4bit` | MLX | 55 | 56 | 46 | 72% |
| `Llama-3.2-3B-Instruct-4bit` | MLX | 52 | 46 | 29 | 65% |
| `Qwen3.5-9B-Q4_K_M` | llama.cpp | 56 | 38 | 28 | 70% |
| `Qwen3.6-35B-A3B-Q4_K_M` | llama.cpp | 56 | 36 | 24 | 70% |
| `Qwen2.5-0.5B-Instruct` | llama.cpp | 40 | 16 | 16 | 50% |
| `Gemma-4-26b-4bit` | MLX | 4 | 4 | 4 | 80% |

80문항 가운데 75문항만 검색이 근거를 찾았으므로 어떤 모델도 100%가 될 수 없다. `Gemma-4-26b-4bit`은 80개 답 가운데 76개를 코드 블록으로 감싸 엄격한 형식에서 탈락했다. 320문항 전체에서는 `Gemma-4-e2b-4bit`이 206문항(코드 블록 인정 시 73%), `Llama-3.2-3B-Instruct-4bit`이 177문항(56%)을 맞혔다. 컴퓨터 한 대에서 모델마다 한 번씩 잰 값이므로 작은 차이에는 의미가 없다.

### 큰 문서의 벡터 저장 (16.1.2)

`write_vectors_with`를 384차원, 개발 빌드로 두 번씩 쟀다. 조각 1,000개는 고치기 전 22.1ms와 22.0ms, 고친 뒤 21.7ms와 20.9ms로 차이가 없다. 10,000개는 293.8ms와 291.9ms에서 229.7ms와 238.1ms로 약 20% 줄었다. 임베딩을 계산하는 시간은 넣지 않았다.

### LLM 쿼리 재작성 벤치마크 (16.1.3)

warm 상태의 로컬 Ollama `qwen2.5:3b`(재작성 타임아웃 2.5초, 로컬 전용·클라우드 폴백 금지)에서 `cargo test --release --locked --manifest-path rust/Cargo.toml -p lattice-search --features eval --test rag_rewrite_bench -- --ignored --nocapture`로 `datasets/rag_eval_v1.json`(320문항, 248 채점)과 `datasets/rag_eval_ko_v1.json`(28문항, 26 채점)을 실측했다.

| 데이터셋 | 모드 | 채점 문항 | Recall@5 | 전체 p95 (ms) | 트리거 수 | 채택 수(적중률) | 재현율 개선 | 재작성 p95 (ms) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `datasets/rag_eval_v1.json` | Rewrite OFF | 248 | `0.9496` | `14.76` | `0` | `0 (0.00%)` | `0` | `0.00` |
| `datasets/rag_eval_v1.json` | Rewrite ON (`qwen2.5:3b`) | 248 | `0.9496` | `1491.54` | `170` | `3 (1.76%)` | `0` | `1571.00` |
| `datasets/rag_eval_ko_v1.json` | Rewrite OFF | 26 | `1.0000` | `8.49` | `0` | `0 (0.00%)` | `0` | `0.00` |
| `datasets/rag_eval_ko_v1.json` | Rewrite ON (`qwen2.5:3b`) | 26 | `1.0000` | `978.71` | `6` | `0 (0.00%)` | `0` | `1055.00` |

규칙+확장 검색만으로 이미 `15 ms` 미만 p95에서 영어 `0.9496`, 한국어 `1.0000`의 Recall@5를 달성하는 반면, LLM 재작성은 근거 부족·기권 턴에서 약 `1.0~1.5초`의 p95 지연을 추가하면서도 채택률이 `1.76%`(벤치마크 재현율 향상 `0`건)에 그쳐 Fast 모드 기본값은 OFF(`LATTICEAI_QUERY_REWRITE=1` 옵트인)로 유지한다. 프론트엔드 번들의 경우 Vite 8.4.5(Rolldown)가 `three`, `cytoscape`, `reactflow`를 이미 초기 로딩 밖 지연 청크로 분리해 초기 정적 gzip JS `149.8 KiB`(예산 `150.0 KiB`)를 지키며, 정적 `manualChunks` 강제 지정 시 `155.0~197.7 KiB`로 회귀해 미적용했다.

### 25과제 적응형 하네스 행렬 (WP1.1, WP1.2, WP2.4)

`scripts/benchmark_adaptive_harness.py`로 고정 `llama-server` 9270(16,384 문맥, 1슬롯, `--reasoning off --cache-ram 0`, `LATTICEAI_AGENT_EXECUTE_TOKENS=512`, `LATTICEAI_AGENT_VERIFY_TOKENS=256`)에서 측정했다.

| 모델 | 조건 | 통과 | 배치 재사용률 | 엔진 재사용률 | 복구 수 | 과제 벽시계 p50 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `Qwen3.5-9B-Q4_K_M` | `standard:legacy` | 20/25 (80.0%) | 73.60% | 35.74% | 0 | 15.6 s |
| `Qwen3.5-9B-Q4_K_M` | `adaptive:legacy` | 20/25 (80.0%) | 73.60% | 35.74% | 0 | 19.0 s |
| `Qwen3.5-9B-Q4_K_M` | `adaptive:stable` | **21/25 (84.0%)** | 78.76% | 38.86% | 0 | 19.3 s |
| `Qwen3.5-0.8B-Q4_K_M` | `standard:legacy` | 5/25 (20.0%) | 74.57% | 45.31% | 16 | 5.1 s |
| `Qwen3.5-0.8B-Q4_K_M` | `adaptive:stable` | **10/25 (40.0%, +20.0pp)** | 72.96% | 27.70% | 32 | 5.8 s |

- **WP1.2 루프율 감사**: 9B/0.8B 25과제 실행과 D4 35B/3B 행렬의 실모델 생성 323건 전수 검사에서 반복 루프 종료는 `0/323`(`0.000%`, `< 0.5%` 게이트 충족)이었다.
- **남은 격차**: WP1.1은 9B 무회귀(`20/25 -> 21/25`, 배치 재사용률 +5.16pp)를 확인했으나 에이전트 배치 재사용률(`78.76%`)이 85% 미만이고 채팅 재사용률도 70% 미만이다. WP2.4 향상폭(0.8B +20.0pp, 9B +4.0pp)은 목표(+40pp / +15pp) 아래이며, WP3.3 병렬 `best_of_n`은 아직 `harness_bench` 실모델 A/B에 연결되지 않았다.

### 연속 혼합 부하 메모리 실측 (§9.13)

M5 32 GiB에서 `allocator_system --documents 2000 --settle-seconds 60 --mixed-seconds 180`으로 측정했다. 유휴 `5.95 MiB`, 초기 2,000건(8,001노드) 배치 피크 `521.45 MiB`, 해제 직후 및 60초 안정화 `385.61 MiB`, 이어진 `181.7 s` 동안의 12주기 연속 혼합 수집+BM25 부하에서 해제 후 `phys_footprint`는 `115.16–161.66 MiB` 범위로 상한을 유지했고(11주기에서 `131.84 MiB`로 재수렴), OOM `0`회, BM25 `87.0–95.7 qps`, 고정 메모리 예약 상수 `0`개(`SYSTEM_RESERVE_MB` 제거)를 확인했다. 실물 8 GiB/16 GiB 2시간 혼합 부하, 60초 내 유휴 +20% 이내 복귀, 이전 기준선 대비 유휴 −30%, 10분 라이브 호스트 원장 미추적량 증가는 미측정으로 남긴다.

### Qwen4-35B-A3B 멀티모달 + Engram SSD 오프로드 (M5 32 GiB, `llama.cpp` 1.1.1 빌드 12977)

`llama-server` 1.1.1(빌드 `12977`, 커밋 `1579b0254`), `Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf`(2-샤드, 총 32.0 GB), `--mmproj mmproj-BF16.gguf`(902.8 MB), `--lora qwen4-35b-a3b-multilingual-fix.gguf`(14.5 MB, GGUF `general.type=adapter` / `adapter.type=lora` 헤더 기반 자동 감지), `--load-mode mmap --lazy-mode on --override-tensor per_layer_token_embd=CPU -fa on -ngl 99 -c 16384 --parallel 1 --jinja`, 샘플링 `temperature=1.0`, `top_p=0.95`, `min_p=0.01`(`presence_penalty` 미사용) 조건에서 실측했다.

| 항목 | 지표 | 실측 결과 |
| --- | --- | --- |
| 기동 | 준비 시간 (`--load-mode mmap --lazy-mode on`) | `14.75 s` |
| 한국어 장문 생성 (2개 프롬프트, 각 최대 512토큰) | 간체자·한자 혼입 | `0 / 2,184`자 (`1,112` + `1,072`자), `34.71–34.91 tok/s` |
| 멀티모달 VLM (128×128 좌측 빨강·우측 파랑 PNG) | 시각 정확도 및 지연 | 한국어 색상·위치 정확 설명, 한자 `0`자, TTFT `458.5 ms`, `36.13 tok/s` |
| 콜드 턴 1 (`1,425` 프롬프트 토큰) | 콜드 TTFT / 프리필 / 디코드 | `2,267.8 ms` / `630.2 tok/s` / `34.92 tok/s` |
| 웜 턴 2–4 (`1,558–1,872` 캐시 토큰) | 웜 TTFT 중앙값 / 디코드 중앙값 | **`266.9 ms`** (`261.7`, `319.3`, `266.9 ms`; 콜드 대비 −88.2%) / **`34.62 tok/s`** (`34.60–35.26 tok/s`) |
| 프로세스 메모리 (`proc_pid_rusage`) | 피크 `phys_footprint` / 상주 RSS | `3.16 GB` (`3,156,633,232 B`) / `5.61 GB` (`5,613,322,240 B`) |

## 과거 참고 베이스라인 (퇴역한 Python 하니스)

> **과거 시점의 스냅샷 (현재 실행 불가).** 세대 간 비교 맥락을 위해서만 보존됩니다. `scripts/profile_kg.py`(v9.6.0)와 `scripts/bench_vector_index.py`(v11.1.0)는 결정론적 해시 임베더와 합성 코퍼스를 사용하여 퇴역한 Python `lattice_brain` 스토어를 측정했습니다.

### 레거시 v9.6.0 Python KG 프로파일 (`500` 및 `5000` 합성 소스)

Apple Silicon(darwin), FTS5 트라이그램이 활성화된 SQLite, `tracemalloc` 활성화(Python 할당 시간을 약 2배 부풀림) 환경에서 측정된 결과입니다.

- **500개 소스 (2,019개 노드 / 6,546개 엣지, 21.2 MB DB)**:
  `ingest_source` p50 `6.9 ms` / p95 `17.7 ms` (초당 ~122개 항목);
  `search` p50 `1.2 ms` / p95 `2.5 ms`;
  `traverse(depth=2)` p50 `4.8 ms` / p95 `5.2 ms`;
  `vector_search` (brute) p50 `287 ms` / p95 `294 ms`.
- **5000개 소스 (18,426개 노드 / 62,534개 엣지, 198.8 MB DB)**:
  `ingest_source` p50 `20.1 ms` / p95 `54.6 ms` (초당 ~42개 항목);
  `search` p50 `4.3 ms` / p95 `19.8 ms`;
  `traverse(depth=2)` p50 `12.2 ms` / p95 `15.8 ms`;
  `vector_search` (brute) p50 `1732 ms` / p95 `1774 ms`.

### 레거시 v11.1.0 벡터 백엔드 비교 (2026-08-10, 1만 및 5만 합성 벡터)

macOS(arm64), Python 3.14.5, SQLite 3.53.1, `hnswlib` 0.8.0, 무제한 후보, 결정론적 해시 임베더 환경에서 측정된 결과입니다.

| 코퍼스 | 백엔드 | p50 ms | p95 ms | First ms | Recall@10 | Hybrid p50 ms |
|---|---|---:|---:|---:|---:|---:|
| 10,000개 벡터 (30개 쿼리) | `brute` | 293.25 | 299.31 | 293.91 | 1.000 | 299.17 |
| 10,000개 벡터 (30개 쿼리) | `quantized` | 640.58 | 650.15 | 636.87 | 0.987 | 653.33 |
| 10,000개 벡터 (30개 쿼리) | `hnsw` | 7.01 | 7.50 | 799.95 | 0.953 | 10.07 |
| 50,000개 벡터 (15개 쿼리) | `brute` | 1515.31 | 1522.94 | 1520.89 | 1.000 | 1514.75 |
| 50,000개 벡터 (15개 쿼리) | `quantized` | 3254.76 | 3275.69 | 3253.54 | 0.967 | 3441.13 |
| 50,000개 벡터 (15개 쿼리) | `hnsw` | 35.58 | 38.19 | 6114.60 | 0.987 | 43.90 |

2026-08-10 측정의 핵심 시사점: 정밀 전수 스캔(`brute`)은 인덱스 크기에 선형 비례하여 증가하고, `quantized`는 배치 정밀 스캔 대비 RAM 이점이 없으면서 지연 시간만 약 2.2배 증가시켰으며, `hnsw`는 5만 행에서도 하이브리드 지연 시간을 50 ms 미만으로 유지했습니다(이는 이후 Rust의 `HNSW_AUTO_MIN_ROWS = 512` + `hnsw+rescore` 아키텍처 도입의 근거가 되었습니다).
