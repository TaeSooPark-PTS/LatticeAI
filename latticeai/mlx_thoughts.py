from __future__ import annotations

from typing import Callable, Iterable, Iterator, Optional

THOUGHTS = {"<|channel>thought": "<channel|>", "<think>": "</think>"}


def open_thought(prompt: str) -> Optional[str]:
    ending = prompt.rstrip()
    for start, end in THOUGHTS.items():
        if ending.endswith(start):
            return end
    return None


def until_cancelled(
    pieces: Iterable[str], cancelled: Optional[Callable[[], bool]]
) -> Iterator[str]:
    for piece in pieces:
        if cancelled is not None and cancelled():
            return
        yield piece


def without_thoughts(
    pieces: Iterable[str], closing: Optional[str] = None
) -> Iterator[str]:
    source = iter(pieces)
    held = ""
    trimming = closing is not None
    for piece in source:
        held += piece
        while True:
            if closing is not None:
                _, found, rest = held.partition(closing)
                if not found:
                    held = held[-(len(closing) - 1) :]
                    break
                held, closing, trimming = rest, None, True
            held = held.lstrip() if trimming else held
            lead = held.lstrip()
            started = next(
                (start for start in THOUGHTS if lead.startswith(start)), None
            )
            if started is None:
                break
            held, closing = lead[len(started) :], THOUGHTS[started]
        if closing is None and not any(
            start.startswith(held.lstrip()) for start in THOUGHTS
        ):
            yield held
            yield from source
            return
    if closing is None and held:
        yield held
