from __future__ import annotations

import asyncio
import gc
import hmac
import importlib
import importlib.util
import json
import os
import threading
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Dict, Iterable, Iterator, List, Mapping, Optional

from fastapi import FastAPI, HTTPException, Request
from fastapi.responses import StreamingResponse
from pydantic import BaseModel, Field

from latticeai import __version__
from latticeai.host_watch import leave_with_the_host
from latticeai.mlx_options import (
    MemoryPlan,
    lm_sampling_kwargs,
    memory_pressure,
    physical_memory,
    prompt_cache_budget,
    seed_generator,
    select_loader,
    vlm_sampling_kwargs,
)
from latticeai.mlx_prefix_cache import VlmPrefixCaches
from latticeai.mlx_prompt_cache import MlxCacheOps, PromptCacheStore
from latticeai.mlx_stream import bounded_stream
from latticeai.mlx_thoughts import open_thought, until_cancelled, without_thoughts

WORKER_TOKEN_HEADER = "x-lattice-worker-token"
WORKER_TOKEN_ENV = "LATTICEAI_WORKER_TOKEN"
WORKER_INSECURE_ENV = "LATTICEAI_WORKER_ALLOW_NO_TOKEN"
WORKER_PORT_ENV = "LATTICEAI_WORKER_PORT"
WORKER_DEFAULT_PORT = 4826
MODEL_DIRS_ENV = "LATTICEAI_MODEL_DIRS"
ALLOW_DOWNLOADS_MODELS_ENV = "LATTICEAI_ALLOW_DOWNLOADS_MODELS"
DISCOVERY_SETTINGS_FILENAME = "local_model_discovery.json"
LMSTUDIO_MODEL_SUBPATHS = (
    (".lmstudio", "models"),
    (".cache", "lm-studio", "models"),
)
_TRUTHY = {"1", "true", "yes", "on"}
_LOOPBACK_HOSTS = {"127.0.0.1", "localhost", "::1"}


class LoadRequest(BaseModel):
    model_id: str
    path: str
    draft_path: Optional[str] = None
    wired_limit_bytes: Optional[int] = Field(default=None, gt=0)
    memory_limit_bytes: Optional[int] = Field(default=None, gt=0)
    cache_limit_bytes: Optional[int] = Field(default=None, gt=0)


class UnloadRequest(BaseModel):
    model_id: str


class GenerateRequest(BaseModel):
    model_id: str
    system: str = ""
    message: str = ""
    messages: Optional[List[Dict[str, str]]] = None
    prefix: Optional[str] = None
    max_tokens: int = 4096
    temperature: float = 0.2
    stop: List[str] = Field(default_factory=list)
    image_path: Optional[str] = None
    top_p: Optional[float] = Field(default=None, gt=0.0, le=1.0)
    top_k: Optional[int] = Field(default=None, ge=0)
    min_p: Optional[float] = Field(default=None, ge=0.0, lt=1.0)
    repetition_penalty: Optional[float] = Field(default=None, gt=0.0)
    repetition_context_size: Optional[int] = Field(default=None, gt=0)
    presence_penalty: Optional[float] = None
    frequency_penalty: Optional[float] = None
    seed: Optional[int] = Field(default=None, ge=0)
    prompt_cache: bool = True
    cache_scope: str = ""


@dataclass
class LoadedHandle:
    loader_kind: str
    model: Any
    processor: Any
    config: Any = None
    draft_model: Any = None
    loader_reason: str = ""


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
        "active_bytes": active,
        "cache_bytes": cached,
        "peak_bytes": int(mx.get_peak_memory())
        if hasattr(mx, "get_peak_memory")
        else None,
        "detail": None,
    }


def _encode(tokenizer: Any, prompt: str) -> List[int]:
    bos = getattr(tokenizer, "bos_token", None)
    add_special = bos is None or not prompt.startswith(bos)
    return [
        int(token) for token in tokenizer.encode(prompt, add_special_tokens=add_special)
    ]


