[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./PERFORMANCE.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/PERFORMANCE.md)

# Knowledge Graph & Retrieval Performance

> **Status: current Rust retrieval architecture + labeled historical baselines.**
> The Python `scripts/profile_kg.py` (v9.6.0) and `scripts/bench_vector_index.py`
> (v11.1.0) scripts were retired when Knowledge Graph storage and retrieval
> moved to Rust (`lattice-knowledge` and `lattice-retrieval`). Historical tables below
> are preserved strictly as dated cross-era reference baselines and are **not**
> runnable benchmarks today.

## Model-free host comparison

Three alternating runs per build on macOS 27.2.1, Apple M5, 32 GiB. Both used offline dev builds with debug symbols disabled. Start a fresh loopback host for each run with temporary home, agent, Brain and data folders, no jobs, no worker and no model. Seed `workspace_os.json` with 40 pending file updates of 200,000 ASCII bytes each, or leave it absent. After health and two idle seconds, use `ltcai ingest` on one synthetic Markdown file and `ltcai search --mode keyword Aurora`. Verify the hit and stop only that host. Values below are medians from `vmmap -summary` on the host PID, in its displayed M units.

| Host measurement | Base `3e677f1c` | Changed |
| --- | ---: | ---: |
| Pending updates, before ingest | 17.7 | 17.8 |
| Pending updates, three seconds after search | 552.9 | 61.9 |
| Pending updates, lifetime peak at that point | 667.7 | 62.0 |
| Empty control, three seconds after search | 27.2 | 26.8 |

Reading and writing workspace members separately avoids repeated SQLite reconstruction of the full JSON payload. These figures cover a large first import. The small difference in the control overlaps run-to-run variation. The shell owns the gateway, and can supervise a child host or attach to an external one. Measure shell, WebContent, GPU and network processes separately. The desktop tables below are earlier measurements.

The independent `allocator_system` dev benchmark used three alternating runs per size and two seconds to settle. Median live `macos_phys_footprint` in bytes changed from 139,395,888 to 132,809,448 for 500 documents and 293,159,896 to 226,820,960 for 1,000. Two seconds after release the same metric increased from 46,498,536 to 67,814,096 and 19,465,056 to 44,319,536 respectively. Fewer live copies do not guarantee prompt return of allocator pages. No model, GUI or lower-memory device was measured in this comparison.

## Measuring local inference

Build the host example and run it against an installed GGUF and a local llama.cpp server binary. Supply the digest from the model publisher. The runner verifies the file before starting the engine on a temporary loopback port with a per-run API key. The `schema` command prints the machine-readable report contract.

```sh
cargo build --manifest-path rust/Cargo.toml --release -p lattice-bench --example perf_bench
rust/target/release/examples/perf_bench schema
rust/target/release/examples/perf_bench run --llama-server "$LLAMA_SERVER" --model-file "$GGUF" --model-sha256 "$MODEL_SHA256" --engine-arg --parallel --engine-arg 1
```

For an existing local engine use `--base-url` and its wire model ID. A flat MLX snapshot can be identified by passing its directory and a verified manifest digest. The digest covers each UTF-8 filename in lexical order, preceded by its eight-byte little-endian length and followed by the raw file SHA-256. Verify the snapshot against its pinned publisher revision before starting the server.

The default run measures ten bilingual chat turns and a repeated prefill prompt across three repetitions. Raw samples, engine build, plan and model digests, hardware fingerprint, and quartiles are stored under `output/perf/<UTC date>/`. The hardware profile comes from `lattice-sys`, which reads OS interfaces directly and starts no helper process. On Apple Silicon it includes Metal's recommended GPU working set. The fingerprint covers the OS major version, chip, total RAM, GPUs and the storage device that holds the model file, so moving the model to another disk starts a new baseline. Warm TTFT covers subsequent steps within each session. On macOS the runner records thermal state and the managed engine's physical footprint, lifetime peak and page-in counts. A null metric means the source did not supply it. Failed repetitions retain their diagnostics and cause a nonzero exit.

**Measured on the M5 with 32 GiB.** The table reports development-machine observations with AC power, nominal starting thermal state, temperature 0, seed 42 and a 64-token output cap. Each row includes 27 warm chat turns. llama.cpp build 9270 (7ea23ddf7) used Q4_K_M, one slot, an 8,192-token context, flash attention on and thinking off. The 27B snapshot used mlx-lm 0.31.3 and MLX 0.31.2 with thinking off. The different models, engines and timing sources limit cross-row comparisons.

| Model and engine | Warm chat TTFT p50 | Decode tok/s p50 | Decode timing |
| --- | ---: | ---: | --- |
| Qwen3.5-9B, llama.cpp | 992.8 ms | 20.5 | Engine |
| Qwen3.6-35B-A3B, llama.cpp | 671.9 ms | 31.3 | Engine |
| Qwen3.8-27B 4-bit, mlx-lm | 731.8 ms | 7.8 | Client |

For MoE placement experiments run `python3 scripts/benchmark_moe.py --help`. Each matrix cell runs a fresh benchmark with a target memory size and CPU expert-layer count. The helper fills RAM with pseudorandom data and touches it while the benchmark runs. Critical memory pressure stops the helper. On macOS the parent also checks that the helper's resident bytes cover its allocation. The matrix records failed cells separately. Ballast leaves the GPU working-set limit of the physical machine in place.

**Chat prompt layout.** The `chat-legacy` and `chat-turn` workloads build each request with the product's chat code. The legacy layout puts recent conversation and retrieved sources in the system prompt. The turn layout keeps the system prompt fixed, sends earlier turns as messages, and puts about 450 tokens of sources in the latest turn. On the M5 with Qwen3.5-9B Q4_K_M, llama.cpp build 9270, an 8,192-token context and `--engine-arg --cache-ram --engine-arg 0`, the turn layout lowered the per-repetition warm TTFT median from 1,721–1,812 ms to 1,317–1,326 ms and the prefilled tokens over nine warm turns from 6,900 to 5,392–5,477. The shared prefix in the engine log rose from 19.9% to 46.7% of warm prompt tokens. The engine reused only 31–32% because Qwen3.5 has recurrent layers and llama.cpp can rewind only to a saved checkpoint; `--checkpoint-every-n-tokens 128` did not change this. Sources from earlier turns are not kept, so on this workload reuse stays below the 70% chat target. Without `--cache-ram 0`, later repetitions replay identical prompts from llama.cpp's host prompt cache and report near-complete reuse.

**Speculative decoding.** The `spec-code` workload asks for three single-turn edits that must echo a Rust, Python and TypeScript file with one small change, the kind of output that overlaps its prompt. Each step records the engine's `draft_n` and `draft_n_accepted` counters and SHA-256 digests of the request messages and of the reasoning and answer text. `--draft-model` with `--draft-sha256` adds a verified draft GGUF, `--engine-arg --spec-type --engine-arg <kind>` selects an n-gram or MTP drafter, `--thinking off` sends `enable_thinking: false` to the chat template, and `--session-nonce` fixes the per-session system-prompt tag so that two reports send byte-identical prompts. `python3 scripts/compare_speculative.py BASELINE.json CANDIDATE.json...` refuses reports whose engine, model, hardware, conditions or non-speculative launch arguments differ. Per workload it reports decode and wall-clock speedup, median draft acceptance, and output identity counted only on steps whose prompts match, so one divergent chat turn does not count again in the turns that follow it. A workload is marked for speculation at 1.1× decode speedup or more.

