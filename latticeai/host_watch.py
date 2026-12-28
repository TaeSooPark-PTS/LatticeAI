from __future__ import annotations

import os
import threading
import time
from typing import Callable, Mapping, Optional

HOST_PID_ENV = "LATTICEAI_WORKER_HOST_PID"
CHECK_SECONDS = 2.0


def _leave() -> None:
    os._exit(0)


def leave_with_the_host(
    env: Mapping[str, str],
    leave: Callable[[], None] = _leave,
    parent: Callable[[], int] = os.getppid,
    every: float = CHECK_SECONDS,
) -> Optional[threading.Thread]:
    host = env.get(HOST_PID_ENV, "").strip()
    if os.name != "posix" or not host.isdigit() or parent() != int(host):
        return None

    def watch() -> None:
        while parent() == int(host):
            time.sleep(every)
        leave()

    thread = threading.Thread(target=watch, name="host-watch", daemon=True)
    thread.start()
    return thread