def _response_metrics(last: Any) -> Dict[str, Any]:
    if last is None:
        return {}
    peak = getattr(last, "peak_memory", None)
    return {
        "prompt_tps": getattr(last, "prompt_tps", None),
        "generation_tokens": getattr(last, "generation_tokens", None),
        "generation_tps": getattr(last, "generation_tps", None),
        "peak_memory_gb": float(peak) if isinstance(peak, (int, float)) else None,
        "finish_reason": getattr(last, "finish_reason", None),
    }


def _vlm_step() -> Any:
    try:
        return getattr(
            importlib.import_module("mlx_vlm.generate"), "generate_step", None
        )
    except ImportError:
        return None


_LOADER_ERRORS = (
    ImportError,
    OSError,
    RuntimeError,
    ValueError,
    TypeError,
    KeyError,
    AttributeError,
    LookupError,
)


def _http_error_for(exc: BaseException) -> HTTPException:
    if isinstance(exc, asyncio.CancelledError):
        return HTTPException(status_code=499, detail="request cancelled")
    if isinstance(exc, TimeoutError):
        return HTTPException(
            status_code=504, detail=f"timeout: {exc or 'request timed out'}"
        )
    if isinstance(exc, (KeyError, FileNotFoundError)):
        return HTTPException(status_code=404, detail=str(exc))
    if isinstance(exc, (ValueError, TypeError)):
        return HTTPException(status_code=400, detail=str(exc))
    if isinstance(exc, MemoryError):
        return HTTPException(status_code=503, detail=f"out of memory: {exc}")
    return HTTPException(status_code=503, detail=f"{type(exc).__name__}: {exc}")


def _sse_error_payload(exc: BaseException) -> Dict[str, Any]:
    if isinstance(exc, asyncio.CancelledError):
        return {
            "error": "request cancelled",
            "error_type": "cancelled",
            "cancelled": True,
        }
    if isinstance(exc, TimeoutError):
        return {
            "error": str(exc) or "request timed out",
            "error_type": "timeout",
            "timeout": True,
        }
    if isinstance(exc, (KeyError, FileNotFoundError)):
        return {"error": str(exc), "error_type": "not_found"}
    if isinstance(exc, (ValueError, TypeError)):
        return {"error": str(exc), "error_type": "invalid_request"}
    if isinstance(exc, MemoryError):
        return {"error": str(exc) or "out of memory", "error_type": "out_of_memory"}
    return {"error": str(exc), "error_type": type(exc).__name__}


