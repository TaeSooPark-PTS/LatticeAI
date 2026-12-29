from __future__ import annotations

import asyncio
import threading
from concurrent.futures import Executor
from concurrent.futures import TimeoutError as FutureTimeout
from time import monotonic
from typing import AsyncIterator, Callable, Iterator, Optional


async def bounded_stream(
    source: Callable[[Callable[[], bool]], Iterator[str]],
    capacity: int = 16,
    stall_seconds: float = 30.0,
    executor: Optional[Executor] = None,
) -> AsyncIterator[str]:
    if capacity < 1 or stall_seconds <= 0:
        raise ValueError("stream bounds must be positive")
    loop = asyncio.get_running_loop()
    queue: asyncio.Queue[str] = asyncio.Queue(maxsize=capacity)
    stop = threading.Event()

    def produce() -> None:
        pieces = source(stop.is_set)
        try:
            for piece in pieces:
                if stop.is_set():
                    return
                pending = asyncio.run_coroutine_threadsafe(queue.put(piece), loop)
                deadline = monotonic() + stall_seconds
                while not stop.is_set():
                    try:
                        pending.result(timeout=0.025)
                        break
                    except FutureTimeout:
                        if monotonic() >= deadline and pending.cancel():
                            raise TimeoutError("MLX stream consumer stalled") from None
                else:
                    pending.cancel()
                    return
        finally:
            close = getattr(pieces, "close", None)
            if close is not None:
                close()

    producer = loop.run_in_executor(executor, produce)
    receive = None
    try:
        while not producer.done() or not queue.empty():
            receive = asyncio.create_task(queue.get())
            await asyncio.wait((receive, producer), return_when=asyncio.FIRST_COMPLETED)
            if not receive.done() and queue.empty():
                receive.cancel()
                break
            yield await receive
        await producer
    finally:
        stop.set()
        if receive is not None:
            receive.cancel()
        await asyncio.gather(producer, return_exceptions=True)
