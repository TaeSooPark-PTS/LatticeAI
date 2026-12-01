from __future__ import annotations

import pytest
from fastapi import FastAPI
from fastapi.testclient import TestClient

from latticeai.api.agent_worker_seam import SEAM_ENV_VAR
from latticeai.api.worker_compute import (
    create_worker_compute_router,
    sysinfo_payload_extras,
)

USER = "worker@local"


@pytest.fixture(autouse=True)
def _seam_open(monkeypatch):
    monkeypatch.setenv(SEAM_ENV_VAR, "1")


def _client() -> TestClient:
    app = FastAPI()
    app.include_router(
        create_worker_compute_router(
            transcriber=None,
            require_user=lambda _req: USER,
            enforce_rate_limit=lambda _u, _b: None,
        )
    )
    return TestClient(app, raise_server_exceptions=False)


def test_the_worker_no_longer_embeds_or_reranks():
    client = _client()
    assert client.post("/worker/embed", json={"texts": ["x"]}).status_code == 404
    assert (
        client.post(
            "/worker/rerank", json={"query": "q", "documents": ["d"]}
        ).status_code
        == 404
    )
    router = create_worker_compute_router(
        require_user=lambda _req: USER,
        enforce_rate_limit=lambda _u, _b: None,
    )
    paths = {getattr(route, "path", "") for route in router.routes}
    assert paths == {"/worker/parse", "/worker/asr", "/worker/extract"}


def test_sysinfo_extras_report_the_python_version_only():
    extras = sysinfo_payload_extras()
    assert set(extras) == {"python_version"}
    assert extras["python_version"].count(".") == 2
    parts = extras["python_version"].split(".")
    assert all(part.isdigit() for part in parts)
