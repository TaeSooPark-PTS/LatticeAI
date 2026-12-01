from __future__ import annotations

import os
from typing import Any, Optional

import pytest
from fastapi import FastAPI, HTTPException, Request
from fastapi.testclient import TestClient

from latticeai.api.agent_worker_seam import (
    MAX_MAX_TOKENS,
    MAX_PREFIX_CHARS,
    MAX_TEMPERATURE,
    SEAM_ENV_VAR,
    SEAM_RATE_BUCKET,
    create_agent_worker_seam_router,
)
from latticeai.core.messages import LANGUAGE_HEADER, MESSAGES

USER = "worker@local"


class FakeRouter:
    def __init__(self, text: str = "generated") -> None:
        self.text = text
        self.calls: list = []

    async def generate_as(
        self,
        model_id: Optional[str],
        *,
        message: str,
        context: Optional[str] = None,
        max_tokens: int = 4096,
        temperature: float = 0.2,
        stop: Optional[list] = None,
        prefix: Optional[str] = None,
        cite_sources: bool = True,
    ) -> str:
        self.calls.append(
            {
                "model_id": model_id,
                "message": message,
                "context": context,
                "max_tokens": max_tokens,
                "temperature": temperature,
                "stop": stop,
                "prefix": prefix,
                "cite_sources": cite_sources,
            }
        )
        return self.text


class RecordingLimiter:
    def __init__(self, *, boom: bool = False) -> None:
        self.calls: list = []
        self.boom = boom

    def __call__(self, email: str, bucket: str) -> None:
        self.calls.append((email, bucket))
        if self.boom:
            raise HTTPException(status_code=429, detail="too many")


def _client(
    *,
    model_router: Any = None,
    user: Optional[str] = USER,
    limiter: Any = None,
) -> TestClient:
    def require_user(_request: Request) -> str:
        if user is None:
            raise HTTPException(status_code=401, detail="auth required")
        return user

    app = FastAPI()
    app.include_router(
        create_agent_worker_seam_router(
            model_router=model_router if model_router is not None else FakeRouter(),
            require_user=require_user,
            enforce_rate_limit=limiter if limiter is not None else RecordingLimiter(),
        )
    )
    return TestClient(app)


@pytest.fixture
def seam_off(monkeypatch):
    monkeypatch.delenv(SEAM_ENV_VAR, raising=False)


def test_llm_generates_once_and_returns_only_the_text(seam_off):
    router = FakeRouter("hello from the model")
    response = _client(model_router=router).post(
        "/agent/llm",
        json={
            "model_id": "mlx:qwen",
            "message": "plan this",
            "context": "prior steps",
            "max_tokens": 256,
            "temperature": 0.7,
        },
    )
    assert response.status_code == 200
    assert response.json() == {"text": "hello from the model"}
    assert router.calls == [
        {
            "model_id": "mlx:qwen",
            "message": "plan this",
            "context": "prior steps",
            "max_tokens": 256,
            "temperature": 0.7,
            "stop": None,
            "prefix": None,
            "cite_sources": False,
        }
    ]


def test_llm_forwards_a_forced_prefix_and_an_omitted_one_is_none(seam_off):
    router = FakeRouter()
    client = _client(model_router=router)

    body = {"message": "m", "prefix": '{"thoughts": "'}
    assert client.post("/agent/llm", json=body).status_code == 200
    assert router.calls[-1]["prefix"] == '{"thoughts": "'

    assert client.post("/agent/llm", json={"message": "m"}).status_code == 200
    assert router.calls[-1]["prefix"] is None
    assert (
        client.post("/agent/llm", json={"message": "m", "prefix": ""}).status_code
        == 200
    )
    assert router.calls[-1]["prefix"] is None


def test_a_prefix_longer_than_the_ceiling_is_a_422(seam_off):
    client = _client()
    body = {"message": "m", "prefix": "x" * (MAX_PREFIX_CHARS + 1)}
    assert client.post("/agent/llm", json=body).status_code == 422
    ok = {"message": "m", "prefix": "x" * MAX_PREFIX_CHARS}
    assert client.post("/agent/llm", json=ok).status_code == 200


