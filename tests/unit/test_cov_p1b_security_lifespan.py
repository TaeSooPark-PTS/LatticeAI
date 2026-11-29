from __future__ import annotations

import asyncio
from types import SimpleNamespace

from latticeai.core.security import (
    _is_secret_key,
    enforce_rate_limit,
    redact_secret_text,
    redact_secrets,
)
from latticeai.runtime.lifespan_runtime import build_lifespan_runtime


def test_redact_and_rate_limits():
    assert redact_secret_text("") == ""
    assert "REDACTED" in redact_secret_text("api_key=sk-abcdefghijklmnopqrstuv")
    assert "REDACTED" in redact_secret_text("sk-abcdefghijklmnopqrstuvwxyz1234")
    assert _is_secret_key("api_key") is True
    assert _is_secret_key("title") is False
    redacted = redact_secrets(
        {
            "api_key": "secret",
            "ok": "visible",
            "nested": ["sk-abcdefghijklmnopqrstuvwxyz1234"],
            "pair": ("token-value",),
            "num": 1,
        }
    )
    assert redacted["api_key"] == "[REDACTED_SECRET]"
    assert redacted["ok"] == "visible"
    assert redacted["num"] == 1

    enforce_rate_limit("", "chat", enabled=True)
    enforce_rate_limit("a@b.c", "chat", enabled=False)
    enforce_rate_limit("a@b.c", "chat", enabled=True)
    enforce_rate_limit("a@b.c", "chat", enabled=True)


def test_lifespan_helpers_cover_skip_and_idle_paths():
    class Router:
        def __init__(self):
            self.loaded = []
            self.unloaded = False

        async def load_model(self, model_id, draft_model_id=None):
            self.loaded.append((model_id, draft_model_id))
            return f"loaded {model_id}"

        def unload_idle_models(self, seconds):
            return ["idle-model"] if seconds else []

        def unload_all(self):
            self.unloaded = True

    router = Router()
    runtime = build_lifespan_runtime(
        app_mode="full",
        autoload_models=False,
        is_public_mode=False,
        public_model="openai:gpt",
        allow_local_models=True,
        local_model="local",
        local_draft_model="",
        model_idle_unload_seconds=0,
        model_router=router,
        local_server_processes={},
        logger=SimpleNamespace(warning=lambda *a, **k: None),
    )
    asyncio.run(runtime["autoload_default_model"]())
    asyncio.run(runtime["unload_idle_models_loop"]())

    public = build_lifespan_runtime(
        app_mode="public",
        autoload_models=True,
        is_public_mode=True,
        public_model="openai:gpt",
        allow_local_models=False,
        local_model="local",
        local_draft_model="draft",
        model_idle_unload_seconds=0,
        model_router=router,
        local_server_processes={},
        logger=SimpleNamespace(warning=lambda *a, **k: None),
    )
    asyncio.run(public["autoload_default_model"]())

    blocked = build_lifespan_runtime(
        app_mode="full",
        autoload_models=True,
        is_public_mode=False,
        public_model="",
        allow_local_models=False,
        local_model="local",
        local_draft_model="",
        model_idle_unload_seconds=0,
        model_router=router,
        local_server_processes={},
        logger=SimpleNamespace(warning=lambda *a, **k: None),
    )
    asyncio.run(blocked["autoload_default_model"]())
