from __future__ import annotations

import os
import signal
import subprocess
import sys
import threading
import time

import pytest

from latticeai.host_watch import HOST_PID_ENV, leave_with_the_host

posix_only = pytest.mark.skipif(
    os.name != "posix", reason="a parent only changes on POSIX"
)

WORKER = """
import os, time
from latticeai.host_watch import leave_with_the_host
assert leave_with_the_host(os.environ, every=0.05) is not None
print(os.getpid(), flush=True)
time.sleep(60)
"""

HOST = """
import os, subprocess, sys, time
env = dict(os.environ, LATTICEAI_WORKER_HOST_PID=str(os.getpid()))
subprocess.Popen([sys.executable, "-c", sys.argv[1]], env=env)
time.sleep(60)
"""


def _alive(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


@posix_only
def test_the_worker_leaves_when_its_host_is_killed():
    host = subprocess.Popen(
        [sys.executable, "-c", HOST, WORKER], stdout=subprocess.PIPE, text=True
    )
    assert host.stdout is not None
    worker = int(host.stdout.readline())
    try:
        assert _alive(worker)
        host.send_signal(signal.SIGKILL)
        host.wait(timeout=10)
        deadline = time.monotonic() + 10
        while _alive(worker) and time.monotonic() < deadline:
            time.sleep(0.05)
        assert not _alive(worker)
    finally:
        host.stdout.close()
        if _alive(worker):
            os.kill(worker, signal.SIGKILL)


@posix_only
def test_the_worker_stays_while_its_host_lives():
    left = threading.Event()
    parents = [7]
    thread = leave_with_the_host(
        {HOST_PID_ENV: "7"}, left.set, lambda: parents[0], every=0.01
    )
    assert thread is not None
    assert not left.wait(0.1)
    parents[0] = 1
    assert left.wait(5)


@pytest.mark.parametrize("host", ["", "someone", "8"])
def test_a_worker_started_another_way_is_not_watched(host):
    assert leave_with_the_host({HOST_PID_ENV: host}, parent=lambda: 7) is None