class MlxRuntime:
    def __init__(
        self,
        env: Optional[Mapping[str, str]] = None,
        pressure: Callable[[], Optional[str]] = memory_pressure,
    ) -> None:
        self._pressure = pressure
        self.relief: List[Dict[str, Any]] = []
        self._loaded: Dict[str, LoadedHandle] = {}
        self.metal = threading.Lock()
        self._env: Dict[str, str] = dict(os.environ if env is None else env)
        self._cache_owner: Optional[tuple[str, str]] = None
        self._caches: Dict[str, PromptCacheStore] = {}
        self._budget = prompt_cache_budget(self._env, physical_memory())
        self._prefixes = VlmPrefixCaches(self._budget)
        self.memory: Dict[str, Any] = {}

    def loaded_ids(self) -> List[str]:
        return list(self._loaded.keys())

    def describe(self, model_id: str) -> Dict[str, Any]:
        handle = self._loaded.get(model_id)
        if handle is None:
            return {}
        return {"loader_reason": handle.loader_reason}

    def load(self, model_id: str, path: str, draft_path: Optional[str] = None) -> str:
        with self.metal:
            if model_id in self._loaded:
                return self._loaded[model_id].loader_kind
            handle = self._load_weights(path, draft_path)
            self._loaded[model_id] = handle
            return handle.loader_kind

    def apply_memory_plan(
        self, requested: Mapping[str, Optional[int]]
    ) -> Dict[str, Any]:
        plan = MemoryPlan.resolve(requested, self._env)
        try:
            import mlx.core as mx
        except ImportError:
            return {}
        with self.metal:
            try:
                self.memory = plan.apply(mx)
            except (ValueError, RuntimeError) as exc:
                self.memory = {"error": str(exc)}
            return dict(self.memory)

    def unload(self, model_id: str) -> bool:
        with self.metal:
            removed = self._loaded.pop(model_id, None) is not None
            self._caches.pop(model_id, None)
            self._prefixes.drop(model_id)
            if removed:
                _clear_mlx_cache()
            return removed

    def _relieve(self, level: str) -> Dict[str, Any]:
        freed = 0
        for store in self._caches.values():
            freed += store.clear() if level == "critical" else store.shrink(1)
        cleared = self._prefixes.clear()
        _clear_mlx_cache()
        outcome = {
            "level": level,
            "freed_prompt_cache_bytes": freed,
            "cleared_prefix_caches": cleared,
        }
        self.relief = (self.relief + [outcome])[-8:]
        return outcome

    def _relieve_if_pressured(self) -> Optional[Dict[str, Any]]:
        level = self._pressure()
        if level not in ("warning", "critical"):
            return None
        return self._relieve("critical" if level == "critical" else "moderate")

    def cache_stats(self) -> Dict[str, Any]:
        stats: Dict[str, Any] = {
            model: store.describe() for model, store in self._caches.items()
        }
        for model, snapshot in self._prefixes.describe().items():
            stats[model] = {**stats.get(model, {}), "prefix_cache": snapshot}
        return stats

    def _load_with(
        self, loader: str, path: str, draft_path: Optional[str]
    ) -> LoadedHandle:
        if loader == "mlx_vlm":
            from mlx_vlm import load as vlm_load
            from mlx_vlm.utils import load_config

            model, processor = vlm_load(path)
            return LoadedHandle("mlx_vlm", model, processor, config=load_config(path))
        from mlx_lm import load as lm_load

        loaded: Any = lm_load(path)
        model, tokenizer = loaded[0], loaded[1]
        draft_model = None
        if draft_path:
            draft_loaded: Any = lm_load(draft_path)
            draft_model = draft_loaded[0]
        return LoadedHandle("mlx_lm", model, tokenizer, draft_model=draft_model)

    def _load_weights(self, path: str, draft_path: Optional[str]) -> LoadedHandle:
        chosen, reason = select_loader(path)
        order = ["mlx_vlm", "mlx_lm"]
        if chosen is not None:
            order = [chosen] + [loader for loader in order if loader != chosen]
        errors: List[str] = []
        for loader in order:
            try:
                handle = self._load_with(loader, path, draft_path)
            except _LOADER_ERRORS as exc:
                errors.append(f"{loader} failed ({type(exc).__name__}: {exc})")
                continue
            handle.loader_reason = reason
            if errors:
                handle.loader_reason = f"{reason}; after {'; '.join(errors)}"
            return handle
        raise RuntimeError("; ".join(errors))

    def _messages(self, req: GenerateRequest) -> List[Dict[str, str]]:
        if req.messages:
            return [
                {
                    "role": str(m.get("role", "user")),
                    "content": str(m.get("content", "")),
                }
                for m in req.messages
            ]
        messages = []
        if req.system:
            messages.append({"role": "system", "content": req.system})
        messages.append({"role": "user", "content": req.message})
        return messages

    def _build_prompt(self, handle: LoadedHandle, req: GenerateRequest) -> str:
        messages = self._messages(req)
        if handle.loader_kind == "mlx_vlm":
            from mlx_vlm.prompt_utils import apply_chat_template

            images = [req.image_path] if req.image_path else []
            prompt = apply_chat_template(
                handle.processor,
                handle.config,
                messages,
                num_images=len(images),
                enable_thinking=False,
            )
        else:
            tokenizer = handle.processor
            if hasattr(tokenizer, "apply_chat_template"):
                prompt = tokenizer.apply_chat_template(
                    messages,
                    tokenize=False,
                    add_generation_prompt=True,
                    enable_thinking=False,
                )
            else:
                prompt = f"{req.system}\n\n{req.message}".strip()
        if req.prefix:
            prompt = f"{prompt}{req.prefix}"
        return str(prompt)

    def _store(self, model_id: str, handle: LoadedHandle) -> PromptCacheStore:
        store = self._caches.get(model_id)
        if store is None:
            store = PromptCacheStore(MlxCacheOps(handle.model), self._budget)
            self._caches[model_id] = store
        return store

    def _raw_pieces(
        self,
        handle: LoadedHandle,
        req: GenerateRequest,
        prompt: str,
        metrics: Dict[str, Any],
    ) -> Iterator[str]:
        seed_generator(req.seed)
        if handle.loader_kind != "mlx_vlm":
            yield from self._lm_pieces(handle, req, prompt, metrics)
            return
        from mlx_vlm import stream_generate as vlm_stream

        step = _vlm_step() or vlm_stream
        manager = None
        if req.prompt_cache:
            manager = self._prefixes.manager(req.model_id, handle.model, handle.config)
        reuse: Dict[str, Any] = {} if manager is None else {"apc_manager": manager}
        matched = self._prefixes.matched(manager)
        last = None
        try:
            for piece in vlm_stream(
                handle.model,
                handle.processor,
                prompt,
                image=req.image_path,
                max_tokens=req.max_tokens,
                **reuse,
                **vlm_sampling_kwargs(req, step),
            ):
                last = piece
                text = getattr(piece, "text", piece)
                if text:
                    yield str(text)
        finally:
            metrics.update(_response_metrics(last))
            prompt_tokens = getattr(last, "prompt_tokens", None)
            cached = self._prefixes.matched(manager) - matched
            if isinstance(prompt_tokens, int):
                cached = min(cached, prompt_tokens)
                metrics["prefilled_tokens"] = prompt_tokens - cached
            metrics["cached_tokens"] = cached
            metrics["prompt_tokens"] = prompt_tokens

    def _lm_pieces(
        self,
        handle: LoadedHandle,
        req: GenerateRequest,
        prompt: str,
        metrics: Dict[str, Any],
    ) -> Iterator[str]:
        from mlx_lm import stream_generate as lm_stream

        tokens = _encode(handle.processor, prompt)
        kwargs: Dict[str, Any] = {"max_tokens": req.max_tokens}
        kwargs.update(lm_sampling_kwargs(req))
        cacheable = req.prompt_cache and handle.draft_model is None and self._budget > 0
        store = self._store(req.model_id, handle) if cacheable else None
        checkout = store.checkout(req.model_id, tokens) if store is not None else None
        feed = tokens
        if checkout is not None:
            kwargs["prompt_cache"] = checkout.cache
            feed = checkout.remaining
        if handle.draft_model is not None:
            kwargs["draft_model"] = handle.draft_model
        generated: List[int] = []
        last = None
        failed = False
        try:
            for response in lm_stream(handle.model, handle.processor, feed, **kwargs):
                last = response
                token = getattr(response, "token", None)
                if isinstance(token, int):
                    generated.append(token)
                text = getattr(response, "text", "")
                if text:
                    yield str(text)
        except BaseException:
            failed = True
            raise
        finally:
            if store is not None and checkout is not None and not failed:
                store.checkin(req.model_id, checkout, generated)
            metrics.update(_response_metrics(last))
            metrics["prompt_tokens"] = len(tokens)
            metrics["cached_tokens"] = checkout.reused if checkout is not None else 0
            metrics["prefilled_tokens"] = len(feed)

    def stream(
        self,
        req: GenerateRequest,
        cancelled: Optional[Callable[[], bool]] = None,
        metrics: Optional[Dict[str, Any]] = None,
    ) -> Iterator[str]:
        with self.metal:
            handle = self._loaded.get(req.model_id)
            if handle is None:
                raise KeyError(f"model not loaded: {req.model_id}")
            sink: Dict[str, Any] = metrics if metrics is not None else {}
            if cancelled is not None and cancelled():
                sink["cancelled"] = True
                return
            owner = (req.model_id, req.cache_scope)
            if owner != self._cache_owner:
                if self._cache_owner is not None:
                    sink["released_cache_bytes"] = sum(
                        store.clear() for store in self._caches.values()
                    )
                    self._caches.clear()
                    self._prefixes.drop_all()
                self._cache_owner = owner
            relieved = self._relieve_if_pressured()
            if relieved is not None:
                sink["memory_relief"] = relieved
            prompt = self._build_prompt(handle, req)
            pieces = self._raw_pieces(handle, req, prompt, sink)
            answer = without_thoughts(
                until_cancelled(pieces, cancelled), open_thought(prompt)
            )
            try:
                for text in apply_stops(answer, req.stop):
                    if cancelled is not None and cancelled():
                        break
                    yield text
                if cancelled is not None and cancelled():
                    sink["cancelled"] = True
            finally:
                close = getattr(pieces, "close", None)
                if close is not None:
                    close()

    def generate(
        self, req: GenerateRequest, metrics: Optional[Dict[str, Any]] = None
    ) -> str:
        return "".join(self.stream(req, None, metrics))