**Measured speculative decoding (D7).** M5 with 32 GiB, llama.cpp build 9270, Qwen3.5-9B Q4_K_M (unsloth, SHA-256 `03b74727…b7e8`), 16,384-token context, flash attention on, thinking off, temperature 0, seed 42, a 768-token cap, three repetitions and the fixed nonce `d7-fixed`. The baseline decoded at 21.2–21.9 tok/s. This GGUF has no MTP tensors, so MTP was not measured. Ratios are speculative over baseline decode tok/s; identity counts same-prompt steps.

| Drafter | Code edit | Chat (10 turns) | Agent step | RAG answer | Identical outputs | Engine peak |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| none | 1.00× | 1.00× | 1.00× | 1.00× | — | 5.79 GB |
| `ngram-simple` | 3.96× | 1.00× | 0.99× | 1.00× | 72 / 72 | 6.05 GB |
| `ngram-mod` | 5.86× | 4.61× | 1.00× | 1.00× | 61 / 63 | 6.04 GB |
| Qwen3.5-0.8B draft, n_max 16 | 2.39× | 0.43× | 0.70× | 1.50× | 62 / 65 | 8.51 GB |
| Qwen3.5-0.8B draft, n_max 4 | 2.05× | 0.89× | 1.32× | 1.78× | 54 / 57 | 8.46 GB |

`ngram-simple` was the only drafter whose outputs matched the baseline on every step. `ngram-mod` was faster, but two chat turns diverged with identical prompts, and the reports hold no logits to show that those were near-ties that batched verification can flip. Draft models slowed chat, diverged on agent steps and added about 2.7 GB of resident memory. Reports live under `output/perf/d7-fixed/` with `d7-comparison.json`.

## Launching llama.cpp

Lattice starts `llama-server` from a build pinned in `rust/lattice-backends/data/llama_server_pin.json`. That file names the upstream repository, commit and build number. `scripts/build_llama_server.py` reads the same pin. It builds the server with Metal on macOS arm64 or Vulkan on Windows and Linux x64, with llguidance enabled. It writes `<out>/<target>/<revision>/<sha256>/` with the executable and a `manifest.json`. The manifest records the digest, size, CMake flags, toolchain versions and every option that `--help` lists. Options that `--help` marks as removed are left out.

```sh
python3 scripts/build_llama_server.py --out "$HOME/.ltcai/engines/llama-server"
```

The host looks for a pinned build under `LATTICEAI_ENGINE_DIR/llama-server`, or `<data dir>/engines/llama-server` when that variable is unset. Before each launch it checks the manifest's schema, repository, revision, target and binary name, then the binary's size and SHA-256. If any check fails, the host refuses to start that binary. When there is no pinned build, the host uses `llama-server` from `PATH` as an external engine. It reads that binary's `--help` and `--version` and reports whether the version matches the pinned commit.

The arguments come from a typed launch plan with model, alias, port, context, GPU layers, flash attention, KV cache types, projector, CPU expert layers, slots and speculative decoding. The compiler emits only options the detected build supports and prefers spellings that are not deprecated. The launch fails when the build lacks an option the plan depends on, such as `--api-key`, the projector or `--n-cpu-moe`. Optional settings the build lacks are dropped, and the launch report says why. A quantized V cache without flash attention is dropped because the engine rejects that combination. The snapshot cases in `rust/lattice-backends/tests/fixtures/llama_server/` cover the pinned build's real `--help` and an older build.

Each launch uses a free loopback port and a random 256-bit API key, which reaches the engine through `LLAMA_API_KEY` rather than the command line. The host polls `/health` every 250 ms until the model is loaded. It reports an engine that exits during loading at once, with the tail of its log. The ceiling is 600 seconds and `LATTICEAI_LLAMACPP_READY_TIMEOUT_SECS` overrides it. Engine output goes to `<data dir>/logs/engines/llama-server.log`, capped at 8 MiB, and the previous log is kept as `.log.1`. The runtime gives the port and key to its own requests only. Requests without the key get 401.

The context size comes from one planner for llama.cpp, LM Studio and Ollama. It allows 8,192 tokens below 24 GiB of RAM, 16,384 from 24 GiB and 32,768 from 48 GiB. `LATTICEAI_<ENGINE>_CTX_SIZE` overrides it when the value is at least 512. LM Studio models load with that context instead of a fixed 4,096. When Lattice starts Ollama itself, the server gets `OLLAMA_CONTEXT_LENGTH` unless the user already set it, and the native Ollama backend sends `num_ctx` when its configuration has a context size. An Ollama server the user started keeps its own setting. `LATTICEAI_LLAMACPP_N_CPU_MOE` overrides the number of layers whose experts the fit planner keeps on the CPU.

Speculative decoding follows the D7 measurements in the inference guide above. For a dense model the fit planner launches `--spec-type ngram-simple` for chat and agent work, the only drafter that left every measured output unchanged. A GGUF with MTP tensors served from one slot gets `draft-mtp` instead. Batch work and mixture-of-experts models get no drafter, because neither was measured. The planner no longer picks a sibling `eagle3-*.gguf`: build 9270 lists `draft-eagle3` but has no implementation for it, and would have loaded the head as an ordinary draft model. `LATTICEAI_LLAMACPP_SPECULATIVE` overrides the plan with `off`, `ngram-simple`, `ngram-mod` or `mtp`; `off` also disables a configured draft model. `LATTICEAI_LLAMACPP_DRAFT_MODEL` names a draft GGUF and drafts at most 4 tokens, the better of the two measured limits for chat, agent and RAG work. It is never on by default.

