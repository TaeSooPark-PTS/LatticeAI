from __future__ import annotations

import importlib
from typing import Any, Dict, Mapping, Optional

APC_BLOCK_SIZE = 16
APC_MIN_BLOCKS = 16
APC_MAX_BLOCKS = 4096
FALLBACK_TOKEN_BYTES = 256 * 1024


def _section(config: Any) -> Mapping[str, Any]:
    if not isinstance(config, Mapping):
        return {}
    text = config.get("text_config")
    return text if isinstance(text, Mapping) else config


def _count(section: Mapping[str, Any], name: str) -> Optional[int]:
    value = section.get(name)
    return value if isinstance(value, int) and value > 0 else None


def kv_bytes_per_token(config: Any) -> Optional[int]:
    section = _section(config)
    layers = _count(section, "num_hidden_layers")
    heads = _count(section, "num_attention_heads")
    kv_heads = _count(section, "num_key_value_heads") or heads
    head_dim = _count(section, "head_dim")
    hidden = _count(section, "hidden_size")
    if head_dim is None and hidden is not None and heads is not None:
        head_dim = hidden // heads
    if layers is None or kv_heads is None or not head_dim:
        return None
    return 2 * layers * kv_heads * head_dim * 2


def apc_block_count(budget_bytes: int, config: Any) -> int:
    per_token = kv_bytes_per_token(config) or FALLBACK_TOKEN_BYTES
    blocks = budget_bytes // (APC_BLOCK_SIZE * per_token)
    return max(APC_MIN_BLOCKS, min(APC_MAX_BLOCKS, blocks))


class VlmPrefixCaches:
    def __init__(self, budget_bytes: int) -> None:
        self._budget = budget_bytes
        self._managers: Dict[str, Optional[Any]] = {}

    def manager(self, model_id: str, model: Any, config: Any) -> Optional[Any]:
        if self._budget <= 0:
            return None
        if model_id in self._managers:
            return self._managers[model_id]
        created = self._create(model, config)
        self._managers[model_id] = created
        return created

    def _create(self, model: Any, config: Any) -> Optional[Any]:
        try:
            apc = importlib.import_module("mlx_vlm.apc")
        except ImportError:
            return None
        language_model = getattr(model, "language_model", None)
        if language_model is None or apc.model_apc_mode(language_model) is None:
            return None
        return apc.APCManager(
            num_blocks=apc_block_count(self._budget, config),
            block_size=APC_BLOCK_SIZE,
        )

    @staticmethod
    def matched(manager: Optional[Any]) -> int:
        if manager is None:
            return 0
        return int(getattr(manager.stats, "matched_tokens", 0))

    def drop(self, model_id: str) -> None:
        self._managers.pop(model_id, None)

    def drop_all(self) -> None:
        self._managers.clear()

    def clear(self) -> int:
        cleared = 0
        for manager in self._managers.values():
            if manager is not None:
                manager.clear()
                cleared += 1
        return cleared

    def describe(self) -> Dict[str, Dict[str, Any]]:
        return {
            model_id: dict(manager.stats_snapshot())
            for model_id, manager in self._managers.items()
            if manager is not None
        }
