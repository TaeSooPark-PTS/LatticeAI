from __future__ import annotations

from typing import Callable, Iterator, Optional

from fastapi.testclient import TestClient

from latticeai.worker_app import (
    WORKER_TOKEN_HEADER,
    GenerateRequest,
    LoadedHandle,
    MlxRuntime,
    apply_stops,
    create_worker_app,
)


class FakeMlxRuntime(MlxRuntime):
    def __init__(self) -> None:
        super().__init__()
        self.models: dict[str, str] = {}

    def loaded_ids(self) -> list[str]:
        return list(self.models.keys())

    def load(self, model_id: str, path: str, draft_path: Optional[str] = None) -> str:
        self.models[model_id] = path
        return "mlx_lm" if draft_path else "mlx_vlm"

    def unload(self, model_id: str) -> bool:
        return self.models.pop(model_id, None) is not None

    def generate(self, req: GenerateRequest, metrics: Optional[dict] = None) -> str:
        if req.model_id not in self.models:
            raise KeyError(f"model not loaded: {req.model_id}")
        if metrics is not None:
            metrics["prompt_tokens"] = 3
        return f"{req.system}|{req.message}"

    def stream(
        self,
        req: GenerateRequest,
        cancelled: Optional[Callable[[], bool]] = None,
        metrics: Optional[dict] = None,
    ) -> Iterator[str]:
        if req.model_id not in self.models:
            raise KeyError(f"model not loaded: {req.model_id}")
        if metrics is not None:
            metrics["cached_tokens"] = 2
        yield "hel"
        yield "lo"


def test_mlx_worker_health_and_token_gate() -> None:
    app = create_worker_app(runtime=FakeMlxRuntime(), token="secret-token")
    client = TestClient(app)

    health = client.get("/health")
    assert health.status_code == 200
    body = health.json()
    assert body["status"] == "ok"
    assert body["worker"] == "mlx"
    assert body["loaded"] == []

    denied = client.post("/mlx/load", json={"model_id": "m1", "path": "/tmp/m1"})
    assert denied.status_code == 403


def test_mlx_worker_load_generate_stream_and_unload() -> None:
    headers = {WORKER_TOKEN_HEADER: "secret-token"}
    app = create_worker_app(runtime=FakeMlxRuntime(), token="secret-token")
    client = TestClient(app)

    loaded = client.post(
        "/mlx/load",
        headers=headers,
        json={"model_id": "qwen", "path": "/models/qwen"},
    )
    assert loaded.status_code == 200
    assert loaded.json()["loader_kind"] == "mlx_vlm"

    generated = client.post(
        "/mlx/generate",
        headers=headers,
        json={"model_id": "qwen", "system": "sys", "message": "hi"},
    )
    assert generated.status_code == 200
    assert generated.json()["text"] == "sys|hi"
    assert generated.json()["metrics"] == {"prompt_tokens": 3}

    streamed = client.post(
        "/mlx/stream",
        headers=headers,
        json={"model_id": "qwen", "system": "sys", "message": "hi"},
    )
    assert streamed.status_code == 200
    assert '"text": "hel"' in streamed.text
    assert '"text": "lo"' in streamed.text
    assert '"metrics": {"cached_tokens": 2}' in streamed.text
    assert streamed.text.index('"metrics"') < streamed.text.index("data: [DONE]")

    unloaded = client.post("/mlx/unload", headers=headers, json={"model_id": "qwen"})
    assert unloaded.status_code == 200
    assert unloaded.json()["unloaded"] is True

    missing = client.post(
        "/mlx/generate",
        headers=headers,
        json={"model_id": "qwen", "system": "sys", "message": "hi"},
    )
    assert missing.status_code == 404


def test_mlx_worker_sysinfo() -> None:
    headers = {WORKER_TOKEN_HEADER: "secret-token"}
    app = create_worker_app(runtime=FakeMlxRuntime(), token="secret-token")
    client = TestClient(app)

    info = client.get("/mlx/sysinfo", headers=headers)
    assert info.status_code == 200
    payload = info.json()
    assert "mlx_available" in payload
    assert "gpu_mem_gb" in payload
    assert payload["prompt_cache"] == {}
    assert payload["memory_relief"] == []
    assert client.post("/mlx/pressure", headers=headers, json={}).status_code == 404


def test_stop_sequences_cut_across_piece_boundaries() -> None:
    assert "".join(apply_stops(["Hel", "lo</s", ">tail"], ["</s>"])) == "Hello"
    assert "".join(apply_stops(["abc"], [])) == "abc"
    assert "".join(apply_stops(["ab", "cd"], ["zz"])) == "abcd"
    assert list(apply_stops(["STOP"], ["STOP"])) == []


class RecordingRuntime(MlxRuntime):
    def __init__(self) -> None:
        super().__init__()
        self.prompts: list[object] = []

    def _raw_pieces(self, handle, req, metrics):
        self.prompts.append(self._messages(req))
        metrics["seen"] = True
        yield "one "
        yield "two<end> three"


def test_runtime_generate_applies_stops_and_keeps_the_system_prompt() -> None:
    runtime = RecordingRuntime()
    runtime._loaded["m"] = LoadedHandle("mlx_lm", None, None)
    text = runtime.generate(
        GenerateRequest(model_id="m", system="be brief", message="hi", stop=["<end>"])
    )
    assert text == "one two"
    assert runtime.prompts[0] == [
        {"role": "system", "content": "be brief"},
        {"role": "user", "content": "hi"},
    ]
    assert not runtime.metal.locked()
