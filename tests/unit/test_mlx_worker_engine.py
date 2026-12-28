from __future__ import annotations

import json
import sys
import types
from dataclasses import dataclass
from pathlib import Path
from typing import Any, List, Optional

import pytest

from latticeai.mlx_options import (
    GIB,
    MemoryPlan,
    lm_sampling_kwargs,
    prompt_cache_budget,
    select_loader,
    vlm_sampling_kwargs,
)
from latticeai.mlx_prompt_cache import PromptCacheStore, common_prefix
from latticeai.worker_app import GenerateRequest, LoadedHandle, MlxRuntime


class Layer:
    def __init__(self) -> None:
        self.offset = 0
        self.nbytes = 0


class FakeOps:
    def __init__(
        self, trimmable: bool = True, per_token: int = 10, offsets: bool = True
    ) -> None:
        self.trimmable = trimmable
        self.per_token = per_token
        self.offsets = offsets
        self.trims: List[int] = []

    def make(self) -> List[Layer]:
        return [Layer()]

    def can_trim(self, cache: List[Layer]) -> bool:
        return self.trimmable

    def trim(self, cache: List[Layer], count: int) -> int:
        self.trims.append(count)
        cache[0].offset -= count
        return count

    def offset(self, cache: List[Layer]) -> Optional[int]:
        return cache[0].offset if self.offsets else None

    def nbytes(self, cache: List[Layer]) -> int:
        return cache[0].offset * self.per_token


def feed(checkout: Any, generated: List[int]) -> None:
    checkout.cache[0].offset += len(checkout.remaining) + max(len(generated) - 1, 0)


def test_common_prefix_counts_matching_leading_tokens() -> None:
    assert common_prefix([1, 2, 3], [1, 2, 4]) == 2
    assert common_prefix([], [1]) == 0
    assert common_prefix([1, 2], [1, 2, 3]) == 2


def test_prompt_cache_reuses_the_longest_prefix_and_trims_the_rest() -> None:
    ops = FakeOps()
    store = PromptCacheStore(ops, budget_bytes=10_000)
    first = store.checkout("m", [1, 2, 3, 4])
    assert first.reused == 0 and first.remaining == [1, 2, 3, 4]
    feed(first, [9, 8])
    store.checkin("m", first, [9, 8])
    assert store.entries["m"][0].tokens == [1, 2, 3, 4, 9]
    second = store.checkout("m", [1, 2, 3, 7, 7])
    assert second.reused == 3
    assert second.remaining == [7, 7]
    assert ops.trims == [2]
    assert second.cache[0].offset == 3
    feed(second, [5])
    store.checkin("m", second, [5])
    same = store.checkout("m", [1, 2, 3, 7, 7])
    assert same.reused == 4
    assert same.remaining == [7]
    assert store.describe()["hits"] == 2
    assert store.describe()["reused_tokens"] == 7
    assert store.checkout("other", [1, 2, 3]).reused == 0


def test_untrimmable_caches_are_only_reused_as_exact_prefixes() -> None:
    ops = FakeOps(trimmable=False)
    store = PromptCacheStore(ops, budget_bytes=10_000)
    first = store.checkout("m", [1, 2, 3])
    feed(first, [4])
    store.checkin("m", first, [4])
    assert store.checkout("m", [1, 2, 9]).reused == 0
    extended = store.checkout("m", [1, 2, 3, 5, 6])
    assert extended.reused == 3
    assert ops.trims == []


def test_eviction_respects_entry_count_bytes_and_oversize_entries() -> None:
    ops = FakeOps(per_token=10)
    store = PromptCacheStore(ops, budget_bytes=100, max_entries=2)
    for prompt in ([1, 1, 1], [2, 2, 2], [3, 3, 3]):
        checkout = store.checkout("m", prompt)
        feed(checkout, [])
        store.checkin("m", checkout, [])
    assert [entry.tokens for entry in store.entries["m"]] == [[2, 2, 2], [3, 3, 3]]
    big = store.checkout("m", list(range(50, 70)))
    feed(big, [])
    store.checkin("m", big, [])
    assert store.describe()["dropped_oversize"] == 1
    assert store.total_bytes() <= 100
    assert store.shrink(1) == 30
    assert store.clear() == 30
    assert store.describe()["entries"] == 0


