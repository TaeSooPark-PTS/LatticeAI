from __future__ import annotations

import json
from typing import Optional

import pytest
from fastapi import FastAPI
from fastapi.testclient import TestClient

from lattice_brain.graph._kg_common import extraction
from lattice_brain.graph.runtime import llm_router_scope
from latticeai.api.agent_worker_seam import SEAM_ENV_VAR
from latticeai.api.worker_compute import (
    EXTRACT_KINDS,
    EXTRACT_LIMITS,
    create_worker_compute_router,
)
from latticeai.core.embedding_providers import resolve_embedder
from latticeai.core.messages import MESSAGES


class Model:
    def __init__(
        self, model_id: Optional[str] = "test-model", malformed: bool = False
    ) -> None:
        self.current_model_id = model_id
        self.malformed = malformed
        self.prompts: list[str] = []

    async def generate(self, prompt: str, **kwargs) -> str:
        self.prompts.append(prompt)
        if self.malformed:
            return "{}"
        if "Concepts already identified" not in prompt:
            return json.dumps([{"concept": "Atlas"}, {"concept": "Graph RAG"}])
        return json.dumps(
            [
                {
                    "subject": "Atlas",
                    "relation": "uses",
                    "object": "Graph RAG",
                    "evidence": "Atlas uses Graph RAG.",
                    "confidence": 0.8,
                }
            ]
        )


@pytest.fixture(autouse=True)
def _open_seam(monkeypatch):
    monkeypatch.setenv(SEAM_ENV_VAR, "1")
    monkeypatch.setattr(extraction, "ENABLE_LLM_EXTRACTION", True)


def _client() -> TestClient:
    app = FastAPI()
    app.include_router(
        create_worker_compute_router(
            embedder=resolve_embedder(""),
            transcriber=None,
            require_user=lambda request: "worker@local",
            enforce_rate_limit=lambda user, bucket: None,
        )
    )
    return TestClient(app, raise_server_exceptions=False)


@pytest.mark.parametrize("kind", [None, " MESSAGE ", "document"])
def test_extract_returns_the_structures_ingestion_consumes(kind):
    model = Model()
    text = "Atlas uses Graph RAG.\nTODO: verify the relationship."
    payload = {"text": text}
    if kind is not None:
        payload["kind"] = kind
    with llm_router_scope(model):
        response = _client().post("/worker/extract", json=payload)
    assert response.status_code == 200, response.text
    body = response.json()
    assert body["concepts"] == [
        {"text": "Atlas", "node_type": "Concept"},
        {"text": "Graph RAG", "node_type": "Concept"},
    ]
    assert body["triples"] == [
        {
            "subject": "Atlas",
            "object": "Graph RAG",
            "relation": "uses",
            "weight": 0.8,
            "context": "Atlas uses Graph RAG.",
            "evidence": "verb",
            "confidence": 0.8,
        }
    ]
    assert body["semantic"][0]["item_type"] == "Task"
    assert f"up to {15 if kind == 'document' else 12} concepts" in model.prompts[0]
    assert len(model.prompts) == 2


@pytest.mark.parametrize(
    "enabled, model_id, malformed",
    [
        (False, "test-model", False),
        (True, None, False),
        (True, "test-model", True),
    ],
)
def test_extract_returns_503_when_model_extraction_is_unavailable(
    monkeypatch, enabled, model_id, malformed
):
    monkeypatch.setattr(extraction, "ENABLE_LLM_EXTRACTION", enabled)
    with llm_router_scope(Model(model_id, malformed)):
        response = _client().post(
            "/worker/extract", json={"text": "Atlas uses Graph RAG."}
        )
    assert response.status_code == 503, response.text
    assert (
        response.json()["detail"]
        == MESSAGES["worker_compute.extract_llm_unavailable"]["ko"]
    )


def test_extract_rejects_an_unknown_kind():
    response = _client().post("/worker/extract", json={"text": "x", "kind": "query"})
    assert response.status_code == 422
    assert response.json()["detail"] == MESSAGES["worker_compute.extract_kind_invalid"][
        "ko"
    ].format(kind="query", allowed=", ".join(EXTRACT_KINDS))


def test_extract_kinds_are_the_two_ingest_doors():
    assert EXTRACT_KINDS == ("message", "document")
    assert EXTRACT_LIMITS == {"message": 12, "document": 15}