**Hardware facts and fit refusal.** The launch plan starts from a measured hardware profile. Besides RAM, cores and ISA it now records the Metal recommended working set, dedicated VRAM per GPU (`mem_info_vram_total` under `/sys/class/drm` on Linux, the display adapter's `HardwareInformation.qwMemorySize` registry value on Windows, adapters under 512 MiB and software renderers dropped), whether the machine runs on AC power, a STREAM triad sample (64 MiB arrays for 0.5 s on the performance cores, measured once per process) and an uncached read of the largest weight file of at least 64 MiB. That read covers 256 MiB sequentially and 64 random 4 MiB blocks within 4 s, opened with `F_NOCACHE` on macOS, `O_DIRECT` on Linux (or `POSIX_FADV_DONTNEED` when the file system refuses it) and `FILE_FLAG_NO_BUFFERING` on Windows, and is cached per storage device. The probe runs on the CPU pool, not on the async runtime. When no placement fits, the load stops with HTTP 422 before the engine starts. The body is an `ActionableError` with `code: model_too_large`, `action: change_request`, `capability: model_fit`, an `explanation` in English and Korean, and up to three catalog models whose minimum RAM fits the device. A model that would fit the idle device but not the memory other apps leave free right now is treated differently. At normal memory pressure, which macOS reports, the planner plans against the idle-device budget and loads, so switching models is not blocked by the model being replaced. Otherwise the load stops with HTTP 503, `code: insufficient_memory`, `action: free_memory` and `retryable: true`, and the explanation asks the user to close apps or choose a smaller model. A model that does not fit even the idle device is refused against that device budget. The Library shows the explanation in the interface language and lists those models instead of a raw error. A launch that fits reports its plan explanation, and the Library shows it as the run plan.

## Running MLX models

The Python worker (`latticeai/worker_app.py`) runs MLX models on Apple Silicon behind the same six allow-listed routes. Loading picks `mlx_vlm` when `config.json` declares `vision_config`, `vision_tower`, `image_token_index` or `image_token_id`, or when a processor config file is present, and `mlx_lm` otherwise. If the chosen loader fails, the worker tries the other one. `/mlx/load` reports the loader and the reason it was chosen.

One thread loads, unloads and runs every model, because MLX ties arrays to the thread that made them. Templates are asked not to think (`enable_thinking=False`), and reasoning that a model writes anyway (`latticeai/mlx_thoughts.py`) is left out of the answer. The host passes its process id in `LATTICEAI_WORKER_HOST_PID`. On macOS and Linux the worker checks its parent every two seconds and ends when the host is gone. On Windows the host puts the worker into a job object, and Windows ends the worker and everything it started once the host is gone. If that cannot be set up, the worker still starts and the log says so. A test of the Windows part passes on a Windows computer in CI, with a stand-in process in place of the Python worker.

The worker serves nothing else. The host answers its own questions about the loaded model, chat, agent answers, speech and document parsing inside its process (`runtime_api/in_process.rs`) and asks a worker of another kind, such as a second host, only when it has no model itself.

Before an MLX load reaches the worker, the host reads the safetensors headers in the model directory and runs the same fit planner with the MLX engine: every layer on the GPU, an F16 cache and one slot. A model whose weights and cache exceed the memory budget is refused with the same HTTP 422 `model_too_large` body and MLX catalog alternatives, instead of failing later with an out-of-memory error. A load that fits returns `fit_plan` and `explanation` with its result. A directory whose headers cannot be read is loaded as before.

Each loaded text model keeps a prompt cache (`latticeai/mlx_prompt_cache.py`). A request reuses the longest cached token prefix it shares with an earlier request and prefills only the rest. At least one token is always fed to the model. The cache holds up to four entries per model and evicts the least recently used one when it exceeds its byte budget. The budget is an eighth of physical memory, between 0.5 GiB and 4 GiB. `LATTICEAI_MLX_PROMPT_CACHE_BYTES` overrides it, and `0` turns the cache off. A request can also send `"prompt_cache": false`. On a 3B 4-bit model with a 2,565-token prompt that shares 2,552 tokens with the previous one, the median time to first token fell from 1,240 ms to about 127 ms. Greedy outputs with and without the cache were identical in all five cases tried.

Before each generation the worker reads the macOS memory pressure level (`kern.memorystatus_vm_pressure_level`). At `warning` it keeps only the most recent cache entry per model; at `critical` it drops every prompt cache. Both levels also clear the MLX buffer cache. `/mlx/sysinfo` lists the last eight relief actions and the current cache size.

Requests accept `top_p`, `top_k`, `min_p`, `repetition_penalty`, `repetition_context_size`, `presence_penalty`, `frequency_penalty` and `seed`. Text models receive them through `mlx_lm`'s sampler and logits processors; vision models receive only the parameters their `stream_generate` accepts. `LATTICEAI_MLX_WIRED_LIMIT_BYTES`, `LATTICEAI_MLX_MEMORY_LIMIT_BYTES` and `LATTICEAI_MLX_CACHE_LIMIT_BYTES`, or the same fields in a `/mlx/load` body, set MLX memory limits. The wired limit is capped at the device's recommended working set. `/mlx/generate` returns `metrics` with prompt, cached and prefilled token counts, prompt and generation speed, peak memory and the finish reason. `/mlx/stream` sends the same object as a `metrics` event before `[DONE]`.

## Desktop page memory

The page tracks edited fields in a weak set. When the shell asks to hide the page, it checks connected controls for unsaved edits. Removing a form no longer leaves a strong reference in the tracker. Reattaching the same edited control still prevents suspension. Tests cover refocus, removal, reattachment and scroll restoration interrupted by user input. This change has no separate WebView footprint measurement.

Closing the window hides it at once. After 5 seconds, and then every 15 seconds, the shell (`src-tauri/src/rest.rs`) asks the page (`frontend/src/features/shell/rest.ts`) whether it may go. If it may, the page hands over its state and the shell destroys the window, which ends the page process. The app, tray, backend, Python worker and shortcuts keep running. The next opening makes a new window and gives the state back: route, conversation, draft, attached image, graph focus, scroll position, window size and place.

The page stays while any of these holds:

- An answer streams, a voice talk or meeting is on, a recording or transfer runs, or a request that changes data is open.
- A dialog is open, onboarding is not complete, or a field holds input that cannot be brought back. Then the memory is returned only after that input is saved or cleared.
- The page does not answer, for example on the sign-in screen.

The emergency stop and the screen and microphone switch live in the shell and the host, so they work without a page.

The state and the session cookie stay in the memory of the app and are never written to disk. Quitting the app discards them.

Measured on one M5 Mac with macOS, a temporary data folder and no model loaded. The values are the memory footprint of the app process and its WebKit processes, taken once per state.

| State | Before | After |
| --- | ---: | ---: |
| Window open | 523 MB | 515 MB |
| Closed for 25 seconds | 439 MB | 308 MB |
| Opened again | 522 MB | 510 MB |

The page process, 124 MB while hidden, is gone. A new window shows about 40 ms after opening, the page loads in 58 to 71 ms, and the draft is back in the input about 0.45 seconds after opening (three runs). Windows (WebView2) and Linux (WebKitGTK) use the same code but have been neither compiled nor measured for this change.

## Desktop app memory

After the page was gone, the app process itself still held about 288 MB. Two causes made up most of it:

- Earlier builds compiled remote URL patterns for every permission. The current shell constructs a single remote capability for the selected backend origin at startup. The static capability covers local content. The page uses events, two shell toggles and the host status, origin and folder selection commands. The table below records earlier measurements.
- Loading a model measures memory bandwidth once with 200 MB of buffers. The macOS allocator kept them after they were freed and counted them against the app. `rust/lattice-sys/src/scratch.rs` now maps these buffers and unmaps them after the measurement. The size and method of the measurement are the same.

Measured on the same Mac with the same temporary data, once per state. The values include the WebKit processes.

| State | Before, total | After, total | Before, app only | After, app only |
| --- | ---: | ---: | ---: | ---: |
| Window open | 558 MB | 330 MB | 293 MB | 61 MB |
| Closed for 25 seconds | 318 MB | 82 MB | 293 MB | 57 MB |
| Opened again | 552 MB | 316 MB | 295 MB | 55 MB |
| After a model load and two answers | not measured | not measured | 510 MB | 72 to 76 MB |

| Time | Before | After |
| --- | ---: | ---: |
| App start until the server answers | 900 to 951 ms | 228 to 281 ms |
| Model load (Llama 3.2 3B, MLX) | 1.47 to 1.58 s | 1.48 to 1.57 s |
| First words of the first answer | 321 to 347 ms | 323 to 353 ms |
| First words of the second answer | 160 to 172 ms | 156 to 174 ms |

Times come from three to six starts of each build. The very first start of a newly built app took 1.8 seconds and is left out. The figures are from local test builds without link-time optimization. The memory of the Python worker and the model is not included.

What remains with the window closed, and why:

| Part | About | Why it stays |
| --- | ---: | --- |
| Word and pattern matchers for Korean search, redaction and extraction | 14 MB | Building them again for each request would slow answers down. |
| Objects of macOS frameworks for the tray, menu and window | 12 MB | Owned by the system libraries. |
| Data pages of system libraries, thread stacks and page tables | 10 MB | Every app that uses AppKit and WebKit has them. |
| Routes, settings and other state of the server | 8 MB | The server keeps running in the tray. |
| SQLite page caches | 7 MB | Smaller caches would slow search down. |
| Shared WebKit GPU and network processes | 25 MB | macOS starts them for the app and keeps them while it runs. |

The rest is space the allocator holds between live blocks. The parts come from a separate profiling run, so they do not add up exactly.

## Current Rust Retrieval Architecture (`lattice-retrieval` & `lattice-knowledge`)

### 1. Pre-Tokenized BM25F Sidecar (`Bm25SidecarIndex` & `bm25_node_stats`)

- **Pre-tokenized inverted posting lists** (`rust/lattice-search/src/bm25/sidecar.rs`):
  `Bm25SidecarIndex` maintains inverted posting lists (`term -> TermPostings`),
  O(1) document frequency `df(t)` lookups, pre-aggregated average field lengths
  (`avgdl_title`, `avgdl_tags`, `avgdl_body`, `avgdl_meta`), and cached wikilink,
  hashtag, title, and edge adjacency maps (`MAX_CACHED_EDGES = 50_000`). Scoring uses a document index and four frequencies per row. The public posting API constructs node identifiers on first access and drops that view on mutation. Reconciliation takes ownership of stored statistics for changed records.
- **Persistent field-stat hydration (`bm25_node_stats`)**: When the
  `bm25_node_stats` table is present, the sidecar hydrates pre-tokenized node
  field stats directly; on read-only golden fixtures without `bm25_node_stats`,
  it computes stats transparently in memory without schema mutation.
- **Incremental sync**: Node updates reconcile incrementally by
  `(node_id, updated_at, content_hash)` rather than re-tokenizing the entire
  corpus on every query.
- **Lifecycle-aware scoring**: `Bm25SidecarIndex::score` calls
  `score_with_options(..., include_historical = false)` so `superseded` and
  `deprecated` nodes are excluded from default active retrieval (and down-ranked
  only when `include_historical = true` is explicitly requested).

### 2. Concurrent Sidecar Snapshot Cache (`SidecarCachePool`)

Implemented in `rust/lattice-search/src/bm25/sidecar_cache.rs`:

- **Shared-read concurrency**: Each cache entry stores `RwLock<Arc<Bm25SidecarIndex>>`.
  Concurrent query and GraphRAG readers clone the `Arc<Bm25SidecarIndex>`
  snapshot and score without holding a write lock across traversal or scoring.
- **Bounded capacity & LRU eviction**:
  - `MAX_CACHED_SIDECARS = 64` cache entries
  - `DEFAULT_MAX_CACHE_BYTES = 256 * 1024 * 1024` (256 MiB, overridable via
    `LATTICEAI_SIDECAR_CACHE_MAX_BYTES`)
  - Eviction considers both entry count and estimated byte footprint with
    `SidecarCacheStats` counters (`cache_hits`, `cache_misses`,
    `incremental_updates`, `tokenized_nodes`, `sidecar_table_hits`,
    `subword_computed_nodes`).

### 3. GraphRAG 1-Hop & 2-Hop Structural Expansion (`graph_rag.rs`)

Implemented in `rust/lattice-search/src/bm25/graph_rag.rs`:

- **Snapshot-safe expansion**: `expand_knowledge_graph_with_snapshot` reads
  edge adjacency directly from an immutable `Bm25SidecarIndex` snapshot, while
  fetching uncached node rows through SQL-level workspace scope and
  `KnowledgeLifecycleStatus` filters.
- **Default traversal parameters** (`GraphRagConfig::default()`):
  - `max_hops = 2`
  - `max_seeds = 12`
  - `max_neighbors = 40`
  - `hop1_decay = 0.68`
  - `hop2_decay = 0.38`
  - `include_historical = false`
- **Relation weighting**: `PART_OF` (1.00), `RELATES_TO` (0.95),
  `DEPENDS_ON` (0.92), `USES` / `IMPLEMENTS` (0.90), `MENTIONS` / `REFERENCES`
  (0.85), `DERIVED_FROM` / `SUMMARIZES` (0.82), `HAS_TAG` / `WIKILINK` /
  `SHARED_CONCEPT` (0.80), fallback (0.68).

### 4. Vector Search & `EmbeddingIndexContract` (`vector.rs` & `embeddings.rs`)

- **Native HNSW** uses SQLite vectors and caches the graph by database,
  embedding model, and dimension. SQLite change detection refreshes the graph
  after writes. Search retrieves up to 256 candidates and reranks them with
  exact cosine similarity inside the requested workspace and lifecycle scope.
  Narrow scopes can fall back to a bounded exact scan. Set
  `LATTICEAI_NATIVE_HNSW=0` or `LATTICEAI_VECTOR_INDEX=brute` to select exact search.
  In memory the graph keeps unit vectors in fixed-stride blocks of 1,024 rows,
  layer-0 neighbors in fixed 48-slot `u32` rows, upper layers only for nodes
  that reach them, and shared `Arc<str>` ids. Snapshots keep the `LATHNSW1`
  bytes but stream straight into and out of the SQLite blob, so saving or
  loading no longer buffers the whole payload. Measured on 20,000 vectors of
  384 dimensions: per-node overhead beyond the vector fell from 948 to 450
  bytes, the extra memory to save a snapshot from 67.8 MB to 64 KiB, and to
  load one from 35.7 MB to 67 KiB (`hnsw_memory_footprint`). A layout test
  pins the snapshot SHA-256 and query results of a churned graph to the values
  the previous layout produced. The cached graphs register in the memory
  ledger as `native_hnsw_cache`; at warning pressure or above the largest
  graphs are evicted and rebuilt from their snapshot on the next query.
- **Contract-guarded retrieval**: `EmbeddingIndexContract`
  (`lattice-knowledge::embeddings`; text embedding runs natively through ONNX Runtime
  with index ids `onnx:<name>:<dim>`) enforces matching `provider`, `model_id`, `dimension`, `normalization`,
  `passage_mode`, `query_mode`, and `index_version`, reporting
  `IngestStatus::ReindexRequired` instead of mixing incompatible vector spaces.
  Vectors from another model are reported stale (`needs_reindex`). With no text
  model installed, search runs BM25/keyword only and reports `unavailable`.

### Active Performance & Contract Verification

No end-to-end throughput/latency sweep of the v12.7+ Rust sidecar is freshly
captured in this document; do not extrapolate the historical v9.6.0/v11.1.0
Python numbers below to the Rust `SidecarCachePool` path. Verify active BM25F,
GraphRAG, and vector contract behavior with:

```bash
cargo test --manifest-path rust/Cargo.toml -p lattice-retrieval --tests
```

---

## Native paths benchmark

`npm run bench:native` runs the optimized Rust harness for native vector search
and measures extraction and parsing against the frozen Python responses.
The vector benchmark uses 10,000 deterministic 64-dimensional vectors and
compares 40 warm queries against the 14.8.0 Python worker baseline on macOS
arm64. The gate requires a 3× warm p50 speedup. These measurements cover
candidate lookup, including the worker's loopback HTTP in the baseline.
The cold sample includes index construction.

Folder ingest measures 1,000 unique Markdown files cycling through the English,
Korean, mixed-language, and code fixtures with no LLM loaded. Each run starts
with an empty graph. The harness also stops the worker during a separate ingest
and checks that native extraction still produces concepts. The parser benchmarks
use DOCX, PPTX, and a 50,000-cell workbook. The warm p50 gates are 2× for folder
ingest, 5× for DOCX and PPTX, and 10× for the large workbook.

- [14.8.0 worker baseline](../output/bench/v14.9.0/baseline_14.8.0.json)
- [Native vector measurements](../output/bench/v14.9.0/native_vector_14.9.0.json)
- [Native extraction and parsing measurements](../output/bench/v14.9.0/native_paths.json)
- [Frozen extraction and parsing fixtures](../rust/fixtures/native_parity/FROZEN.md)

## Build profiles

The Rust workspace sets cross-crate ThinLTO and 16 codegen units in its `release` profile for everyday release builds, benches and `perf_bench`. `cargo build --profile dist` adds fat LTO with one codegen unit. The desktop shell in `src-tauri` is a separate Cargo root, so it does not inherit workspace profiles. Its `release` profile uses fat LTO with one codegen unit, because `tauri build` produces the shipped installers from that profile. `panic = "abort"` is not used: tokio relies on unwinding to isolate a panicking task.

Measured on the M5 with 32 GiB, building `lattice-host` with Rust 1.100.0 into empty target directories:

| Profile | Clean build | Rebuild after touching `lattice-platform` | Stripped binary | 10k vector warm p50 | 10k index build | Graph layout p50 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Default release | 96 s | 24 s | 84.3 MB | 0.152 ms | 826 ms | 5.75 ms |
| Thin LTO | 112 s | 64 s | 85.0 MB | 0.154 ms | 840 ms | 5.59 ms |
| Fat LTO, 1 unit | 241 s | 178 s | 69.6 MB | 0.131 ms | 721 ms | 5.62 ms |

Timings are medians of three runs of `perf_native_paths`. In that experiment, ThinLTO more than doubled the rebuild time and changed these runtime measurements by at most 3%. Fat LTO made vector search and index builds 13–16% faster and the binary 17% smaller. That is worth its build time for shipped builds only.

LTO first failed to link on macOS. ONNX Runtime's CoreML objects call `__isPlatformVersionAtLeast`. Without LTO, Rust's standard library supplies a weak definition. Under LTO, that definition was dropped, because only native code referred to it. `rust/lattice-rag/build.rs` now links Xcode's `libclang_rt.osx.a` on macOS, whose strong definition takes precedence over the weak one. The fat-LTO desktop shell builds for macOS arm64 and, through `cargo xwin`, for Windows x64.

## Instruction-count benchmarks

`rust/lattice-bench` holds deterministic fixtures and Valgrind-based benchmarks. They are written with [gungraun](https://crates.io/crates/gungraun) 0.20.1 and cover a BM25F query over 2,000 nodes, an HNSW query over 5,000 vectors, chunking 1 MiB of Markdown, parsing 100 model actions, 2,000 SSE frames and prompt compilation. Fixture setup is excluded from the count. Valgrind does not run on macOS or Windows, so the benchmarks run in an Ubuntu 24.04 container with the pinned toolchain:

```sh
scripts/instruction_bench.sh check
scripts/instruction_bench.sh update
```

`check` compares each benchmark's instruction count with `rust/lattice-bench/baselines/<host>.json` and fails beyond the recorded tolerance (1%). It refuses to compare across a different `rustc` version, because a compiler update changes instruction counts. `update` records a new baseline after an intended change or a toolchain bump. Run `cargo test -p lattice-bench` anywhere to check that the fixtures still exercise each path.

The arm64 Linux reference was measured on the product tree at `17aa37c5`, before the ingestion crate split, with the checked-in benchmark wrappers and ThinLTO. Each checkout has its own Docker target volume so switching between a control tree and a candidate cannot reuse compiled workspace crates from the other checkout. Callgrind starts counting on entry to a Gungraun wrapper. The action and SSE loops run in separate non-inlined functions so nested iterator code cannot toggle counting inside that wrapper. With the previous wrappers, the same product build reported 151 instructions for 100 actions and 38 for 2,000 SSE frames. With the corrected wrappers the counts are 11,159,441 and 24,088,516. Prompt compilation in that product tree also computes the stable-prefix hashes and takes 84,558 instructions, compared with 5,542 in the earlier reference.

The HNSW layer search used to track visited nodes in a `HashSet<usize>` with the standard random hasher. Its instruction count then depended on the per-process seed, and two runs of the same tree differed by 3.2%, past the 1% tolerance. The search now marks visited slots in a bitset sized to the graph (`native_hnsw/visited.rs`). Two consecutive runs both report 554,747 instructions for the 5,000-vector query, down from 1,548,424, and the layout parity test confirms the same results and snapshot bytes. Only that entry of the baseline was re-recorded.

The two prompt fixtures compile the same 15 segments. With the previous compiler at `3c1c2114`, message-only compilation took 84,558 instructions and compilation with a report took 89,495. Skipping unused hashes brings the message-only path to 5,385 instructions (−93.6%). The compiler report contains both hashes. The gateway records the session hash in its trace. It hashes the session once and continues from that digest state for the full stable prefix, taking 72,639 instructions (−18.8%). The fixtures measure CPU work in prompt assembly. Engine cache reuse and first-token latency are measured separately.

The workspace was then split into the retrieval engine, ingest core, inference, store, platform core, platform state and platform knowledge crates, and every HTTP request got its own `ExecContext`. At `4669a632`, `scripts/instruction_bench.sh check` still reported all seven benchmarks within 0.073% of the recorded baseline. The largest changes were BM25 query (+0.073%) and Markdown chunking (+0.034%). This satisfies the ±2% bound the crate plan sets for its first split, at a critical crate path of 104,774 source lines (`cargo xtask layers`).

The second-pass split (WP2.5) removed the last two L3-to-L3 `layers` warnings and extracted `lattice-retrieval-eval`, `lattice-perf`, `lattice-retrieval-state`, `lattice-api-brain`, `lattice-hnsw`, `lattice-gateway-core`, `lattice-platform-tools`, `lattice-chat-core`, `lattice-api-memory` and `lattice-graph-integrity`. At `10fa90af`, `cargo xtask layers` reports 47 workspace crates with 0 warning violations and a critical path of 75,772 / 304,137 source lines (24.9%, down from 170,186 lines / 60.2%): `lattice-base -> lattice-store -> lattice-inference -> lattice-core -> lattice-retrieval-engine -> lattice-chat -> lattice-host`. Measured on the M5 (32 GiB, `CARGO_INCREMENTAL=0`, `cargo check -j 4 -p lattice-host --timings`): re-checking all 34 workspace units after touching `lattice-base` took 6.79 s wall time (16.08 s user CPU; longest single units: `lattice-agent` 1.68 s, `lattice-backends` 1.60 s, `lattice-core` 1.51 s, `lattice-platform-core` 1.06 s, `lattice-retrieval-engine` 1.04 s); incremental re-checks took 1.83 s after touching `lattice-chat`, 2.07 s after touching `lattice-platform-tools` and 2.07 s after touching `lattice-graph-integrity`.

The third-pass split (WP3.4) extracted `lattice-supervisor`, `lattice-extract` and `lattice-harness-support`. At `776d5f90`, `cargo xtask layers` reports 50 workspace crates with 0 warning violations and a critical path of 69,972 / 304,507 source lines (23.0%): `lattice-harness-api -> lattice-resource -> lattice-agent -> lattice-platform-tools -> lattice-host`. Under the same `cargo check -j 4 -p lattice-host --timings` measurement on the M5 (`CARGO_INCREMENTAL=0`), re-checking all 37 workspace units after touching `lattice-base` fell from 6.79 s to 5.91 s (longest single units: `lattice-agent` 1.63 s, `lattice-backends` 1.40 s, `lattice-core` 1.35 s, `lattice-platform-core` 0.97 s, `lattice-retrieval-engine` 0.89 s).

## Inference gateway latency

Run `cargo bench --locked --manifest-path rust/Cargo.toml -p lattice-bench --bench gateway` on the reference machine. The benchmark sends the same 15 segments through the production inference port with a scripted, in-process reply. Each timed call includes routing, prompt compilation, sampling, the output guard, token accounting and writing to the bounded trace. Fixture construction, tokenization, transport and model execution are outside the measurement.

Each mode warms up for 256 calls, reports the nearest-rank p99 of 10,000 individually timed calls, then runs Criterion. On an Apple M5 with 32 GiB, moving the compiled messages and request options into the backend request gave a unary p99 of 13.08 µs and a one-chunk stream p99 of 10.17 µs. Both met the 1,000 µs gateway budget. With the same fixture at `c151356c`, p99 was 13.96 µs and 7.79 µs respectively. The streaming tail increased in this run even though Criterion's central estimate fell from 7.76 to 7.00 µs. Unary retries retain one copy of the backend request for replay. A repeat run on the same machine reported a unary p99 of 20.67 µs and a stream p99 of 9.12 µs, with Criterion estimates of 7.74 and 7.46 µs. Single-call tails vary between runs, so compare Criterion's central estimate when checking for regressions and use p99 only against the 1,000 µs budget.

## Allocator benchmark (D5)

Run the three `lattice-bench` allocator examples in release mode (`allocator_system`, `--features allocator-mimalloc --example allocator_mimalloc`, and `--features allocator-jemalloc --example allocator_jemalloc`) to compare idle physical footprint, peak footprint during 5,000-document incremental ingest and BM25 indexing (10,000 chunks, 20,000 indexed nodes), footprint immediately after release and after a 60-second settle window, ingest wall time, and BM25 throughput.

**Measured on the M5 with 32 GiB (macOS arm64, AC power, nominal thermal state).**

| Allocator | Idle `phys_footprint` | Live peak `phys_footprint` | Released `phys_footprint` | Settled (+60 s) `phys_footprint` | 5,000-doc ingest | BM25 QPS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `system` (`libmalloc`) | 2.92 MiB | 898.69 MiB | 9.88 MiB | 9.88 MiB | 62.00 s | 27.08 |
| `mimalloc` (`0.1.52`) | 3.94 MiB | 1,026.55 MiB | 979.64 MiB | 979.64 MiB | 60.93 s | 36.97 |
| `jemalloc` (`0.7.0`) | 4.09 MiB | 1,353.72 MiB | 1,272.13 MiB | 1,272.13 MiB | 62.14 s | 32.83 |

On macOS, `system` (`libmalloc`) immediately returned 98.9% of peak physical footprint on drop (`898.69 MiB -> 9.88 MiB`), whereas `mimalloc` and `jemalloc` retained 979.64 MiB and 1,272.13 MiB after 60 seconds without explicit purge. In a follow-up five-cycle mixed ingest-and-query soak (`--documents 1000 --settle-seconds 5 --mixed-seconds 30`) on `system`, post-release `phys_footprint` remained exactly `5.13 MiB` (`5,374,744 B`) across all five cycles (`0 B/cycle` drift). macOS therefore keeps the system allocator as its default to preserve maximum unified memory for local LLM weights and KV caches.

**Measured on Linux (`ubuntu-latest`, x86_64, kernel `7.0.0-1020-azure`, AMD EPYC 9V74, 15.61 GiB RAM, 4 vCPU, metric `linux_pss`, GitHub Actions run `47618161450`).**

| Allocator | Idle `linux_pss` | Live peak `linux_pss` | Released `linux_pss` | Settled (+60 s) `linux_pss` | 5,000-doc ingest | BM25 QPS | Mixed soak (`1,000` docs, `30 s`) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `system` (`glibc`) | 1.32 MiB | 1,897.29 MiB | 1,642.11 MiB | 1,642.22 MiB | 140.19 s | 12.47 | 3 cycles (`354.76 -> 354.76 MiB`) |
| `mimalloc` (`0.1.52`) | 5.70 MiB | 1,331.80 MiB | 1,082.15 MiB | 1,082.15 MiB | 140.28 s | 18.14 | 3 cycles (`252.58 -> 251.84 MiB`) |
| `jemalloc` (`0.7.0`) | 2.09 MiB | 1,608.20 MiB | 1,313.26 MiB | 1,313.26 MiB | 141.51 s | 15.69 | 3 cycles (`234.42 -> 242.41 MiB`) |

On Linux (`glibc`), `system` retained `1,642.22 MiB` after 60 seconds, while `mimalloc` lowered live peak PSS by `29.8%` (`1,897.29 -> 1,331.80 MiB`), lowered 60 s settled PSS by `34.1%` (`1,642.22 -> 1,082.15 MiB`), raised BM25 throughput by `45.5%` (`12.47 -> 18.14 qps`), and kept 3-cycle soak PSS bounded (`252.58 -> 251.84 MiB`). `mimalloc` is the clear Linux winner and is available via `--features allocator-mimalloc`.

**Measured on Windows (`windows-latest`, x86_64, Windows 26100 24H2, AMD EPYC 9V45, 15.99 GiB RAM, 4 vCPU, metric `windows_private_commit`, GitHub Actions run `47618161450`).**

| Allocator | Idle commit | Live peak commit | Released commit | Settled (+60 s) commit | 5,000-doc ingest | BM25 QPS | Mixed soak (`1,000` docs, `30 s`) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `system` (Windows Heap) | 1.11 MiB | 1,243.72 MiB | 12.90 MiB | 12.90 MiB | 686.84 s | 11.91 | 1 cycle (`6.96 MiB`) |
| `mimalloc` (`0.1.52`) | 4.62 MiB | 1,088.02 MiB | 1,043.91 MiB | 1,044.08 MiB | 643.95 s | 19.63 | 1 cycle (`229.13 MiB`) |

On Windows, `system` immediately returned `99.0%` of peak private commit on drop (`1,243.72 MiB -> 12.90 MiB`, mixed soak `6.96 MiB`), whereas `mimalloc` retained `1,044.08 MiB` after 60 seconds without explicit purge despite lower peak commit (`−12.5%`) and higher BM25 throughput (`+64.8%`). Windows therefore keeps the `system` allocator as its default to preserve maximum host RAM for local LLM weights and KV caches.

## Real-device Metal GPU gate measurements (M5 32 GiB)

All runs below were executed on an Apple M5 (32 GiB unified memory, macOS arm64, AC power, nominal thermal state) with temperature `0`, seed `42`, and verified local model digests.

### MLX worker multi-turn prompt cache (WP1.4)

Measured with `latticeai/worker_app.py` (`/opt/homebrew/bin/python3.11`, `mlx 0.31.2`, `mlx_lm 0.31.3`, `mlx_vlm 0.5.0`) and `perf_bench run --engine-kind mlx-worker --workloads w1 --repetitions 3 --max-tokens 64`:

| Model | Loader | Prompt cache | TTFT p50 | Warm TTFT p50 | Warm TTFT delta | Warm reuse | Decode tok/s |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| `Llama-3.2-3B-Instruct-4bit` | `mlx_lm` | `off` | 280.3 ms | 282.4 ms | — | 0.0% | 58.7 |
| `Llama-3.2-3B-Instruct-4bit` | `mlx_lm` | `on` | 116.5 ms | 116.3 ms | **−58.8%** | 94.1% | 59.7 |
| `Qwen3.8-27B-4bit` | `mlx_vlm` (APC) | `off` | 2,879.2 ms | 3,047.0 ms | — | 0.0% | 7.8 |
| `Qwen3.8-27B-4bit` | `mlx_vlm` (APC) | `on` | 2,501.0 ms | 2,698.7 ms | −11.4% | 15.4% | 7.5 |

`mlx_lm` satisfies the WP1.4 ≥50% multi-turn TTFT p50 reduction gate (−58.8% warm, −58.4% overall). The hybrid recurrent-plus-attention VLM `Qwen3.8-27B-4bit` achieved −11.4% warm TTFT with 15.4% APC reuse and is recorded separately.

### Engine catalog comparison (Phase 0 D3) and KV quantization matrix (Phase 0 D4)

- **D3 catalog snapshot (M5 32 GiB)**: `llama-server` build 9270 ran `Qwen3.5-9B-Q4_K_M` at 992.8 ms W1 warm TTFT / 20.5 tok/s decode and `Qwen3.6-35B-A3B-Q4_K_M` at 671.9 ms W1 warm TTFT / 31.3 tok/s decode; `mlx-lm`/`mlx-worker` ran `Qwen3.8-27B-4bit` at 731.8 ms (`mlx-lm` server) / 7.5–7.8 tok/s decode and `Llama-3.2-3B-Instruct-4bit` at 116.3 ms warm TTFT (cache on) / 59.7 tok/s decode. Because no paired same-architecture GGUF+MLX snapshot is installed locally yet, cross-engine ranking remains open.
- **D4 KV quantization (33 paired cases: 27 RAG + 3 needle-16k + 3 needle-32k, max 128 tokens)**:

| Model & Engine | Precision | Needles (16k+32k) | RAG passed | Changed replies | Regressions | Peak memory |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `Qwen3.6-35B-A3B-Q4_K_M` (`llama-server` 9270, 36,864 ctx, FA on) | `f16` | 6/6 | 12/27 | baseline | 0 | 2.56 GB (`peak_physical_bytes`) |
| `Qwen3.6-35B-A3B-Q4_K_M` (`llama-server` 9270, 36,864 ctx, FA on) | `q8_0` | 6/6 | 12/27 | 3/27 (`q-037`) | 0 | 2.22 GB |
| `Qwen3.6-35B-A3B-Q4_K_M` (`llama-server` 9270, 36,864 ctx, FA on) | `q4_0` | 6/6 | 12/27 | 0/33 | 0 | 2.02 GB |
| `Llama-3.2-3B-Instruct-4bit` (`mlx_lm 0.31.3`, 28 KV layers) | `f16` | 6/6 | 12/27 | baseline | 0 | 6.09 GB (`mlx_peak_bytes`) |
| `Llama-3.2-3B-Instruct-4bit` (`mlx_lm 0.31.3`, 28 KV layers) | `q8` | 6/6 | 12/27 | 0/33 | 0 | 6.42 GB |
| `Llama-3.2-3B-Instruct-4bit` (`mlx_lm 0.31.3`, 28 KV layers) | `q4` | 6/6 | 9/27 | 9/27 | 6 (`q-006`, `q-037`) | 5.47 GB |

On MLX, `q8` matched `f16` byte-for-byte (0/33 changed) but raised peak Metal memory (`6.09 -> 6.42 GB`), supporting `f16` as the MLX default; `q4` regressed RAG (`12/27 -> 9/27`) and stays pressure-only. On `llama-server` 9270 with `Qwen3.6-35B-A3B-Q4_K_M`, both `q8_0` and `q4_0` showed zero regressions.

### Answer accuracy per model (16.1.2)

The same 80 of the 320 questions in `datasets/rag_eval_v1.json`, temperature `0`, at most 256 tokens. "Answer", "Sources" and "Both" count replies that follow the required JSON form. The last column also accepts JSON inside a code fence.

| Model | Engine | Answer | Sources | Both | Answer, fences accepted |
| --- | --- | ---: | ---: | ---: | ---: |
| `Gemma-4-e2b-4bit` | MLX | 55 | 56 | 46 | 72% |
| `Llama-3.2-3B-Instruct-4bit` | MLX | 52 | 46 | 29 | 65% |
| `Qwen3.5-9B-Q4_K_M` | llama.cpp | 56 | 38 | 28 | 70% |
| `Qwen3.6-35B-A3B-Q4_K_M` | llama.cpp | 56 | 36 | 24 | 70% |
| `Qwen2.5-0.5B-Instruct` | llama.cpp | 40 | 16 | 16 | 50% |
| `Gemma-4-26b-4bit` | MLX | 4 | 4 | 4 | 80% |

Search found the evidence for 75 of the 80 questions, so no model can reach 100%. `Gemma-4-26b-4bit` wrapped 76 of 80 replies in code fences, which the strict form rejects. On all 320 questions `Gemma-4-e2b-4bit` answered 206 (73% with fences) and `Llama-3.2-3B-Instruct-4bit` 177 (56%). One run per model on one computer: small differences mean nothing.

### Vector writes of large documents (16.1.2)

`write_vectors_with`, 384 dimensions, development build, two runs each: 1,000 chunks took 22.1 and 22.0 ms before and 21.7 and 20.9 ms after the change, which is no real difference. 10,000 chunks took 293.8 and 291.9 ms before and 229.7 and 238.1 ms after, about 20% less. The time to compute the embeddings is not included.

### LLM query rewrite benchmark (16.1.3)

Measured with `cargo test --release --locked --manifest-path rust/Cargo.toml -p lattice-search --features eval --test rag_rewrite_bench -- --ignored --nocapture` against warm local Ollama `qwen2.5:3b` (2.5 s rewrite timeout, local-only, no cloud fallback) across `datasets/rag_eval_v1.json` (320 queries, 248 scored) and `datasets/rag_eval_ko_v1.json` (28 queries, 26 scored):

| Dataset | Mode | Scored Queries | Recall@5 | Overall p95 (ms) | Triggered | Adopted (Hit Rate) | Recall Improved | Rewrite p95 (ms) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `datasets/rag_eval_v1.json` | Rewrite OFF | 248 | `0.9496` | `14.76` | `0` | `0 (0.00%)` | `0` | `0.00` |
| `datasets/rag_eval_v1.json` | Rewrite ON (`qwen2.5:3b`) | 248 | `0.9496` | `1491.54` | `170` | `3 (1.76%)` | `0` | `1571.00` |
| `datasets/rag_eval_ko_v1.json` | Rewrite OFF | 26 | `1.0000` | `8.49` | `0` | `0 (0.00%)` | `0` | `0.00` |
| `datasets/rag_eval_ko_v1.json` | Rewrite ON (`qwen2.5:3b`) | 26 | `1.0000` | `978.71` | `6` | `0 (0.00%)` | `0` | `1055.00` |

Rule-based + expanded retrieval already delivers `0.9496` (EN) and `1.0000` (KO) Recall@5 under `15 ms` p95, whereas LLM rewrite adds `~1.0-1.5 s` p95 latency on insufficient/abstention turns for `1.76%` adoption (`0` recall uplift on the benchmark sets). `LATTICEAI_QUERY_REWRITE` therefore stays default OFF in Fast mode (opt-in via `LATTICEAI_QUERY_REWRITE=1`). On the frontend side, Vite 8.4.5 (Rolldown) already keeps `three`, `cytoscape`, and `reactflow` in lazy chunks off first paint (`149.8 KiB` initial static gzip JS within the `150.0 KiB` budget); forcing static `manualChunks` regressed initial gzip JS to `155.0-197.7 KiB` and was not adopted.

### 25-task adaptive harness matrix (WP1.1, WP1.2, WP2.4)

Measured with `scripts/benchmark_adaptive_harness.py` against pinned `llama-server` 9270 (16,384 ctx, 1 slot, `--reasoning off --cache-ram 0`, `LATTICEAI_AGENT_EXECUTE_TOKENS=512`, `LATTICEAI_AGENT_VERIFY_TOKENS=256`):

| Model | Arm | Passed | Layout reuse | Engine reuse | Repairs | Task wall p50 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `Qwen3.5-9B-Q4_K_M` | `standard:legacy` | 20/25 (80.0%) | 73.60% | 35.74% | 0 | 15.6 s |
| `Qwen3.5-9B-Q4_K_M` | `adaptive:legacy` | 20/25 (80.0%) | 73.60% | 35.74% | 0 | 19.0 s |
| `Qwen3.5-9B-Q4_K_M` | `adaptive:stable` | **21/25 (84.0%)** | 78.76% | 38.86% | 0 | 19.3 s |
| `Qwen3.5-0.8B-Q4_K_M` | `standard:legacy` | 5/25 (20.0%) | 74.57% | 45.31% | 16 | 5.1 s |
| `Qwen3.5-0.8B-Q4_K_M` | `adaptive:stable` | **10/25 (40.0%, +20.0pp)** | 72.96% | 27.70% | 32 | 5.8 s |

- **WP1.2 loop-rate audit**: across all 323 real-model generations in the 9B/0.8B harness runs and the D4 35B/3B matrices, `0/323` (`0.000%`, below the `< 0.5%` gate) terminated in a repetition loop.
- **Open gaps**: WP1.1 non-regression passed on 9B (`20/25 -> 21/25`, +5.16pp layout reuse), but agent layout reuse (`78.76%`) remains below 85% and chat reuse below 70%; WP2.4 uplift (+20.0pp on 0.8B, +4.0pp on 9B) remains below the +40pp / +15pp targets; WP3.3 parallel `best_of_n` has not yet been A/B-measured in `harness_bench`.

### Sustained mixed-load memory soak (§9.13)

Measured with `allocator_system --documents 2000 --settle-seconds 60 --mixed-seconds 180` on M5 32 GiB: idle `5.95 MiB`, initial 2,000-document (8,001-node) batch live peak `521.45 MiB`, post-release / 60 s settle `385.61 MiB`, followed by 12 continuous mixed ingest+BM25 cycles over `181.7 s` with post-release `phys_footprint` bounded at `115.16–161.66 MiB` (reclaiming to `131.84 MiB` on cycle 11), `0` OOMs, steady `87.0–95.7 qps`, and `0` static memory-reserve constants (`SYSTEM_RESERVE_MB` removed). Physical 8 GiB / 16 GiB 2-hour soak, 60-second return within +20% of idle, pre-plan idle −30% comparison, and 10-minute live host untracked drift remain open.

### Qwen4-35B-A3B multimodal + Engram SSD offload (M5 32 GiB, `llama.cpp` 1.1.1 build 12977)

Measured with `llama-server` 1.1.1 (`build 12977`, commit `1579b0254`), `Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf` (2-shard, 32.0 GB total), `--mmproj mmproj-BF16.gguf` (902.8 MB), `--lora qwen4-35b-a3b-multilingual-fix.gguf` (14.5 MB, auto-detected via GGUF `general.type=adapter` / `adapter.type=lora` header), `--load-mode mmap --lazy-mode on --override-tensor per_layer_token_embd=CPU -fa on -ngl 99 -c 16384 --parallel 1 --jinja`, sampling `temperature=1.0`, `top_p=0.95`, `min_p=0.01` (no `presence_penalty`):

| Check | Metric | Measured Result |
| --- | --- | --- |
| Startup | Ready time (`--load-mode mmap --lazy-mode on`) | `14.75 s` |
| Korean long-form (2 prompts, 512 max tok each) | Hanzi / Simplified Chinese contamination | `0 / 2,184` chars (`1,112` + `1,072` chars), `34.71–34.91 tok/s` |
| Multimodal VLM (128×128 red-left / blue-right PNG) | Visual accuracy & latency | Accurate Korean identification, `0` Hanzi, TTFT `458.5 ms`, `36.13 tok/s` |
| Cold Turn 1 (`1,425` prompt tokens) | Cold TTFT / Prefill / Decode | `2,267.8 ms` / `630.2 tok/s` / `34.92 tok/s` |
| Warm Turns 2–4 (`1,558–1,872` cached tokens) | Warm TTFT median / Decode median | **`266.9 ms`** (`261.7`, `319.3`, `266.9 ms`; −88.2% vs cold) / **`34.62 tok/s`** (`34.60–35.26 tok/s`) |
| Process memory (`proc_pid_rusage`) | Peak `phys_footprint` / Resident RSS | `3.16 GB` (`3,156,633,232 B`) / `5.61 GB` (`5,613,322,240 B`) |

## Historical Reference Baselines (Retired Python Harnesses)

> **Dated snapshots (not runnable today).** Preserved for cross-era context
> only: `scripts/profile_kg.py` (v9.6.0) and `scripts/bench_vector_index.py`
> (v11.1.0) measured the retired Python `lattice_brain` store using the
> deterministic hash embedder and synthetic corpora.

### Legacy v9.6.0 Python KG Profile (`500` & `5000` synthetic sources)

Measured on Apple Silicon (darwin), SQLite with FTS5 trigram, `tracemalloc`
enabled (which inflated Python allocation timings by ~2x):

- **500 sources (2,019 nodes / 6,546 edges, 21.2 MB DB)**:
  `ingest_source` p50 `6.9 ms` / p95 `17.7 ms` (~122 items/sec);
  `search` p50 `1.2 ms` / p95 `2.5 ms`;
  `traverse(depth=2)` p50 `4.8 ms` / p95 `5.2 ms`;
  `vector_search` (brute) p50 `287 ms` / p95 `294 ms`.
- **5000 sources (18,426 nodes / 62,534 edges, 198.8 MB DB)**:
  `ingest_source` p50 `20.1 ms` / p95 `54.6 ms` (~42 items/sec);
  `search` p50 `4.3 ms` / p95 `19.8 ms`;
  `traverse(depth=2)` p50 `12.2 ms` / p95 `15.8 ms`;
  `vector_search` (brute) p50 `1732 ms` / p95 `1774 ms`.

### Legacy v11.1.0 Vector Backend Comparison (2026-08-10, 10k & 50k synthetic vectors)

Measured on macOS (arm64), Python 3.14.5, SQLite 3.53.1, `hnswlib` 0.8.0,
uncapped candidates, deterministic hash embedder:

| Corpus | Backend | p50 ms | p95 ms | First ms | Recall@10 | Hybrid p50 ms |
|---|---|---:|---:|---:|---:|---:|
| 10,000 vectors (30 queries) | `brute` | 293.25 | 299.31 | 293.91 | 1.000 | 299.17 |
| 10,000 vectors (30 queries) | `quantized` | 640.58 | 650.15 | 636.87 | 0.987 | 653.33 |
| 10,000 vectors (30 queries) | `hnsw` | 7.01 | 7.50 | 799.95 | 0.953 | 10.07 |
| 50,000 vectors (15 queries) | `brute` | 1515.31 | 1522.94 | 1520.89 | 1.000 | 1514.75 |
| 50,000 vectors (15 queries) | `quantized` | 3254.76 | 3275.69 | 3253.54 | 0.967 | 3441.13 |
| 50,000 vectors (15 queries) | `hnsw` | 35.58 | 38.19 | 6114.60 | 0.987 | 43.90 |

Key takeaways from that 2026-08-10 sweep: exact brute scan scales linearly with
index size, `quantized` offered no RAM advantage over batched exact scans while
doubling latency (~2.2x), and `hnsw` kept hybrid latency well under 50 ms at
50k rows (motivation for Rust `HNSW_AUTO_MIN_ROWS = 512` + `hnsw+rescore`).