def test_missing_offsets_fall_back_to_the_fed_token_count() -> None:
    store = PromptCacheStore(FakeOps(offsets=False), budget_bytes=10_000)
    checkout = store.checkout("m", [1, 2, 3])
    checkout.cache[0].offset = 4
    store.checkin("m", checkout, [7, 8])
    assert store.entries["m"][0].tokens == [1, 2, 3, 7]


def write_config(directory: Path, config: Any, extra: Optional[str] = None) -> str:
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "config.json").write_text(json.dumps(config), encoding="utf-8")
    if extra:
        (directory / extra).write_text("{}", encoding="utf-8")
    return str(directory)


def test_loader_selection_reads_the_artifact(tmp_path: Path) -> None:
    assert select_loader(write_config(tmp_path / "v", {"vision_config": {}})) == (
        "mlx_vlm",
        "config.json declares vision_config",
    )
    assert (
        select_loader(write_config(tmp_path / "p", {}, "preprocessor_config.json"))[0]
        == "mlx_vlm"
    )
    assert select_loader(write_config(tmp_path / "t", {"model_type": "llama"})) == (
        "mlx_lm",
        "config.json has no vision tower",
    )
    assert select_loader(str(tmp_path / "missing"))[0] is None
    assert select_loader(write_config(tmp_path / "list", [1]))[0] is None


class FakeMx:
    def __init__(self) -> None:
        self.calls: List[tuple[str, int]] = []

    def device_info(self) -> dict:
        return {"max_recommended_working_set_size": 1000}

    def set_wired_limit(self, value: int) -> int:
        self.calls.append(("wired", value))
        return 0

    def set_memory_limit(self, value: int) -> int:
        self.calls.append(("memory", value))
        return 5

    def set_cache_limit(self, value: int) -> int:
        self.calls.append(("cache", value))
        return 6


def test_memory_plans_prefer_requests_then_environment_and_clamp_wiring() -> None:
    env = {
        "LATTICEAI_MLX_WIRED_LIMIT_BYTES": "4000",
        "LATTICEAI_MLX_CACHE_LIMIT_BYTES": "nope",
    }
    plan = MemoryPlan.resolve(
        {"memory_limit_bytes": 2000, "cache_limit_bytes": None}, env
    )
    assert plan == MemoryPlan(
        wired_limit_bytes=4000, memory_limit_bytes=2000, cache_limit_bytes=None
    )
    mx = FakeMx()
    applied = plan.apply(mx)
    assert mx.calls == [("wired", 1000), ("memory", 2000)]
    assert applied["wired_limit_bytes"] == {"value": 1000, "previous": 0}
    assert applied["memory_limit_bytes"] == {"value": 2000, "previous": 5}
    assert MemoryPlan.resolve({}, {}).apply(mx) == {}


def test_prompt_cache_budget_scales_with_ram_and_honours_overrides() -> None:
    assert prompt_cache_budget({}, 32 * GIB) == 4 * GIB
    assert prompt_cache_budget({}, 8 * GIB) == GIB
    assert prompt_cache_budget({}, 2 * GIB) == GIB // 2
    assert prompt_cache_budget({}, 0) == GIB
    assert prompt_cache_budget({"LATTICEAI_MLX_PROMPT_CACHE_BYTES": "0"}, 32 * GIB) == 0
    assert (
        prompt_cache_budget({"LATTICEAI_MLX_PROMPT_CACHE_BYTES": "123"}, 32 * GIB)
        == 123
    )


def test_vlm_sampling_passes_only_parameters_the_step_accepts() -> None:
    def step(input_ids, model, *, temperature=0.0, top_p=1.0, repetition_penalty=None):
        return None

    request = GenerateRequest(
        model_id="m",
        message="hi",
        temperature=0.7,
        top_p=0.9,
        top_k=40,
        repetition_penalty=1.1,
    )
    assert vlm_sampling_kwargs(request, step) == {
        "temperature": 0.7,
        "top_p": 0.9,
        "repetition_penalty": 1.1,
    }

    def legacy(prompt, *, temp=0.0):
        return None

    assert vlm_sampling_kwargs(GenerateRequest(model_id="m", message="x"), legacy) == {
        "temp": 0.2
    }