def apply_stops(pieces: Iterable[str], stops: List[str]) -> Iterator[str]:
    active = [stop for stop in stops if stop]
    if not active:
        yield from pieces
        return
    holdback = max(len(stop) for stop in active) - 1
    buffer = ""
    for piece in pieces:
        buffer += piece
        hits = [buffer.find(stop) for stop in active if stop in buffer]
        if hits:
            cut = min(hits)
            if cut:
                yield buffer[:cut]
            return
        if len(buffer) > holdback:
            ready = len(buffer) - holdback
            yield buffer[:ready]
            buffer = buffer[ready:]
    if buffer:
        yield buffer


def _insecure_opt_out(env: Mapping[str, str]) -> bool:
    return env.get(WORKER_INSECURE_ENV, "").strip().lower() in _TRUTHY


def _check_token(request: Request, expected: str, insecure: bool = False) -> None:
    if not expected:
        if insecure:
            return
        raise HTTPException(
            status_code=503,
            detail=(
                "the MLX worker has no LATTICEAI_WORKER_TOKEN; it refuses every "
                "request rather than serve unauthenticated callers"
            ),
        )
    provided = request.headers.get(WORKER_TOKEN_HEADER, "")
    if not hmac.compare_digest(provided.encode(), expected.encode()):
        raise HTTPException(status_code=403, detail="invalid worker token")


