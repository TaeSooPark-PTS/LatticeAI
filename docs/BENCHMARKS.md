[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./BENCHMARKS.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/BENCHMARKS.md)

# Model Robustness Benchmarks

> Status: reference 2026-07-21
>
> **Active Rust retrieval gate:** CI requires recall@10 of at least 0.99 on
> the RAG evaluation and index churn suites. See [Retrieval Performance](PERFORMANCE.md)
> for the 10,000-vector warm latency benchmark.
>
> **Dated snapshot below.** The model-output repair harness documented in the
> remainder of this page (`scripts/bench_models.py`) went with the Python agent
> loop when 11.5.1 ported it to Rust, and `latticeai.core.agent_eval` /
> `scripts/agent_eval.py` followed (the last of them deleted in 11.8.0). The
> methodology and honesty notes below are kept as the record of how those
> numbers were produced.

Methodology and results for `scripts/bench_models.py`, a harness that measured
how well the agent loop turns model output into executable actions across model
quality tiers. Companion to [CI & Release Gates](CI_AND_RELEASE_GATES.md).

## What is measured

The product claim is that the Brain stays durable "across any AI model": weaker
models emit sloppier output, but the loop repairs it and still completes the
task. The harness turns that into three numbers per tier:

- **success_rate** — fraction of model outputs that become a valid agent action
  (the task can proceed).
- **repair_rate** — of the successful parses, the fraction that succeeded *only
  because* the loop's tolerant parser had to repair the output. High = "this
  tier leans hard on the loop's robustness".
- **latency_ms** — see the honesty note below.