def test_generate_request_validates_sampling_ranges() -> None:
    with pytest.raises(ValueError):
        GenerateRequest(model_id="m", message="x", top_p=0.0)
    with pytest.raises(ValueError):
        GenerateRequest(model_id="m", message="x", min_p=1.0)
    with pytest.raises(ValueError):
        GenerateRequest(model_id="m", message="x", seed=-1)


@dataclass
class Response:
    text: str
    token: int
    prompt_tokens: int
    prompt_tps: float = 100.0
    generation_tokens: int = 0
    generation_tps: float = 50.0
    peak_memory: float = 1.5
    finish_reason: Optional[str] = None


class Tokenizer:
    bos_token = None

    def apply_chat_template(
        self,
        messages,
        tokenize=False,
        add_generation_prompt=True,
        enable_thinking=True,
    ):
        assert not enable_thinking
        return (
            "".join(f"<{item['role']}>{item['content']}" for item in messages) + "<a>"
        )

    def encode(self, prompt: str, add_special_tokens: bool = True) -> List[int]:
        return [ord(character) for character in prompt]


@pytest.fixture
def fake_mlx_lm(monkeypatch: pytest.MonkeyPatch) -> dict:
    record: dict = {"feeds": [], "sampler": [], "processors": []}

    def stream_generate(model, tokenizer, prompt, max_tokens=256, **kwargs):
        record["feeds"].append(list(prompt))
        record["kwargs"] = kwargs
        cache = kwargs.get("prompt_cache")
        outputs = [ord("o"), ord("k")]
        if cache is not None:
            cache[0].offset += len(prompt) + len(outputs) - 1
        for index, token in enumerate(outputs):
            yield Response(
                text=chr(token),
                token=token,
                prompt_tokens=len(prompt),
                generation_tokens=index + 1,
                finish_reason="stop" if index == len(outputs) - 1 else None,
            )

    def make_sampler(temp=0.0, top_p=0.0, min_p=0.0, top_k=0):
        record["sampler"].append(
            {"temp": temp, "top_p": top_p, "min_p": min_p, "top_k": top_k}
        )
        return "sampler"

    def make_logits_processors(repetition_penalty=None, repetition_context_size=20):
        record["processors"].append((repetition_penalty, repetition_context_size))
        return ["processor"]

    def trim_prompt_cache(cache, count):
        cache[0].offset -= count
        return count

    package = types.ModuleType("mlx_lm")
    package.stream_generate = stream_generate
    sample_utils = types.ModuleType("mlx_lm.sample_utils")
    sample_utils.make_sampler = make_sampler
    sample_utils.make_logits_processors = make_logits_processors
    models = types.ModuleType("mlx_lm.models")
    cache_module = types.ModuleType("mlx_lm.models.cache")
    cache_module.make_prompt_cache = lambda model: [Layer()]
    cache_module.can_trim_prompt_cache = lambda cache: True
    cache_module.trim_prompt_cache = trim_prompt_cache
    for name, module in {
        "mlx_lm": package,
        "mlx_lm.sample_utils": sample_utils,
        "mlx_lm.models": models,
        "mlx_lm.models.cache": cache_module,
    }.items():
        monkeypatch.setitem(sys.modules, name, module)
    return record