def _expand_user(path: str, home: str) -> str:
    if path == "~":
        return home
    if path.startswith("~/") or (os.sep != "/" and path.startswith(f"~{os.sep}")):
        return os.path.join(home, path[2:])
    return path


def _is_filesystem_root(path: str) -> bool:
    return os.path.dirname(path) == path


def _has_parent_traversal(path: str) -> bool:
    return any(part == ".." for part in Path(path).parts)


def _discovery_settings_path(env: Mapping[str, str], home: str) -> str:
    raw_data = env.get("LATTICEAI_DATA_DIR", "").strip()
    data_dir = (
        _expand_user(raw_data, home) if raw_data else os.path.join(home, ".ltcai")
    )
    return os.path.join(data_dir, DISCOVERY_SETTINGS_FILENAME)


def _load_discovery_settings(
    env: Mapping[str, str], home: str
) -> tuple[List[str], bool]:
    settings_path = _discovery_settings_path(env, home)
    try:
        with open(settings_path, "r", encoding="utf-8") as handle:
            payload = json.load(handle)
    except (OSError, ValueError, TypeError):
        return [], False
    if not isinstance(payload, dict):
        return [], False
    raw_dirs = payload.get("custom_dirs")
    custom_dirs = (
        [entry for entry in raw_dirs if isinstance(entry, str)]
        if isinstance(raw_dirs, list)
        else []
    )
    include_downloads = payload.get("include_downloads") is True
    return custom_dirs, include_downloads


def _downloads_opted_in(env: Mapping[str, str], settings_flag: bool) -> bool:
    return (
        settings_flag
        or env.get(ALLOW_DOWNLOADS_MODELS_ENV, "").strip().lower() in _TRUTHY
    )


def _is_within_root(resolved: str, root: str) -> bool:
    return resolved == root or resolved.startswith(root.rstrip(os.sep) + os.sep)


