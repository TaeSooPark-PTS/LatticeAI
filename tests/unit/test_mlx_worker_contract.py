from __future__ import annotations

import os
import threading
from pathlib import Path
from typing import Callable, Iterator, Optional

import pytest
from fastapi import HTTPException
from fastapi.testclient import TestClient

from latticeai.worker_app import (
    ALLOW_DOWNLOADS_MODELS_ENV,
    DISCOVERY_SETTINGS_FILENAME,
    WORKER_DEFAULT_PORT,
    WORKER_TOKEN_HEADER,
    GenerateRequest,
    LoadedHandle,
    MlxRuntime,
    allowed_model_roots,
    apply_stops,
    create_worker_app,
    resolve_model_path,
    worker_bind,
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


def test_mlx_worker_load_generate_stream_and_unload(tmp_path: Path) -> None:
    headers = {WORKER_TOKEN_HEADER: "secret-token"}
    model_dir = tmp_path / "models" / "qwen"
    model_dir.mkdir(parents=True)
    env = {
        "HOME": str(tmp_path / "home"),
        "LATTICEAI_MODEL_DIRS": str(tmp_path / "models"),
    }
    app = create_worker_app(runtime=FakeMlxRuntime(), token="secret-token", env=env)
    client = TestClient(app)

    loaded = client.post(
        "/mlx/load",
        headers=headers,
        json={"model_id": "qwen", "path": str(model_dir)},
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

    def _raw_pieces(self, handle, req, prompt, metrics):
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


def test_a_worker_without_a_token_fails_closed_unless_opted_out() -> None:
    closed = TestClient(create_worker_app(runtime=FakeMlxRuntime(), token="", env={}))
    refused = closed.post("/mlx/unload", json={"model_id": "m"})
    assert refused.status_code == 503
    assert "LATTICEAI_WORKER_TOKEN" in refused.json()["detail"]
    assert closed.get("/health").json()["token_required"] is True

    dev = TestClient(
        create_worker_app(
            runtime=FakeMlxRuntime(),
            token="",
            env={"LATTICEAI_WORKER_ALLOW_NO_TOKEN": "yes"},
        )
    )
    assert dev.post("/mlx/unload", json={"model_id": "m"}).status_code == 200
    assert dev.get("/health").json()["token_required"] is False


def test_the_token_comes_from_the_environment_and_a_wrong_one_is_refused() -> None:
    client = TestClient(
        create_worker_app(
            runtime=FakeMlxRuntime(), env={"LATTICEAI_WORKER_TOKEN": " env-tok "}
        )
    )
    assert (
        client.post(
            "/mlx/unload",
            headers={WORKER_TOKEN_HEADER: "env-tok"},
            json={"model_id": "m"},
        ).status_code
        == 200
    )
    assert (
        client.post(
            "/mlx/unload",
            headers={WORKER_TOKEN_HEADER: "other"},
            json={"model_id": "m"},
        ).status_code
        == 403
    )


def test_health_reports_a_loopback_access_posture() -> None:
    loopback = TestClient(
        create_worker_app(runtime=FakeMlxRuntime(), token="t", env={})
    )
    assert loopback.get("/health").json()["access"] == {
        "require_auth": False,
        "externally_reachable": False,
    }
    exposed = TestClient(
        create_worker_app(
            runtime=FakeMlxRuntime(), token="t", env={"LATTICEAI_HOST": "0.0.0.0"}
        )
    )
    assert exposed.get("/health").json()["access"]["externally_reachable"] is True


def test_model_paths_must_be_absolute_directories_inside_an_allowed_root(
    tmp_path: Path,
) -> None:
    home = tmp_path / "home"
    inside = home / ".ltcai" / "hf-models" / "repo"
    inside.mkdir(parents=True)
    outside = tmp_path / "elsewhere"
    outside.mkdir()
    (outside / "file.txt").write_text("x")
    roots = allowed_model_roots({"HOME": str(home)})
    assert resolve_model_path(None, roots) is None
    assert resolve_model_path(str(inside), roots) == os.path.realpath(inside)
    for bad, status in [
        ("mlx-community/some-repo", 400),
        ("  ", 400),
        (str(outside / "file.txt"), 400),
        (str(outside), 403),
        (str(inside / ".." / ".." / ".." / ".." / "elsewhere"), 403),
    ]:
        with pytest.raises(HTTPException) as caught:
            resolve_model_path(bad, roots)
        assert caught.value.status_code == status, bad
    link = home / ".ltcai" / "escape"
    link.symlink_to(outside)
    with pytest.raises(HTTPException) as caught:
        resolve_model_path(str(link), roots)
    assert caught.value.status_code == 403
    extended = allowed_model_roots(
        {
            "HOME": str(home),
            "LATTICEAI_MODEL_DIRS": f"{outside}{os.pathsep}{outside}{os.pathsep}",
        }
    )
    assert extended.count(os.path.realpath(outside)) == 1
    assert resolve_model_path(str(outside), extended) == os.path.realpath(outside)


def test_load_refuses_a_path_outside_the_roots(tmp_path: Path) -> None:
    client = TestClient(
        create_worker_app(
            runtime=FakeMlxRuntime(), token="t", env={"HOME": str(tmp_path)}
        )
    )
    refused = client.post(
        "/mlx/load",
        headers={WORKER_TOKEN_HEADER: "t"},
        json={"model_id": "m", "path": str(tmp_path)},
    )
    assert refused.status_code == 403
    assert "LATTICEAI_MODEL_DIRS" in refused.json()["detail"]


def test_the_worker_port_is_separate_from_the_host_port() -> None:
    assert WORKER_DEFAULT_PORT != 4825
    assert worker_bind({}) == ("127.0.0.1", WORKER_DEFAULT_PORT)
    assert worker_bind({"LATTICEAI_PORT": "4825"}) == ("127.0.0.1", WORKER_DEFAULT_PORT)
    assert worker_bind({"LATTICEAI_WORKER_PORT": "4899", "LATTICEAI_HOST": " "}) == (
        "127.0.0.1",
        4899,
    )
    assert worker_bind({"LATTICEAI_WORKER_PORT": "99999"})[1] == WORKER_DEFAULT_PORT


class ThreadRecordingRuntime(FakeMlxRuntime):
    def __init__(self) -> None:
        super().__init__()
        self.threads: list[tuple[str, int]] = []

    def _here(self, work: str) -> None:
        self.threads.append((work, threading.get_ident()))

    def load(self, model_id: str, path: str, draft_path: Optional[str] = None) -> str:
        self._here("load")
        return super().load(model_id, path, draft_path)

    def unload(self, model_id: str) -> bool:
        self._here("unload")
        return super().unload(model_id)

    def generate(self, req: GenerateRequest, metrics: Optional[dict] = None) -> str:
        self._here("generate")
        return super().generate(req, metrics)

    def stream(
        self,
        req: GenerateRequest,
        cancelled: Optional[Callable[[], bool]] = None,
        metrics: Optional[dict] = None,
    ) -> Iterator[str]:
        self._here("stream")
        yield from super().stream(req, cancelled, metrics)


def test_one_thread_does_all_the_work_on_models(tmp_path: Path) -> None:
    runtime = ThreadRecordingRuntime()
    env = {"HOME": str(tmp_path), "LATTICEAI_MODEL_DIRS": str(tmp_path)}
    app = create_worker_app(runtime=runtime, token="t", env=env)
    headers = {"x-lattice-worker-token": "t"}
    question = {"model_id": "m", "message": "hi"}
    with TestClient(app, headers=headers) as client:
        for _ in range(3):
            loaded = client.post(
                "/mlx/load", json={"model_id": "m", "path": str(tmp_path)}
            )
            assert loaded.status_code == 200, loaded.text
            assert client.post("/mlx/stream", json=question).status_code == 200
            assert client.post("/mlx/generate", json=question).status_code == 200
            assert client.get("/mlx/sysinfo").status_code == 200
            assert client.post("/mlx/unload", json={"model_id": "m"}).status_code == 200
    assert len(runtime.threads) == 12
    assert len({thread for _, thread in runtime.threads}) == 1


def test_concurrent_loads_keep_memory_limits_with_their_model(tmp_path: Path) -> None:
    from concurrent.futures import ThreadPoolExecutor
    from time import sleep

    events = []

    class RecordingRuntime(FakeMlxRuntime):
        def apply_memory_plan(self, limits):
            events.append(("plan", limits["memory_limit_bytes"]))
            sleep(0.04)
            return limits

        def load(self, model_id, path, draft_path=None):
            events.append(("load", int(model_id)))
            return super().load(model_id, path, draft_path)

        def describe(self, model_id):
            events.append(("describe", int(model_id)))
            return {}

    env = {"HOME": str(tmp_path), "LATTICEAI_MODEL_DIRS": str(tmp_path)}
    app = create_worker_app(runtime=RecordingRuntime(), token="t", env=env)
    barrier = threading.Barrier(2)
    with TestClient(app, headers={"x-lattice-worker-token": "t"}) as client:

        def load(limit):
            barrier.wait(timeout=5)
            payload = {
                "model_id": str(limit),
                "memory_limit_bytes": limit,
                "path": str(tmp_path),
            }
            result = client.post("/mlx/load", json=payload)
            assert result.status_code == 200
            assert result.json()["memory"]["memory_limit_bytes"] == limit

        with ThreadPoolExecutor(max_workers=2) as pool:
            list(pool.map(load, [1024, 2048]))
    assert len(events) == 6
    for start in (0, 3):
        limit = events[start][1]
        assert events[start : start + 3] == [
            (action, limit) for action in ("plan", "load", "describe")
        ]


def test_worker_exposes_distinct_error_statuses_and_stream_error_types(
    tmp_path: Path,
) -> None:
    import asyncio
    import json

    class FailingRuntime(FakeMlxRuntime):
        def __init__(self) -> None:
            super().__init__()
            self.load_exc: Optional[BaseException] = None
            self.gen_exc: Optional[BaseException] = None
            self.stream_exc: Optional[BaseException] = None

        def load(
            self, model_id: str, path: str, draft_path: Optional[str] = None
        ) -> str:
            if self.load_exc is not None:
                raise self.load_exc
            return super().load(model_id, path, draft_path)

        def generate(self, req: GenerateRequest, metrics: Optional[dict] = None) -> str:
            if self.gen_exc is not None:
                raise self.gen_exc
            return super().generate(req, metrics)

        def stream(
            self,
            req: GenerateRequest,
            cancelled: Optional[Callable[[], bool]] = None,
            metrics: Optional[dict] = None,
        ) -> Iterator[str]:
            if self.stream_exc is not None:
                raise self.stream_exc
            yield from super().stream(req, cancelled, metrics)

    runtime = FailingRuntime()
    env = {"HOME": str(tmp_path), "LATTICEAI_MODEL_DIRS": str(tmp_path)}
    app = create_worker_app(runtime=runtime, token="t", env=env)
    headers = {WORKER_TOKEN_HEADER: "t"}

    with TestClient(app, headers=headers) as client:
        for exc, status in [
            (ValueError("bad cfg"), 400),
            (TimeoutError("load timed out"), 504),
            (asyncio.CancelledError(), 499),
            (MemoryError("gpu oom"), 503),
            (RuntimeError("metal crash"), 503),
        ]:
            runtime.load_exc = exc
            res = client.post(
                "/mlx/load", json={"model_id": "m", "path": str(tmp_path)}
            )
            assert res.status_code == status, (exc, res.status_code, res.text)

        for exc, status in [
            (KeyError("missing"), 404),
            (ValueError("bad prompt"), 400),
            (TimeoutError("gen timed out"), 504),
            (asyncio.CancelledError(), 499),
            (MemoryError("oom"), 503),
        ]:
            runtime.gen_exc = exc
            res = client.post("/mlx/generate", json={"model_id": "m", "message": "hi"})
            assert res.status_code == status, (exc, res.status_code, res.text)

        for exc, expected_type in [
            (TimeoutError("stream timeout"), "timeout"),
            (ValueError("bad input"), "invalid_request"),
            (MemoryError("oom"), "out_of_memory"),
            (RuntimeError("metal fault"), "RuntimeError"),
        ]:
            runtime.stream_exc = exc
            res = client.post("/mlx/stream", json={"model_id": "m", "message": "hi"})
            assert res.status_code == 200
            frames = [
                json.loads(line[6:])
                for line in res.text.splitlines()
                if line.startswith("data: ") and line != "data: [DONE]"
            ]
            err_frame = next(f for f in frames if "error" in f)
            assert err_frame["error_type"] == expected_type


def test_load_weights_records_loader_exception_type() -> None:
    class FallbackRuntime(MlxRuntime):
        def _load_with(self, loader: str, path: str, draft_path: Optional[str]):
            if loader == "mlx_vlm":
                raise ImportError("no mlx_vlm")
            return LoadedHandle("mlx_lm", None, None)

    runtime = FallbackRuntime()
    handle = runtime._load_weights("/tmp/nonexistent", None)
    assert handle.loader_kind == "mlx_lm"
    assert "ImportError: no mlx_vlm" in handle.loader_reason


def test_external_model_roots_allow_lmstudio_and_read_only_custom_dirs(
    tmp_path: Path,
) -> None:
    home = tmp_path / "home"
    lmstudio_primary = home / ".lmstudio" / "models" / "qwen-4bit"
    lmstudio_cache = home / ".cache" / "lm-studio" / "models" / "llama-4bit"
    custom_ro = tmp_path / "external_ro" / "gemma"
    outside = tmp_path / "outside"
    for folder in (lmstudio_primary, lmstudio_cache, custom_ro, outside):
        folder.mkdir(parents=True)
    os.chmod(custom_ro, 0o555)
    try:
        env = {
            "HOME": str(home),
            "LATTICEAI_MODEL_DIRS": f"{custom_ro.parent}{os.pathsep}/{os.pathsep}relative/dir",
        }
        roots = allowed_model_roots(env)
        assert os.path.realpath("/") not in roots
        assert resolve_model_path(str(lmstudio_primary), roots) == os.path.realpath(
            lmstudio_primary
        )
        assert resolve_model_path(str(lmstudio_cache), roots) == os.path.realpath(
            lmstudio_cache
        )
        assert resolve_model_path(str(custom_ro), roots) == os.path.realpath(custom_ro)

        client = TestClient(
            create_worker_app(runtime=FakeMlxRuntime(), token="t", env=env)
        )
        headers = {WORKER_TOKEN_HEADER: "t"}
        ok_custom = client.post(
            "/mlx/load",
            headers=headers,
            json={"model_id": "gemma", "path": str(custom_ro)},
        )
        assert ok_custom.status_code == 200
        ok_lmstudio = client.post(
            "/mlx/load",
            headers=headers,
            json={"model_id": "qwen", "path": str(lmstudio_primary)},
        )
        assert ok_lmstudio.status_code == 200

        refused_outside = client.post(
            "/mlx/load",
            headers=headers,
            json={"model_id": "bad", "path": str(outside)},
        )
        assert refused_outside.status_code == 403

        escape = lmstudio_primary / "escape_link"
        escape.symlink_to(outside)
        refused_symlink = client.post(
            "/mlx/load",
            headers=headers,
            json={"model_id": "esc", "path": str(escape)},
        )
        assert refused_symlink.status_code == 403

        traversal = str(lmstudio_primary / ".." / ".." / ".." / ".." / "outside")
        refused_traversal = client.post(
            "/mlx/load",
            headers=headers,
            json={"model_id": "trav", "path": traversal},
        )
        assert refused_traversal.status_code == 403
    finally:
        os.chmod(custom_ro, 0o755)


def test_downloads_root_is_rejected_unless_explicitly_opted_in(tmp_path: Path) -> None:
    import json

    home = tmp_path / "home"
    ltcai = home / ".ltcai"
    downloads_model = home / "Downloads" / "mlx-qwen"
    custom_from_settings = tmp_path / "ui_added" / "phi"
    outside = tmp_path / "elsewhere"
    for folder in (ltcai, downloads_model, custom_from_settings, outside):
        folder.mkdir(parents=True)

    env_default = {"HOME": str(home)}
    client = TestClient(
        create_worker_app(runtime=FakeMlxRuntime(), token="t", env=env_default)
    )
    headers = {WORKER_TOKEN_HEADER: "t"}

    assert (
        client.post(
            "/mlx/load",
            headers=headers,
            json={"model_id": "dl", "path": str(downloads_model)},
        ).status_code
        == 403
    )

    client_env_false = TestClient(
        create_worker_app(
            runtime=FakeMlxRuntime(),
            token="t",
            env={"HOME": str(home), ALLOW_DOWNLOADS_MODELS_ENV: "false"},
        )
    )
    assert (
        client_env_false.post(
            "/mlx/load",
            headers=headers,
            json={"model_id": "dl", "path": str(downloads_model)},
        ).status_code
        == 403
    )

    settings_file = ltcai / DISCOVERY_SETTINGS_FILENAME
    settings_file.write_text("{not valid json", encoding="utf-8")
    assert (
        client.post(
            "/mlx/load",
            headers=headers,
            json={"model_id": "dl", "path": str(downloads_model)},
        ).status_code
        == 403
    )

    settings_file.write_text(
        json.dumps(
            {
                "custom_dirs": [
                    str(custom_from_settings.parent),
                    "/",
                    "relative/bad",
                    str(custom_from_settings.parent / ".." / "elsewhere"),
                ],
                "include_downloads": True,
            }
        ),
        encoding="utf-8",
    )
    assert (
        client.post(
            "/mlx/load",
            headers=headers,
            json={"model_id": "dl", "path": str(downloads_model)},
        ).status_code
        == 200
    )
    assert (
        client.post(
            "/mlx/load",
            headers=headers,
            json={"model_id": "phi", "path": str(custom_from_settings)},
        ).status_code
        == 200
    )
    assert (
        client.post(
            "/mlx/load",
            headers=headers,
            json={"model_id": "out", "path": str(outside)},
        ).status_code
        == 403
    )

    dl_escape = home / "Downloads" / "escape"
    dl_escape.symlink_to(outside)
    assert (
        client.post(
            "/mlx/load",
            headers=headers,
            json={"model_id": "esc", "path": str(dl_escape)},
        ).status_code
        == 403
    )

    settings_file.unlink()
    client_env_opted_in = TestClient(
        create_worker_app(
            runtime=FakeMlxRuntime(),
            token="t",
            env={"HOME": str(home), ALLOW_DOWNLOADS_MODELS_ENV: "1"},
        )
    )
    assert (
        client_env_opted_in.post(
            "/mlx/load",
            headers=headers,
            json={"model_id": "dl", "path": str(downloads_model)},
        ).status_code
        == 200
    )