def test_runtime_reuses_the_prompt_cache_across_requests(fake_mlx_lm: dict) -> None:
    runtime = MlxRuntime(env={"LATTICEAI_MLX_PROMPT_CACHE_BYTES": str(GIB)})
    runtime._loaded["m"] = LoadedHandle("mlx_lm", object(), Tokenizer())
    first: dict = {}
    assert (
        runtime.generate(
            GenerateRequest(model_id="m", system="rules", message="one"), first
        )
        == "ok"
    )
    assert first["cached_tokens"] == 0
    assert first["prompt_tokens"] == first["prefilled_tokens"]
    assert first["finish_reason"] == "stop"
    second: dict = {}
    request = GenerateRequest(
        model_id="m",
        system="rules",
        message="two",
        top_p=0.9,
        top_k=20,
        repetition_penalty=1.2,
        seed=None,
    )
    assert runtime.generate(request, second) == "ok"
    shared = len("<system>rules<user>")
    assert second["cached_tokens"] == shared
    assert second["prefilled_tokens"] == second["prompt_tokens"] - shared
    assert fake_mlx_lm["feeds"][1] == [ord(c) for c in "two<a>"]
    assert fake_mlx_lm["sampler"][-1] == {
        "temp": 0.2,
        "top_p": 0.9,
        "min_p": 0.0,
        "top_k": 20,
    }
    assert fake_mlx_lm["processors"][-1] == (1.2, 20)
    assert fake_mlx_lm["kwargs"]["logits_processors"] == ["processor"]
    stats = runtime.cache_stats()["m"]
    assert stats["hits"] == 1 and stats["misses"] == 1
    uncached: dict = {}
    runtime.generate(
        GenerateRequest(
            model_id="m", system="rules", message="two", prompt_cache=False
        ),
        uncached,
    )
    assert uncached["cached_tokens"] == 0
    with runtime.metal:
        assert runtime._relieve("moderate")["freed_prompt_cache_bytes"] == 0
        assert runtime._relieve("critical")["level"] == "critical"
    assert runtime.cache_stats()["m"]["entries"] == 0
    assert not runtime.metal.locked()


def test_runtime_skips_the_cache_with_a_draft_model_and_reports_cancellation(
    fake_mlx_lm: dict,
) -> None:
    runtime = MlxRuntime(env={})
    runtime._loaded["m"] = LoadedHandle(
        "mlx_lm", object(), Tokenizer(), draft_model="draft"
    )
    metrics: dict = {}
    pieces = runtime.stream(
        GenerateRequest(model_id="m", message="hi"), lambda: True, metrics
    )
    assert list(pieces) == []
    assert metrics["cancelled"] is True
    assert "kwargs" not in fake_mlx_lm
    runtime.generate(GenerateRequest(model_id="m", message="hi"))
    assert fake_mlx_lm["kwargs"]["draft_model"] == "draft"
    assert "prompt_cache" not in fake_mlx_lm["kwargs"]
    assert runtime.cache_stats() == {}
    assert lm_sampling_kwargs(GenerateRequest(model_id="m", message="x")) == {
        "sampler": "sampler"
    }
    assert not runtime.metal.locked()


