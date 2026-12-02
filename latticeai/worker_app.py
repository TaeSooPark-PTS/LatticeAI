from __future__ import annotations

import asyncio
import gc
import hmac
import importlib.util
import json
import os
from dataclasses import dataclass
from typing import Any, Dict, List, Optional

from fastapi import FastAPI, HTTPException, Request
from fastapi.responses import StreamingResponse
from pydantic import BaseModel, Field

from latticeai import __version__

WORKER_TOKEN_HEADER = "x-lattice-worker-token"
WORKER_TOKEN_ENV = "LATTICEAI_WORKER_TOKEN"


class LoadRequest(BaseModel):
    model_id: str
    path: str
    draft_path: Optional[str] = None


class UnloadRequest(BaseModel):
    model_id: str


class GenerateRequest(BaseModel):
    model_id: str
    system: str = ""
    message: str
    prefix: Optional[str] = None
    max_tokens: int = 4096
    temperature: float = 0.2
    stop: List[str] = Field(default_factory=list)
    image_path: Optional[str] = None


@dataclass
class LoadedHandle:
    loader_kind: str
    model: Any
    processor: Any
    config: Any = None
    draft_model: Any = None


def _mlx_available() -> bool:
    return importlib.util.find_spec("mlx") is not None


def _clear_mlx_cache() -> None:
    try:
        import mlx.core as mx

        if hasattr(mx, "clear_cache"):
            mx.clear_cache()
        elif hasattr(mx, "metal") and hasattr(mx.metal, "clear_cache"):
            mx.metal.clear_cache()
    except (ImportError, OSError, RuntimeError):
        pass
    gc.collect()


def _probe_mlx_memory() -> Dict[str, Any]:
    try:
        import mlx.core as mx

        active = int(mx.get_active_memory())
        cached = int(mx.get_cache_memory())
        total = int(os.sysconf("SC_PAGE_SIZE")) * int(os.sysconf("SC_PHYS_PAGES"))
    except (ImportError, OSError, RuntimeError, ValueError, AttributeError) as exc:
        return {
            "mlx_available": False,
            "gpu_mem_gb": 0.0,
            "gpu_mem_pct": 0.0,
            "total_bytes": 0,
            "detail": str(exc),
        }
    used = active + cached
    return {
        "mlx_available": True,
        "gpu_mem_gb": round(used / (1024**3), 2),
        "gpu_mem_pct": round(used / total * 100, 1) if total else 0.0,
        "total_bytes": total,
        "detail": None,
    }


class MlxRuntime:
    def __init__(self) -> None:
        self._loaded: Dict[str, LoadedHandle] = {}

    def loaded_ids(self) -> List[str]:
        return list(self._loaded.keys())

    def load(self, model_id: str, path: str, draft_path: Optional[str] = None) -> str:
        if model_id in self._loaded:
            return self._loaded[model_id].loader_kind
        handle = self._load_weights(path, draft_path)
        self._loaded[model_id] = handle
        return handle.loader_kind

    def unload(self, model_id: str) -> bool:
        removed = self._loaded.pop(model_id, None) is not None
        if removed:
            _clear_mlx_cache()
        return removed

    def unload_all(self) -> None:
        self._loaded.clear()
        _clear_mlx_cache()

    def _load_weights(self, path: str, draft_path: Optional[str]) -> LoadedHandle:
        vlm_error: Optional[Exception] = None
        try:
            from mlx_vlm import load as vlm_load
            from mlx_vlm.utils import load_config

            model, processor = vlm_load(path)
            config = load_config(path)
            return LoadedHandle("mlx_vlm", model, processor, config=config)
        except Exception as exc:
            vlm_error = exc
        try:
            from mlx_lm import load as lm_load

            model, tokenizer = lm_load(path)
            draft_model = None
            if draft_path:
                draft_model, _ = lm_load(draft_path)
            return LoadedHandle("mlx_lm", model, tokenizer, draft_model=draft_model)
        except Exception as lm_exc:
            raise RuntimeError(
                f"mlx_vlm failed ({vlm_error}); mlx_lm failed ({lm_exc})"
            ) from lm_exc

    def _build_prompt(self, handle: LoadedHandle, req: GenerateRequest) -> str:
        messages = []
        if req.system:
            messages.append({"role": "system", "content": req.system})
        messages.append({"role": "user", "content": req.message})
        if handle.loader_kind == "mlx_vlm":
            from mlx_vlm.prompt_utils import apply_chat_template

            images = [req.image_path] if req.image_path else []
            prompt = apply_chat_template(
                handle.processor, handle.config, req.message, num_images=len(images)
            )
        else:
            tokenizer = handle.processor
            if hasattr(tokenizer, "apply_chat_template"):
                prompt = tokenizer.apply_chat_template(
                    messages, tokenize=False, add_generation_prompt=True
                )
            else:
                prompt = f"{req.system}\n\n{req.message}".strip()
        if req.prefix:
            prompt = f"{prompt}{req.prefix}"
        return str(prompt)

    def generate(self, req: GenerateRequest) -> str:
        handle = self._loaded.get(req.model_id)
        if handle is None:
            raise KeyError(f"model not loaded: {req.model_id}")
        prompt = self._build_prompt(handle, req)
        if handle.loader_kind == "mlx_vlm":
            from mlx_vlm import generate as vlm_generate

            result = vlm_generate(
                handle.model,
                handle.processor,
                prompt,
                image=req.image_path,
                max_tokens=req.max_tokens,
                temp=req.temperature,
            )
            return str(getattr(result, "text", result))
        from mlx_lm import generate as lm_generate

        kwargs: Dict[str, Any] = {
            "prompt": prompt,
            "max_tokens": req.max_tokens,
        }
        if handle.draft_model is not None:
            kwargs["draft_model"] = handle.draft_model
        return str(lm_generate(handle.model, handle.processor, **kwargs))

    def stream(self, req: GenerateRequest):
        handle = self._loaded.get(req.model_id)
        if handle is None:
            raise KeyError(f"model not loaded: {req.model_id}")
        prompt = self._build_prompt(handle, req)
        if handle.loader_kind == "mlx_vlm":
            from mlx_vlm import stream_generate as vlm_stream

            for piece in vlm_stream(
                handle.model,
                handle.processor,
                prompt,
                image=req.image_path,
                max_tokens=req.max_tokens,
                temp=req.temperature,
            ):
                text = getattr(piece, "text", piece)
                if text:
                    yield str(text)
            return
        from mlx_lm import stream_generate as lm_stream

        for piece in lm_stream(
            handle.model, handle.processor, prompt=prompt, max_tokens=req.max_tokens
        ):
            text = getattr(piece, "text", piece)
            if text:
                yield str(text)


