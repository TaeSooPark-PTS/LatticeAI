from __future__ import annotations

import sys
import types
from dataclasses import dataclass
from typing import Any, List, Optional

import pytest

from latticeai.mlx_prefix_cache import (
    APC_MAX_BLOCKS,
    APC_MIN_BLOCKS,
    VlmPrefixCaches,
    apc_block_count,
    kv_bytes_per_token,
)
from latticeai.worker_app import GenerateRequest, LoadedHandle, MlxRuntime

GIB = 1024**3


def test_kv_bytes_per_token_reads_the_text_config() -> None:
    nested = {
        "text_config": {
            "num_hidden_layers": 4,
            "num_attention_heads": 8,
            "num_key_value_heads": 2,
            "head_dim": 64,
        }
    }
    assert kv_bytes_per_token(nested) == 2 * 4 * 2 * 64 * 2
    flat = {"num_hidden_layers": 2, "num_attention_heads": 4, "hidden_size": 256}
    assert kv_bytes_per_token(flat) == 2 * 2 * 4 * 64 * 2
    assert kv_bytes_per_token({"num_hidden_layers": 2}) is None
    assert kv_bytes_per_token(None) is None
    assert kv_bytes_per_token({"text_config": "odd", "num_hidden_layers": True}) is None


def test_block_count_follows_the_budget_within_bounds() -> None:
    config = {
        "num_hidden_layers": 1,
        "num_attention_heads": 1,
        "head_dim": 1,
    }
    assert apc_block_count(16 * 4 * 100, config) == 100
    assert apc_block_count(0, config) == APC_MIN_BLOCKS
    assert apc_block_count(10**15, config) == APC_MAX_BLOCKS
    assert apc_block_count(GIB, {}) == GIB // (16 * 256 * 1024)


@dataclass
class Stats:
    matched_tokens: int = 0


class Manager:
    def __init__(self, num_blocks: int, block_size: int) -> None:
        self.num_blocks = num_blocks
        self.block_size = block_size
        self.stats = Stats()
        self.cleared = 0
        self.seen: List[List[int]] = []

    def clear(self) -> None:
        self.cleared += 1
        self.seen.clear()
        self.stats = Stats()

    def stats_snapshot(self) -> dict:
        return {"matched_tokens": self.stats.matched_tokens, "blocks": self.num_blocks}


@dataclass
class Piece:
    text: str
    prompt_tokens: int
    generation_tokens: int = 1
    finish_reason: Optional[str] = None


class Model:
    def __init__(self, mode: Optional[str]) -> None:
        self.language_model = types.SimpleNamespace(mode=mode)


@pytest.fixture
def fake_mlx_vlm(monkeypatch: pytest.MonkeyPatch) -> dict:
    record: dict = {"kwargs": [], "managers": []}

    def stream_generate(model, processor, prompt, image=None, max_tokens=256, **kwargs):
        record["kwargs"].append(kwargs)
        tokens = [ord(character) for character in prompt]
        manager = kwargs.get("apc_manager")
        if manager is not None:
            best = 0
            for seen in manager.seen:
                shared = 0
                while (
                    shared < min(len(seen), len(tokens))
                    and seen[shared] == tokens[shared]
                ):
                    shared += 1
                best = max(best, shared)
            manager.stats.matched_tokens += best
            manager.seen.append(tokens)
        yield Piece(text="o", prompt_tokens=len(tokens))
        yield Piece(text="k", prompt_tokens=len(tokens), finish_reason="stop")

    def apply_chat_template(
        processor, config, messages, num_images=0, enable_thinking=True
    ):
        assert not enable_thinking
        return (
            "".join(f"<{item['role']}>{item['content']}" for item in messages) + "<a>"
        )

    def make_manager(num_blocks: int, block_size: int) -> Manager:
        manager = Manager(num_blocks, block_size)
        record["managers"].append(manager)
        return manager

    package = types.ModuleType("mlx_vlm")
    package.stream_generate = stream_generate
    prompt_utils = types.ModuleType("mlx_vlm.prompt_utils")
    prompt_utils.apply_chat_template = apply_chat_template
    apc = types.ModuleType("mlx_vlm.apc")
    apc.model_apc_mode = lambda language_model: language_model.mode
    apc.APCManager = make_manager
    for name, module in {
        "mlx_vlm": package,
        "mlx_vlm.prompt_utils": prompt_utils,
        "mlx_vlm.apc": apc,
    }.items():
        monkeypatch.setitem(sys.modules, name, module)
    return record


def conversation(turns: int) -> GenerateRequest:
    messages = [{"role": "system", "content": "static rules " * 4}]
    for index in range(turns):
        messages.append({"role": "user", "content": f"question {index}"})
        if index < turns - 1:
            messages.append({"role": "assistant", "content": f"answer {index}"})
    return GenerateRequest(model_id="v", messages=messages)