def test_loading_follows_the_selected_loader_then_falls_back(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    attempts: List[str] = []

    def fake_load(self, loader, path, draft_path):
        attempts.append(loader)
        if loader == "mlx_lm":
            raise RuntimeError("no text weights")
        return LoadedHandle(loader, object(), object())

    monkeypatch.setattr(MlxRuntime, "_load_with", fake_load)
    runtime = MlxRuntime(env={})
    text = write_config(tmp_path / "t", {"model_type": "llama"})
    assert runtime.load("a", text) == "mlx_vlm"
    assert attempts == ["mlx_lm", "mlx_vlm"]
    assert runtime.describe("a")["loader_reason"].startswith(
        "config.json has no vision tower; after mlx_lm failed"
    )
    attempts.clear()
    vision = write_config(tmp_path / "v", {"vision_config": {}})
    assert runtime.load("b", vision) == "mlx_vlm"
    assert attempts == ["mlx_vlm"]
    assert runtime.describe("b") == {
        "loader_reason": "config.json declares vision_config"
    }
    assert runtime.describe("missing") == {}
    assert runtime.unload("b") is True


def test_runtime_relieves_memory_pressure_before_generating(fake_mlx_lm: dict) -> None:
    levels = iter(["normal", "warning", "critical"])
    runtime = MlxRuntime(env={}, pressure=lambda: next(levels))
    runtime._loaded["m"] = LoadedHandle("mlx_lm", object(), Tokenizer())
    calm: dict = {}
    runtime.generate(GenerateRequest(model_id="m", system="rules", message="one"), calm)
    assert "memory_relief" not in calm
    warned: dict = {}
    runtime.generate(
        GenerateRequest(model_id="m", system="rules", message="two"), warned
    )
    assert warned["memory_relief"]["level"] == "moderate"
    assert warned["cached_tokens"] > 0
    critical: dict = {}
    runtime.generate(
        GenerateRequest(model_id="m", system="rules", message="three"), critical
    )
    assert critical["memory_relief"]["level"] == "critical"
    assert critical["memory_relief"]["freed_prompt_cache_bytes"] == 0
    assert critical["cached_tokens"] == 0
    assert [item["level"] for item in runtime.relief] == ["moderate", "critical"]


def test_memory_pressure_reads_the_kernel_level_on_macos() -> None:
    from latticeai.mlx_options import memory_pressure

    level = memory_pressure()
    if sys.platform == "darwin":
        assert level in ("normal", "warning", "critical")
    else:
        assert level is None


def test_runtime_accepts_multi_turn_messages_and_reuses_prefix(
    fake_mlx_lm: dict,
) -> None:
    runtime = MlxRuntime(env={}, pressure=lambda: "normal")
    runtime._loaded["m"] = LoadedHandle("mlx_lm", object(), Tokenizer())
    turn1: dict = {}
    runtime.generate(
        GenerateRequest(
            model_id="m",
            messages=[
                {"role": "system", "content": "static rules"},
                {"role": "user", "content": "turn one"},
            ],
        ),
        turn1,
    )
    assert turn1["cached_tokens"] == 0
    turn2: dict = {}
    runtime.generate(
        GenerateRequest(
            model_id="m",
            messages=[
                {"role": "system", "content": "static rules"},
                {"role": "user", "content": "turn one"},
                {"role": "assistant", "content": "reply one"},
                {"role": "user", "content": "turn two"},
            ],
        ),
        turn2,
    )
    assert turn2["cached_tokens"] > 0


def test_cache_switch_discards_prior_scope(fake_mlx_lm: dict) -> None:
    runtime = MlxRuntime(env={"LATTICEAI_MLX_PROMPT_CACHE_BYTES": str(GIB)})
    runtime._loaded["m"] = LoadedHandle("mlx_lm", object(), Tokenizer())
    for scope in ("a/session", "b/session", "b/next", "a/session"):
        metrics: dict = {}
        runtime.generate(
            GenerateRequest(model_id="m", message="same text", cache_scope=scope),
            metrics,
        )
        assert metrics["cached_tokens"] == 0


def test_slow_reader_and_full_queue_cancellation_soak() -> None:
    import asyncio
    import os
    import threading
    import time

    from latticeai.mlx_stream import bounded_stream

    metal = threading.Lock()
    full = threading.Event()

    def pieces(cancelled):
        with metal:
            for index in range(32):
                if cancelled():
                    return
                if index == 2:
                    full.set()
                yield str(index)

    async def run():
        deadline = time.monotonic() + float(
            os.environ.get("LATTICE_MLX_SOAK_SECONDS", "0")
        )
        cycles = 0
        while cycles < 100 or time.monotonic() < deadline:
            full.clear()
            stream = bounded_stream(pieces, capacity=1)
            assert await anext(stream) == "0"
            assert await asyncio.to_thread(full.wait, 2)
            await asyncio.wait_for(stream.aclose(), 2)
            assert not metal.locked()
            if cycles % 10 == 0:
                received = []
                async for piece in bounded_stream(pieces, capacity=1):
                    await asyncio.sleep(0.001)
                    received.append(piece)
                assert received == list(map(str, range(32)))
            cycles += 1
        stalled = bounded_stream(pieces, capacity=1, stall_seconds=0.05)
        assert await anext(stalled) == "0"
        await asyncio.sleep(0.15)
        assert not metal.locked()
        assert await anext(stalled) == "1"
        with pytest.raises(TimeoutError, match="stalled"):
            await anext(stalled)

    asyncio.run(run())
