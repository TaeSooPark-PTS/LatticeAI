from __future__ import annotations

import ctypes
import inspect
import json
import os
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Dict, Mapping, Optional, Tuple

GIB = 1024**3
VISION_FILES = ("preprocessor_config.json", "processor_config.json")
VISION_KEYS = ("vision_config", "vision_tower", "image_token_index", "image_token_id")
LIMIT_ENV = {
    "wired_limit_bytes": "LATTICEAI_MLX_WIRED_LIMIT_BYTES",
    "memory_limit_bytes": "LATTICEAI_MLX_MEMORY_LIMIT_BYTES",
    "cache_limit_bytes": "LATTICEAI_MLX_CACHE_LIMIT_BYTES",
}
PROMPT_CACHE_ENV = "LATTICEAI_MLX_PROMPT_CACHE_BYTES"


def select_loader(path: str) -> Tuple[Optional[str], str]:
    root = Path(path)
    config_path = root / "config.json"
    try:
        config = json.loads(config_path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None, "config.json is missing or unreadable"
    if not isinstance(config, dict):
        return None, "config.json is not an object"
    keys = [key for key in VISION_KEYS if key in config]
    if keys:
        return "mlx_vlm", f"config.json declares {keys[0]}"
    files = [name for name in VISION_FILES if (root / name).is_file()]
    if files:
        return "mlx_vlm", f"{files[0]} is present"
    return "mlx_lm", "config.json has no vision tower"


def parameters(function: Any) -> set[str]:
    try:
        return set(inspect.signature(function).parameters)
    except (TypeError, ValueError):
        return set()


def lm_sampling_kwargs(request: Any) -> Dict[str, Any]:
    try:
        from mlx_lm.sample_utils import make_logits_processors, make_sampler
    except ImportError:
        return {}
    sampler_args = {
        "temp": max(float(request.temperature), 0.0),
        "top_p": request.top_p,
        "min_p": request.min_p,
        "top_k": request.top_k,
    }
    accepted = parameters(make_sampler)
    kwargs: Dict[str, Any] = {
        "sampler": make_sampler(
            **{
                name: value
                for name, value in sampler_args.items()
                if value is not None and name in accepted
            }
        )
    }
    processor_args = {
        "repetition_penalty": request.repetition_penalty,
        "repetition_context_size": request.repetition_context_size,
        "presence_penalty": request.presence_penalty,
        "frequency_penalty": request.frequency_penalty,
    }
    chosen = {
        name: value
        for name, value in processor_args.items()
        if value is not None and name in parameters(make_logits_processors)
    }
    if any(name != "repetition_context_size" for name in chosen):
        kwargs["logits_processors"] = make_logits_processors(**chosen)
    return kwargs


def vlm_sampling_kwargs(request: Any, step: Callable[..., Any]) -> Dict[str, Any]:
    accepted = parameters(step)
    temperature_name = "temperature" if "temperature" in accepted else "temp"
    values = {
        temperature_name: float(request.temperature),
        "top_p": request.top_p,
        "top_k": request.top_k,
        "min_p": request.min_p,
        "repetition_penalty": request.repetition_penalty,
        "repetition_context_size": request.repetition_context_size,
    }
    return {
        name: value
        for name, value in values.items()
        if value is not None and (name in accepted or name == temperature_name)
    }


def seed_generator(seed: Optional[int]) -> None:
    if seed is None:
        return
    import mlx.core as mx

    mx.random.seed(int(seed))


def _positive(value: Optional[str]) -> Optional[int]:
    if value is None:
        return None
    try:
        number = int(value.strip())
    except ValueError:
        return None
    return number if number > 0 else None


@dataclass
class MemoryPlan:
    wired_limit_bytes: Optional[int] = None
    memory_limit_bytes: Optional[int] = None
    cache_limit_bytes: Optional[int] = None

    @classmethod
    def resolve(
        cls, requested: Mapping[str, Optional[int]], env: Mapping[str, str]
    ) -> "MemoryPlan":
        values: Dict[str, Optional[int]] = {}
        for field_name, variable in LIMIT_ENV.items():
            explicit = requested.get(field_name)
            values[field_name] = (
                explicit if explicit and explicit > 0 else _positive(env.get(variable))
            )
        return cls(**values)

    def apply(self, mx: Any) -> Dict[str, Any]:
        applied: Dict[str, Any] = {}
        ceiling = None
        if self.wired_limit_bytes is not None:
            info = mx.device_info() if hasattr(mx, "device_info") else {}
            ceiling = int(info.get("max_recommended_working_set_size", 0) or 0) or None
        setters = (
            ("wired_limit_bytes", "set_wired_limit", ceiling),
            ("memory_limit_bytes", "set_memory_limit", None),
            ("cache_limit_bytes", "set_cache_limit", None),
        )
        for field_name, setter, limit in setters:
            value = getattr(self, field_name)
            if value is None or not hasattr(mx, setter):
                continue
            if limit is not None:
                value = min(value, limit)
            previous = getattr(mx, setter)(value)
            applied[field_name] = {
                "value": value,
                "previous": int(previous) if previous is not None else None,
            }
        return applied


def prompt_cache_budget(env: Mapping[str, str], total_bytes: int) -> int:
    configured = env.get(PROMPT_CACHE_ENV)
    if configured is not None and configured.strip() == "0":
        return 0
    explicit = _positive(configured)
    if explicit is not None:
        return explicit
    if total_bytes <= 0:
        return GIB
    return max(GIB // 2, min(4 * GIB, total_bytes // 8))


PRESSURE_LEVELS = {1: "normal", 2: "warning", 4: "critical"}


def memory_pressure() -> Optional[str]:
    if sys.platform != "darwin":
        return None
    try:
        libc = ctypes.CDLL(None)
        value = ctypes.c_int(0)
        size = ctypes.c_size_t(ctypes.sizeof(value))
        status = libc.sysctlbyname(
            b"kern.memorystatus_vm_pressure_level",
            ctypes.byref(value),
            ctypes.byref(size),
            None,
            ctypes.c_size_t(0),
        )
    except (OSError, AttributeError):
        return None
    if status != 0:
        return None
    return PRESSURE_LEVELS.get(value.value)


def physical_memory() -> int:
    try:
        return int(os.sysconf("SC_PAGE_SIZE")) * int(os.sysconf("SC_PHYS_PAGES"))
    except (OSError, ValueError, AttributeError):
        return 0


__all__ = [
    "MemoryPlan",
    "lm_sampling_kwargs",
    "memory_pressure",
    "physical_memory",
    "prompt_cache_budget",
    "seed_generator",
    "select_loader",
    "vlm_sampling_kwargs",
]