def _check_token(request: Request, expected: str) -> None:
    if not expected:
        return
    provided = request.headers.get(WORKER_TOKEN_HEADER, "")
    if not hmac.compare_digest(provided, expected):
        raise HTTPException(status_code=403, detail="invalid worker token")


def create_worker_app(
    runtime: Optional[MlxRuntime] = None, token: Optional[str] = None
) -> FastAPI:
    mlx = runtime or MlxRuntime()
    expected_token = (
        token if token is not None else os.environ.get(WORKER_TOKEN_ENV, "")
    )
    app = FastAPI(title="LatticeAI MLX Worker", version=__version__)

    @app.get("/health")
    async def health() -> Dict[str, Any]:
        return {
            "status": "ok",
            "version": __version__,
            "worker": "mlx",
            "mlx_available": _mlx_available(),
            "loaded": mlx.loaded_ids(),
        }

    @app.get("/mlx/sysinfo")
    async def mlx_sysinfo(request: Request) -> Dict[str, Any]:
        _check_token(request, expected_token)
        return await asyncio.to_thread(_probe_mlx_memory)

    @app.post("/mlx/load")
    async def mlx_load(req: LoadRequest, request: Request) -> Dict[str, Any]:
        _check_token(request, expected_token)
        try:
            loader_kind = await asyncio.to_thread(
                mlx.load, req.model_id, req.path, req.draft_path
            )
        except Exception as exc:
            raise HTTPException(status_code=503, detail=str(exc)) from exc
        return {"status": "ok", "model_id": req.model_id, "loader_kind": loader_kind}

    @app.post("/mlx/unload")
    async def mlx_unload(req: UnloadRequest, request: Request) -> Dict[str, Any]:
        _check_token(request, expected_token)
        removed = await asyncio.to_thread(mlx.unload, req.model_id)
        return {"status": "ok", "model_id": req.model_id, "unloaded": removed}

    @app.post("/mlx/generate")
    async def mlx_generate(req: GenerateRequest, request: Request) -> Dict[str, Any]:
        _check_token(request, expected_token)
        try:
            text = await asyncio.to_thread(mlx.generate, req)
        except KeyError as exc:
            raise HTTPException(status_code=404, detail=str(exc)) from exc
        except Exception as exc:
            raise HTTPException(status_code=503, detail=str(exc)) from exc
        return {"text": text, "model_id": req.model_id}

    @app.post("/mlx/stream")
    async def mlx_stream(req: GenerateRequest, request: Request) -> StreamingResponse:
        _check_token(request, expected_token)

        async def _frames():
            try:
                chunks = await asyncio.to_thread(lambda: list(mlx.stream(req)))
                for piece in chunks:
                    yield f"data: {json.dumps({'text': piece}, ensure_ascii=False)}\n\n"
            except Exception as exc:
                yield f"data: {json.dumps({'error': str(exc)}, ensure_ascii=False)}\n\n"
            yield "data: [DONE]\n\n"

        return StreamingResponse(_frames(), media_type="text/event-stream")

    return app


def main() -> None:
    import uvicorn

    host = os.environ.get("LATTICEAI_HOST", "127.0.0.1")
    port = int(os.environ.get("LATTICEAI_PORT", "4825"))
    uvicorn.run(create_worker_app(), host=host, port=port, log_level="info")


__all__ = ["MlxRuntime", "create_worker_app", "main"]


if __name__ == "__main__":
    main()