def test_llm_forwards_stop_strings_and_an_omitted_list_is_no_stop(seam_off):
    router = FakeRouter()
    client = _client(model_router=router)
    assert (
        client.post(
            "/agent/llm", json={"message": "verdict", "stop": ["\n```", "\nUser:"]}
        ).status_code
        == 200
    )
    assert router.calls[0]["stop"] == ["\n```", "\nUser:"]

    assert (
        client.post("/agent/llm", json={"message": "go", "stop": []}).status_code == 200
    )
    assert router.calls[1]["stop"] is None

    over = client.post("/agent/llm", json={"message": "go", "stop": ["x"] * 99})
    assert over.status_code == 422


def test_llm_defaults_match_generate_as_own_defaults():
    router = FakeRouter()
    response = _client(model_router=router).post("/agent/llm", json={"message": "go"})
    assert response.status_code == 200
    assert router.calls[0]["model_id"] is None
    assert router.calls[0]["context"] is None
    assert router.calls[0]["max_tokens"] == 4096
    assert router.calls[0]["temperature"] == 0.2


def test_an_empty_model_id_is_the_same_as_no_model_id():
    router = FakeRouter()
    _client(model_router=router).post(
        "/agent/llm", json={"model_id": "", "message": "go"}
    )
    assert router.calls[0]["model_id"] is None


def test_no_model_loaded_is_returned_as_text_not_dressed_up_as_an_error():
    response = _client(model_router=FakeRouter("No model.")).post(
        "/agent/llm", json={"message": "go"}
    )
    assert response.status_code == 200
    assert response.json() == {"text": "No model."}


@pytest.mark.parametrize("message", ["", "   ", "\n\t"])
def test_a_blank_message_is_a_422_in_the_readers_language(message):
    response = _client().post(
        "/agent/llm",
        json={"message": message},
        headers={LANGUAGE_HEADER: "en"},
    )
    assert response.status_code == 422
    assert response.json()["detail"] == MESSAGES["agent_seam.message_required"]["en"]


@pytest.mark.parametrize("max_tokens", [0, -1, MAX_MAX_TOKENS + 1])
def test_max_tokens_outside_the_bounds_is_a_422(max_tokens):
    response = _client().post(
        "/agent/llm",
        json={"message": "go", "max_tokens": max_tokens},
        headers={LANGUAGE_HEADER: "ko"},
    )
    assert response.status_code == 422
    assert "8192" in response.json()["detail"]


@pytest.mark.parametrize("temperature", [-0.1, MAX_TEMPERATURE + 0.1])
def test_temperature_outside_the_bounds_is_a_422(temperature):
    response = _client().post(
        "/agent/llm",
        json={"message": "go", "temperature": temperature},
        headers={LANGUAGE_HEADER: "en"},
    )
    assert response.status_code == 422
    assert response.json()["detail"] == MESSAGES["agent_seam.temperature_out_of_range"][
        "en"
    ].replace("{min}", "0.0").replace("{max}", "2.0")


def test_the_bounds_themselves_are_accepted():
    router = FakeRouter()
    response = _client(model_router=router).post(
        "/agent/llm",
        json={"message": "go", "max_tokens": MAX_MAX_TOKENS, "temperature": 0.0},
    )
    assert response.status_code == 200


def test_llm_requires_an_authenticated_user():
    response = _client(user=None).post("/agent/llm", json={"message": "go"})
    assert response.status_code == 401


def test_llm_is_charged_against_the_per_step_bucket_not_the_per_run_one():
    limiter = RecordingLimiter()
    _client(limiter=limiter).post("/agent/llm", json={"message": "go"})
    assert limiter.calls == [(USER, SEAM_RATE_BUCKET)]
    assert SEAM_RATE_BUCKET != "agent"


def test_a_rate_limited_worker_gets_the_limiters_own_answer():
    response = _client(limiter=RecordingLimiter(boom=True)).post(
        "/agent/llm", json={"message": "go"}
    )
    assert response.status_code == 429


def test_the_router_registers_only_the_llm_seam_path():
    app = FastAPI()
    app.include_router(
        create_agent_worker_seam_router(
            model_router=FakeRouter(),
            require_user=lambda _request: USER,
            enforce_rate_limit=RecordingLimiter(),
        )
    )
    paths = set(app.openapi()["paths"])
    assert {path for path in paths if path.startswith("/agent/")} == {"/agent/llm"}


def test_the_seam_variable_is_not_left_set_by_this_module():
    assert SEAM_ENV_VAR == "LATTICEAI_AGENT_TOOL_SEAM"
    assert os.environ.get(SEAM_ENV_VAR) in (None, "1", "0", "true", "yes", "")