Every output is fed through the **real** parser the production loop uses:
`latticeai.core.agent.extract_action_details` (called from `agent.py` in the
plan/execute/verify phases). The harness does not reimplement parsing — it
measures the shipping code. Its known repair tolerances are: `think_strip`
(strip `<think>` blocks), `fence` (unwrap ```` ```json ````), `slice` (extract
the `{...}` span from prose), `trailing_comma`, and `python_literal`
(`ast.literal_eval` of a single-quoted dict).

An `agent-loop` reference row additionally runs the real
`latticeai.core.agent_eval.run_agent_eval` state machine over its 20 scripted
scenarios and reports its success and recovery rates.

## Honesty note on latency

In **scripted** mode, `latency_ms` is the **parse+repair cost only**
(microseconds). It is **not** model inference time and must not be read as such.
True generation latency is only meaningful in **live** mode against a real
endpoint.

## Modes

1. **scripted** (default; no model, no network): a curated corpus of
   model-realistic outputs per tier. Deterministic; proves the harness works and
   exposes the loop's repair boundary. Some weak-tier entries are *intentionally
   broken* past the repair boundary so `success_rate < 1.0` is a real finding,
   not a rigged demo. A self-check asserts every corpus entry's expected
   parse/fail outcome matches reality (0 mismatches = healthy).
2. **live** (opt-in): sends a fixed prompt set to an OpenAI-compatible local
   endpoint (LM Studio / llama.cpp / vLLM), runs the real completions through
   the same parser, and reports **true** generation latency. Falls back to a
   clear "SKIPPED" line if the endpoint is unreachable.

## Running

```bash
# Scripted matrix (always works):
.venv/bin/python scripts/bench_models.py

# With machine-readable output:
.venv/bin/python scripts/bench_models.py --json bench.json

# Against a real local model (OpenAI-compatible endpoint):
.venv/bin/python scripts/bench_models.py \
    --live-endpoint http://127.0.0.1:1234/v1 --model my-local-model
```

Exit code is non-zero only if the harness self-check finds an inconsistency (a
real bug); a low score on a weak tier is a finding, not a failure.

## Reference results (scripted, 2026-07-21)

Captured on the maintainer's machine; latency is parse-only.

| Tier | success_rate | repair_rate | n | repairs exercised |
|------|-------------:|------------:|--:|-------------------|
| frontier (clean JSON) | 1.00 | 0.00 | 6 | — |
| mid-local (fenced/prose/commas) | 1.00 | 1.00 | 6 | fence×3, slice×1, trailing_comma×2 |
| weak-local (think/py-literal/broken) | 0.625 | 1.00 | 8 | think_strip×2, python_literal×2, fence×1, trailing_comma×1 |

Agent-loop reference (real state machine): **success_rate 1.00**, **recovery_rate
0.70** over 20 scenarios. Harness self-check: **0 mismatches**.

Reading the matrix: the mid tier is fully recoverable — every output needed a
repair, and all succeeded, which is exactly the "durable across models" claim in
action. The weak tier's 0.625 is the honest boundary: the 3 genuinely broken
outputs (pure prose, missing `action` field, truncated braces) cannot and should
not parse.

## Measurable vs not-measurable (honest scope)

**This harness can measure:**
- Whether a given model's raw output survives the loop's parser (success_rate).
- How much the loop's repair layer is doing the work (repair_rate + which
  tolerances fire).
- Real end-to-end generation latency in `live` mode.
- End-to-end loop completion over the scripted scenario suite.

**This harness does NOT measure:**
- Task *correctness* / answer quality — only that an action is well-formed and
  executable, not that it is the *right* action.
- Multi-turn reasoning quality or tool-selection accuracy beyond the scripted
  scenarios.
- Throughput/latency under concurrency or on other hardware.
- Any cloud model (no keys are used; live mode targets local endpoints only).
- A representative sample of "all models" — scripted tiers are archetypes, not a
  statistical population. For real numbers on a specific model, use `live` mode.


## Native retrieval and cancellation checks

With the unchanged v1 dataset and `ValidFrom`, the deterministic chat path scored 1.000000 Recall@5, 0.918683 MRR and 0.927078 NDCG@10. Conflict Recall@5 reached 1.000000 and ambiguous MRR reached 0.885417. The ranker discounts provisional titles for ordinary queries. For disagreements it uses a matching parenthetical alias to surface a corresponding draft already in the scoped results. Grounding and temporal exclusion remain separate checks.

For an offline comparison, replace both model directories below with installed ONNX bundles containing SHA-256 manifests. Use an empty output directory for each run.

```bash
cd rust
LATTICE_NEURAL_EVAL_DIR="$PWD/target/neural-$(date +%s)" \
LATTICE_EVAL_EMBEDDER=/models/embedding \
LATTICE_EVAL_RERANKER=/models/reranker \
cargo test --locked --release -p lattice-rag --test neural_onnx run_verified_onnx -- --ignored --exact
```

The runner writes embedding inputs, `embeddings.json`, `candidates.json`, `rerank_scores.json` and `report.json`. Compare hash, neural and reranked scores separately for each timestamp mode, model digest, dimension and provider. Missing models fail at verification. Keep the existing index until 14 consecutive valid runs on the same hardware support separate neural thresholds. The generated ONNX fixture only checks the pipeline.

From the repository root, set `LATTICE_MLX_SOAK_SECONDS=28800` when running `python -m pytest tests/unit/test_mlx_worker_engine.py -k cancellation_soak` for an eight-hour synthetic slow-consumer run. Run `cargo test -p lattice-engine --test sidecar_soak` from `rust/` on a Unix runner with private sockets. Measure idle RSS and queue depth separately on real hardware.

## Real-model retrieval evaluation (v14.4.0)

Measured on `datasets/rag_eval_v1.json` (`rag-eval-v1.0.0`, 40 documents, 320 queries, 248 answerable), Apple Silicon (MPS), `sentence-transformers` 6.3.0, `transformers` 5.24.1, `torch` 2.15.0. Workspace boundary leaks were 0 and the superseded exclusion rate 1.0 in all six runs.

| Mode | Retriever | Recall@5 | MRR | nDCG@10 |
| --- | --- | :---: | :---: | :---: |
| Constant timestamps | Hash embedder | 0.9839 | 0.9026 | 0.9009 |
| Constant timestamps | EmbeddingGemma 2 | 1.0000 | 0.8770 | 0.8924 |
| Constant timestamps | EmbeddingGemma 2 + reranker | 1.0000 | 0.9859 | 0.9806 |
| `valid_from` timestamps | Hash embedder | 0.9859 | 0.8858 | 0.8887 |
| `valid_from` timestamps | EmbeddingGemma 2 | 1.0000 | 0.8575 | 0.8785 |
| `valid_from` timestamps | EmbeddingGemma 2 + reranker | 1.0000 | 0.9671 | 0.9666 |

Latency on the same machine: query embedding p95 20 ms (312 ms in an earlier run), reranking 19 candidates p50 313 ms and p95 349 ms, first rerank call 1.6–1.9 s.

These numbers are historical. They were produced by the torch-based Python
stack, which has since been removed along with `scripts/run_neural_retrieval_eval.py`
and the `rag` extra. Text embedding and reranking now run natively in
`lattice-host` through ONNX Runtime, and this table has not been re-measured on
that path.

The dataset is small and synthetic: the numbers compare retriever configurations and do not predict quality on a personal brain. This evaluation runs manually on cached weights; the CI gates remain deterministic and hash-based.