def allowed_model_roots(env: Mapping[str, str]) -> List[str]:
    home = env.get("HOME") or os.path.expanduser("~")
    settings_dirs, settings_downloads = _load_discovery_settings(env, home)
    candidates = [
        os.path.join(home, ".ltcai"),
        os.path.join(home, ".cache", "huggingface"),
        *(os.path.join(home, *parts) for parts in LMSTUDIO_MODEL_SUBPATHS),
        env.get("HF_HOME", ""),
        env.get("HF_HUB_CACHE", ""),
        env.get("LATTICEAI_DATA_DIR", ""),
    ]
    if _downloads_opted_in(env, settings_downloads):
        candidates.append(os.path.join(home, "Downloads"))
    candidates.extend(env.get(MODEL_DIRS_ENV, "").split(os.pathsep))
    candidates.extend(settings_dirs)
    roots: List[str] = []
    for candidate in candidates:
        cleaned = candidate.strip()
        if not cleaned:
            continue
        expanded = _expand_user(cleaned, home)
        if not os.path.isabs(expanded) or _has_parent_traversal(expanded):
            continue
        resolved = os.path.realpath(expanded)
        if _is_filesystem_root(resolved):
            continue
        if resolved not in roots:
            roots.append(resolved)
    return roots


def resolve_model_path(raw: Optional[str], roots: Iterable[str]) -> Optional[str]:
    if raw is None:
        return None
    candidate = raw.strip()
    if not candidate or not os.path.isabs(candidate):
        raise HTTPException(
            status_code=400,
            detail="model path must be an absolute directory on this machine",
        )
    resolved = os.path.realpath(candidate)
    if _is_filesystem_root(resolved) or not os.path.isdir(resolved):
        raise HTTPException(status_code=400, detail="model path is not a directory")
    for root in roots:
        cleaned_root = root.strip()
        if not cleaned_root or not os.path.isabs(cleaned_root):
            continue
        canonical_root = os.path.realpath(cleaned_root)
        if _is_filesystem_root(canonical_root):
            continue
        if _is_within_root(resolved, canonical_root):
            return resolved
    raise HTTPException(
        status_code=403,
        detail=(
            "model path is outside the allowed model directories; add its parent "
            f"folder to {MODEL_DIRS_ENV} to load it"
        ),
    )


def worker_bind(env: Mapping[str, str]) -> tuple[str, int]:
    host = env.get("LATTICEAI_HOST", "127.0.0.1").strip() or "127.0.0.1"
    raw = env.get(WORKER_PORT_ENV, "").strip()
    port = int(raw) if raw.isdigit() and 0 < int(raw) < 65536 else WORKER_DEFAULT_PORT
    return host, port