def vision_runtime(mode: Optional[str] = "exact", budget: str = str(GIB)) -> MlxRuntime:
    runtime = MlxRuntime(
        env={"LATTICEAI_MLX_PROMPT_CACHE_BYTES": budget}, pressure=lambda: "normal"
    )
    config = {
        "text_config": {"num_hidden_layers": 2, "num_attention_heads": 2, "head_dim": 8}
    }
    runtime._loaded["v"] = LoadedHandle("mlx_vlm", Model(mode), object(), config=config)
    return runtime


def test_vision_models_reuse_the_conversation_prefix(fake_mlx_vlm: dict) -> None:
    runtime = vision_runtime()
    first: dict = {}
    assert runtime.generate(conversation(1), first) == "ok"
    assert first["cached_tokens"] == 0
    assert first["prefilled_tokens"] == first["prompt_tokens"]
    second: dict = {}
    runtime.generate(conversation(2), second)
    assert 0 < second["cached_tokens"] < second["prompt_tokens"]
    assert (
        second["prefilled_tokens"] == second["prompt_tokens"] - second["cached_tokens"]
    )
    manager = fake_mlx_vlm["managers"][0]
    assert manager.block_size == 16
    assert manager.num_blocks == APC_MAX_BLOCKS
    assert all(call["apc_manager"] is manager for call in fake_mlx_vlm["kwargs"])
    stats = runtime.cache_stats()["v"]["prefix_cache"]
    assert stats["matched_tokens"] == second["cached_tokens"]


def test_disabled_or_unsupported_prefix_caches_prefill_everything(
    fake_mlx_vlm: dict,
) -> None:
    runtime = vision_runtime()
    off: dict = {}
    request = conversation(2)
    request.prompt_cache = False
    runtime.generate(request, off)
    runtime.generate(request, off)
    assert off["cached_tokens"] == 0
    assert "apc_manager" not in fake_mlx_vlm["kwargs"][-1]
    unsupported = vision_runtime(mode=None)
    plain: dict = {}
    unsupported.generate(conversation(1), plain)
    unsupported.generate(conversation(2), plain)
    assert plain["cached_tokens"] == 0
    assert fake_mlx_vlm["managers"] == []
    assert unsupported.cache_stats() == {}
    starved = vision_runtime(budget="0")
    starved.generate(conversation(2), plain)
    assert plain["cached_tokens"] == 0
    assert fake_mlx_vlm["managers"] == []


def test_pressure_relief_and_unload_clear_the_prefix_cache(fake_mlx_vlm: dict) -> None:
    levels = iter(["normal", "warning", "normal"])
    runtime = vision_runtime()
    runtime._pressure = lambda: next(levels)
    runtime.generate(conversation(1), {})
    relieved: dict = {}
    runtime.generate(conversation(2), relieved)
    assert relieved["memory_relief"]["cleared_prefix_caches"] == 1
    assert relieved["cached_tokens"] == 0
    manager = fake_mlx_vlm["managers"][0]
    assert manager.cleared == 1
    assert runtime.unload("v") is True
    assert runtime.cache_stats() == {}
    runtime._loaded["v"] = LoadedHandle("mlx_vlm", Model("block"), object())
    runtime.generate(conversation(1), {})
    assert len(fake_mlx_vlm["managers"]) == 2
    assert runtime.unload("v") is True
    assert runtime.cache_stats() == {}


def test_a_missing_apc_module_leaves_generation_uncached(
    fake_mlx_vlm: dict, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setitem(sys.modules, "mlx_vlm.apc", None)
    caches = VlmPrefixCaches(GIB)
    assert caches.manager("v", Model("exact"), {}) is None
    assert caches.manager("v", Model("exact"), {}) is None
    assert caches.manager("w", object(), {}) is None
    assert caches.matched(None) == 0
    assert caches.clear() == 0
    assert caches.describe() == {}


def test_prefix_cache_stats_merge_with_the_text_cache_stats(fake_mlx_vlm: dict) -> None:
    runtime = vision_runtime()
    runtime._caches["v"] = types.SimpleNamespace(describe=lambda: {"entries": 1})
    runtime.generate(conversation(1), {})
    merged: Any = runtime.cache_stats()["v"]
    assert merged["entries"] == 1
    assert "prefix_cache" in merged


def test_prefixes_do_not_cross_sessions_or_workspaces(fake_mlx_vlm: dict) -> None:
    runtime = vision_runtime()
    for scope in ("a/session", "b/session", "b/new", "a/session"):
        req = conversation(1)
        req.cache_scope = scope
        metrics: dict = {}
        runtime.generate(req, metrics)
        assert metrics["cached_tokens"] == 0
    assert len(fake_mlx_vlm["managers"]) == 4
