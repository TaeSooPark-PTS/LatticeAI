from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Dict, List, Optional, Protocol, Sequence


class CacheOps(Protocol):
    def make(self) -> Any: ...

    def can_trim(self, cache: Any) -> bool: ...

    def trim(self, cache: Any, count: int) -> int: ...

    def offset(self, cache: Any) -> Optional[int]: ...

    def nbytes(self, cache: Any) -> int: ...


@dataclass
class CacheEntry:
    tokens: List[int]
    cache: Any
    nbytes: int
    used: int


@dataclass
class Checkout:
    cache: Any
    reused: int
    remaining: List[int]
    prompt: List[int]


@dataclass
class StoreStats:
    hits: int = 0
    misses: int = 0
    reused_tokens: int = 0
    evictions: int = 0
    freed_bytes: int = 0
    dropped_oversize: int = 0


def common_prefix(left: Sequence[int], right: Sequence[int]) -> int:
    limit = min(len(left), len(right))
    index = 0
    while index < limit and left[index] == right[index]:
        index += 1
    return index


@dataclass
class PromptCacheStore:
    ops: CacheOps
    budget_bytes: int
    max_entries: int = 4
    entries: Dict[str, List[CacheEntry]] = field(default_factory=dict)
    stats: StoreStats = field(default_factory=StoreStats)
    _tick: int = 0

    def _now(self) -> int:
        self._tick += 1
        return self._tick

    def checkout(self, key: str, prompt: List[int]) -> Checkout:
        best: Optional[CacheEntry] = None
        best_usable = 0
        for entry in self.entries.get(key, []):
            usable = min(common_prefix(entry.tokens, prompt), len(prompt) - 1)
            if usable <= 0:
                continue
            if usable < len(entry.tokens) and not self.ops.can_trim(entry.cache):
                continue
            if usable > best_usable:
                best, best_usable = entry, usable
        if best is None:
            self.stats.misses += 1
            return Checkout(self.ops.make(), 0, list(prompt), list(prompt))
        self.entries[key].remove(best)
        surplus = len(best.tokens) - best_usable
        if surplus:
            self.ops.trim(best.cache, surplus)
        self.stats.hits += 1
        self.stats.reused_tokens += best_usable
        return Checkout(
            best.cache, best_usable, list(prompt[best_usable:]), list(prompt)
        )

    def checkin(self, key: str, checkout: Checkout, generated: Sequence[int]) -> None:
        fed = checkout.prompt + list(generated)
        offset = self.ops.offset(checkout.cache)
        if offset is None:
            offset = len(checkout.prompt) + max(len(generated) - 1, 0)
        tokens = fed[: max(0, min(offset, len(fed)))]
        if not tokens:
            return
        size = self.ops.nbytes(checkout.cache)
        if size > self.budget_bytes:
            self.stats.dropped_oversize += 1
            return
        self.entries.setdefault(key, []).append(
            CacheEntry(
                tokens=tokens, cache=checkout.cache, nbytes=size, used=self._now()
            )
        )
        self._evict()

    def _all(self) -> List[tuple[str, CacheEntry]]:
        return [(key, entry) for key, items in self.entries.items() for entry in items]

    def total_bytes(self) -> int:
        return sum(entry.nbytes for _, entry in self._all())

    def _evict(self) -> int:
        freed = 0
        while self._all() and (
            self.total_bytes() > self.budget_bytes
            or len(self._all()) > self.max_entries
        ):
            key, oldest = min(self._all(), key=lambda pair: pair[1].used)
            self.entries[key].remove(oldest)
            freed += oldest.nbytes
            self.stats.evictions += 1
            self.stats.freed_bytes += oldest.nbytes
        return freed

    def shrink(self, keep: int) -> int:
        freed = 0
        while len(self._all()) > keep:
            key, oldest = min(self._all(), key=lambda pair: pair[1].used)
            self.entries[key].remove(oldest)
            freed += oldest.nbytes
            self.stats.evictions += 1
            self.stats.freed_bytes += oldest.nbytes
        return freed

    def clear(self, key: Optional[str] = None) -> int:
        if key is None:
            freed = self.total_bytes()
            self.entries.clear()
        else:
            freed = sum(entry.nbytes for entry in self.entries.pop(key, []))
        self.stats.freed_bytes += freed
        return freed

    def describe(self) -> Dict[str, Any]:
        return {
            "entries": len(self._all()),
            "bytes": self.total_bytes(),
            "budget_bytes": self.budget_bytes,
            "max_entries": self.max_entries,
            "hits": self.stats.hits,
            "freed_bytes": self.stats.freed_bytes,
            "misses": self.stats.misses,
            "reused_tokens": self.stats.reused_tokens,
            "evictions": self.stats.evictions,
            "dropped_oversize": self.stats.dropped_oversize,
        }


class MlxCacheOps:
    def __init__(self, model: Any) -> None:
        self.model = model

    def make(self) -> Any:
        from mlx_lm.models.cache import make_prompt_cache

        return make_prompt_cache(self.model)

    def can_trim(self, cache: Any) -> bool:
        from mlx_lm.models.cache import can_trim_prompt_cache

        return bool(can_trim_prompt_cache(cache))

    def trim(self, cache: Any, count: int) -> int:
        from mlx_lm.models.cache import trim_prompt_cache

        trimmed: Any = trim_prompt_cache(cache, count)
        return int(trimmed) if isinstance(trimmed, int) else count

    def offset(self, cache: Any) -> Optional[int]:
        for layer in cache:
            value = getattr(layer, "offset", None)
            if isinstance(value, int):
                return value
        return None

    def nbytes(self, cache: Any) -> int:
        return int(sum(int(getattr(layer, "nbytes", 0) or 0) for layer in cache))


__all__ = [
    "CacheEntry",
    "CacheOps",
    "Checkout",
    "MlxCacheOps",
    "PromptCacheStore",
    "common_prefix",
]