def create_worker_app(
    runtime: Optional[MlxRuntime] = None,
    token: Optional[str] = None,
    env: Optional[Mapping[str, str]] = None,
) -> FastAPI:
    mlx = runtime or MlxRuntime()
    source: Mapping[str, str] = os.environ if env is None else env
    expected_token = (
        token if token is not None else source.get(WORKER_TOKEN_ENV, "")
    ).strip()
    insecure = _insecure_opt_out(source)
    bind_host, _ = worker_bind(source)
    leave_with_the_host(source)
    # WHY: MLX ties a model's arrays to the thread that made them, so one thread does all the work.
    models = ThreadPoolExecutor(max_workers=1, thread_name_prefix="mlx-models")

    async def on_models(work: Callable[..., Any], *args: Any) -> Any:
        return await asyncio.get_running_loop().run_in_executor(models, work, *args)

    app = FastAPI(title="LatticeAI MLX Worker", version=__version__)

    def guard(request: Request) -> None:
        _check_token(request, expected_token, insecure)

    @app.get("/health")
    async def health() -> Dict[str, Any]:
        return {
            "status": "ok",
            "version": __version__,
            "worker": "mlx",
            "mlx_available": _mlx_available(),
            "loaded": mlx.loaded_ids(),
            "token_required": bool(expected_token) or not insecure,
            "access": {
                "require_auth": False,
                "externally_reachable": bind_host not in _LOOPBACK_HOSTS,
            },
        }

    @app.get("/mlx/sysinfo")
    async def mlx_sysinfo(request: Request) -> Dict[str, Any]:
        guard(request)
        info = await asyncio.to_thread(_probe_mlx_memory)
        info["memory_plan"] = dict(mlx.memory)
        info["prompt_cache"] = mlx.cache_stats()
        info["memory_relief"] = list(mlx.relief)
        return info

    @app.post("/mlx/load")
    async def mlx_load(req: LoadRequest, request: Request) -> Dict[str, Any]:
        guard(request)
        limits = {
            "wired_limit_bytes": req.wired_limit_bytes,
            "memory_limit_bytes": req.memory_limit_bytes,
            "cache_limit_bytes": req.cache_limit_bytes,
        }
        model_roots = allowed_model_roots(source)
        path = resolve_model_path(req.path, model_roots) or ""
        draft_path = resolve_model_path(req.draft_path, model_roots)

        def load_with_limits() -> Dict[str, Any]:
            memory = mlx.apply_memory_plan(limits)
            loader_kind = mlx.load(req.model_id, path, draft_path)
            return {
                "status": "ok",
                "model_id": req.model_id,
                "loader_kind": loader_kind,
                "memory": memory,
                **mlx.describe(req.model_id),
            }

        try:
            return await on_models(load_with_limits)
        except (
            asyncio.CancelledError,
            TimeoutError,
            KeyError,
            FileNotFoundError,
            ValueError,
            TypeError,
            MemoryError,
            RuntimeError,
            OSError,
            ImportError,
        ) as exc:
            raise _http_error_for(exc) from exc

    @app.post("/mlx/unload")
    async def mlx_unload(req: UnloadRequest, request: Request) -> Dict[str, Any]:
        guard(request)
        removed = await on_models(mlx.unload, req.model_id)
        return {"status": "ok", "model_id": req.model_id, "unloaded": removed}

    @app.post("/mlx/generate")
    async def mlx_generate(req: GenerateRequest, request: Request) -> Dict[str, Any]:
        guard(request)
        req.cache_scope = request.headers.get("x-lattice-cache-scope", "")
        metrics: Dict[str, Any] = {}
        try:
            text = await on_models(mlx.generate, req, metrics)
        except (
            asyncio.CancelledError,
            TimeoutError,
            KeyError,
            FileNotFoundError,
            ValueError,
            TypeError,
            MemoryError,
            RuntimeError,
            OSError,
            ImportError,
        ) as exc:
            raise _http_error_for(exc) from exc
        return {"text": text, "model_id": req.model_id, "metrics": metrics}

    @app.post("/mlx/stream")
    async def mlx_stream(req: GenerateRequest, request: Request) -> StreamingResponse:
        guard(request)
        req.cache_scope = request.headers.get("x-lattice-cache-scope", "")
        metrics: Dict[str, Any] = {}

        async def _frames():
            stream = bounded_stream(
                lambda cancelled: mlx.stream(req, cancelled, metrics), executor=models
            )
            try:
                async for piece in stream:
                    yield f"data: {json.dumps({'text': piece}, ensure_ascii=False)}\n\n"
            except (
                asyncio.CancelledError,
                TimeoutError,
                KeyError,
                FileNotFoundError,
                ValueError,
                TypeError,
                MemoryError,
                RuntimeError,
                OSError,
                ImportError,
            ) as exc:
                payload = _sse_error_payload(exc)
                if payload.get("cancelled"):
                    metrics["cancelled"] = True
                elif payload.get("timeout"):
                    metrics["timed_out"] = True
                yield f"data: {json.dumps(payload, ensure_ascii=False)}\n\n"
            finally:
                await stream.aclose()
            yield f"data: {json.dumps({'metrics': metrics}, ensure_ascii=False)}\n\n"
            yield "data: [DONE]\n\n"

        return StreamingResponse(_frames(), media_type="text/event-stream")

    return app


def main() -> None:
    import uvicorn

    host, port = worker_bind(os.environ)
    uvicorn.run(create_worker_app(), host=host, port=port, log_level="info")


__all__ = [
    "ALLOW_DOWNLOADS_MODELS_ENV",
    "DISCOVERY_SETTINGS_FILENAME",
    "MODEL_DIRS_ENV",
    "MlxRuntime",
    "allowed_model_roots",
    "apply_stops",
    "create_worker_app",
    "main",
    "resolve_model_path",
    "worker_bind",
]


if __name__ == "__main__":
    main()
