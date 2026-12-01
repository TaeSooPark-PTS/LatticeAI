from __future__ import annotations

import asyncio
import base64
import binascii
import contextlib
import logging
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Dict, Iterator, List, Optional, Tuple

from fastapi import APIRouter, Request
from pydantic import BaseModel

from latticeai.api.agent_worker_seam import SEAM_RATE_BUCKET
from latticeai.api.agent_worker_seam import _seam_open as seam_open
from latticeai.core.messages import MESSAGES, http_error, resolve_language
from latticeai.core.quiet import quiet
from latticeai.services.voice_capture import (
    MAX_AUDIO_BYTES,
    SUPPORTED_AUDIO_EXTENSIONS,
)
from latticeai.tools import ToolError
from latticeai.tools.documents import read_document

logger = logging.getLogger(__name__)

EXTRACT_KINDS: Tuple[str, ...] = ("message", "document")
EXTRACT_LIMITS: Dict[str, int] = {"message": 12, "document": 15}


WORKER_COMPUTE_MESSAGES: Dict[str, Dict[str, str]] = {
    "worker_compute.content_invalid": {
        "ko": "본문을 base64로 읽지 못했습니다: {reason}",
        "en": "The payload is not valid base64: {reason}",
    },
    "worker_compute.parse_failed": {
        "ko": "문서를 읽지 못했습니다: {reason}",
        "en": "The document could not be parsed: {reason}",
    },
    "worker_compute.audio_unsupported": {
        "ko": "'{suffix}' 은(는) 지원하는 오디오 형식이 아닙니다. {allowed} 만 가능합니다.",
        "en": "'{suffix}' is not a supported audio container. Supported: {allowed}.",
    },
    "worker_compute.audio_too_large": {
        "ko": "오디오가 {size} bytes 입니다. 한도는 {limit} bytes 입니다.",
        "en": "The audio is {size} bytes; the limit is {limit} bytes.",
    },
    "worker_compute.extract_llm_unavailable": {
        "ko": "개념 추출에 사용할 모델이 준비되지 않았습니다.",
        "en": "A model is unavailable for concept extraction.",
    },
    "worker_compute.extract_kind_invalid": {
        "ko": "'{kind}' 은(는) 추출 종류가 아닙니다. {allowed} 중 하나여야 합니다.",
        "en": "'{kind}' is not an extraction kind. Use one of {allowed}.",
    },
}


class ParseRequest(BaseModel):
    filename: str
    content_b64: str


class AsrRequest(BaseModel):
    audio_b64: str
    mime: Optional[str] = None
    filename: Optional[str] = None


class ExtractRequest(BaseModel):
    text: str = ""
    kind: str = "message"


def sysinfo_payload_extras() -> Dict[str, Any]:
    return {
        "python_version": "{}.{}.{}".format(*sys.version_info[:3]),
    }


def register_worker_compute_messages() -> None:
    for key, entry in WORKER_COMPUTE_MESSAGES.items():
        MESSAGES.setdefault(key, entry)


register_worker_compute_messages()


@contextlib.contextmanager
def _temp_payload(data: bytes, suffix: str) -> Iterator[str]:
    handle = tempfile.NamedTemporaryFile(
        prefix="ltcai-worker-", suffix=suffix, delete=False
    )
    try:
        handle.write(data)
        handle.close()
        yield handle.name
    finally:
        try:
            Path(handle.name).unlink(missing_ok=True)
        except OSError:
            quiet("worker compute temp cleanup")


def _suffix_for(filename: Optional[str], mime: Optional[str], default: str) -> str:
    suffix = Path(str(filename or "")).suffix.lower()
    if not suffix:
        subtype = str(mime or "").split("/")[-1].split(";")[0].strip().lower()
        suffix = f".{subtype}" if subtype else ""
    return suffix or default


def _callable_identity(fn: Any) -> str:
    module = str(getattr(fn, "__module__", "") or "")
    name = str(getattr(fn, "__qualname__", "") or type(fn).__name__)
    return f"{module}.{name}" if module else name


def build_extract_reply(text: str, kind: str, language: str = "en") -> Dict[str, Any]:
    from lattice_brain.graph._kg_common.extraction import (
        _llm_extract_concepts,
        _llm_extract_triples,
    )
    from lattice_brain.graph._kg_common.normalize import merge_entity_aliases

    from .worker_seams import llm_extraction_ready

    limit = EXTRACT_LIMITS[kind]
    if not llm_extraction_ready():
        raise http_error(503, "worker_compute.extract_llm_unavailable", language)
    raw_concepts = merge_entity_aliases(_llm_extract_concepts(text, limit) or [], text)[
        :limit
    ]
    if not raw_concepts:
        raise http_error(503, "worker_compute.extract_llm_unavailable", language)
    raw_triples = _llm_extract_triples(text, raw_concepts)
    if raw_triples is None:
        raise http_error(503, "worker_compute.extract_llm_unavailable", language)
    return format_extract_reply(text, raw_concepts, raw_triples)


def format_extract_reply(
    text: str, raw_concepts: List[str], raw_triples: List[Dict[str, Any]]
) -> Dict[str, Any]:
    from lattice_brain.graph._kg_common import (
        _classify_node_type,
        _semantic_items,
    )

    concepts = [
        {"text": concept, "node_type": _classify_node_type(concept, text)}
        for concept in raw_concepts
    ]
    triples: List[Dict[str, Any]] = []
    for triple in raw_triples:
        triples.append(
            {
                "subject": triple["subject"],
                "object": triple["object"],
                "relation": triple["relation"],
                "weight": float(triple.get("weight") or 1.0),
                "context": str(triple.get("context") or ""),
                "evidence": str(triple.get("evidence") or ""),
                "confidence": triple.get("confidence"),
            }
        )
    semantic = [
        {
            "item_type": item["type"],
            "title": item["title"],
            "summary": item["summary"],
            "raw": dict(item),
        }
        for item in _semantic_items(text)
    ]
    return {"concepts": concepts, "triples": triples, "semantic": semantic}


@dataclass(frozen=True)
class _WorkerComputeDeps:
    transcriber: Optional[Callable[[str], str]]
    require_user: Callable[[Request], Any]
    enforce_rate_limit: Callable[[str, str], None]


def _require_seam(request: Request) -> None:
    if not seam_open():
        raise http_error(404, "agent_seam.disabled", resolve_language(request))


def _admit(deps: _WorkerComputeDeps, request: Request) -> str:
    current_user = deps.require_user(request)
    deps.enforce_rate_limit(current_user, SEAM_RATE_BUCKET)
    return str(current_user or "")


def _decode_b64_payload(payload: str, language: str) -> bytes:
    try:
        return base64.b64decode(str(payload or ""), validate=True)
    except (binascii.Error, ValueError) as exc:
        raise http_error(
            422, "worker_compute.content_invalid", language, reason=str(exc)
        ) from exc


def _register_parse_route(router: APIRouter, deps: _WorkerComputeDeps) -> None:
    @router.post("/worker/parse")
    async def worker_parse(req: ParseRequest, request: Request):
        _require_seam(request)
        _admit(deps, request)
        language = resolve_language(request)
        data = _decode_b64_payload(req.content_b64, language)
        suffix = Path(req.filename or "").suffix.lower()
        with _temp_payload(data, suffix) as tmp_path:
            try:
                parsed = await asyncio.to_thread(read_document, tmp_path)
            except ToolError as exc:
                raise http_error(
                    400, "worker_compute.parse_failed", language, reason=str(exc)
                ) from exc
        parsed.pop("path", None)
        parsed["filename"] = req.filename
        return parsed


def _register_media_and_extract_routes(
    router: APIRouter, deps: _WorkerComputeDeps
) -> None:
    @router.post("/worker/asr")
    async def worker_asr(req: AsrRequest, request: Request):
        _require_seam(request)
        _admit(deps, request)
        language = resolve_language(request)
        data = _decode_b64_payload(req.audio_b64, language)
        suffix = _suffix_for(req.filename, req.mime, ".m4a")
        if suffix not in SUPPORTED_AUDIO_EXTENSIONS:
            raise http_error(
                400,
                "worker_compute.audio_unsupported",
                language,
                suffix=suffix,
                allowed=", ".join(sorted(SUPPORTED_AUDIO_EXTENSIONS)),
            )
        if len(data) > MAX_AUDIO_BYTES:
            raise http_error(
                413,
                "worker_compute.audio_too_large",
                language,
                size=len(data),
                limit=MAX_AUDIO_BYTES,
            )
        if deps.transcriber is None:
            return {
                "text": "",
                "segments": None,
                "provider": "",
                "status": "unavailable",
                "detail": "no local transcriber is configured",
            }
        provider = _callable_identity(deps.transcriber)
        with _temp_payload(data, suffix) as tmp_path:
            try:
                raw = await asyncio.to_thread(deps.transcriber, tmp_path)
            except (OSError, RuntimeError, ValueError, TypeError) as exc:
                logger.warning("worker asr failed: %s", exc)
                return {
                    "text": "",
                    "segments": None,
                    "provider": provider,
                    "status": "failed",
                    "detail": str(exc),
                }
        text = str(raw or "").strip()
        if not text:
            return {
                "text": "",
                "segments": None,
                "provider": provider,
                "status": "unavailable",
                "detail": "the transcriber returned no text",
            }
        return {
            "text": text,
            "segments": None,
            "provider": provider,
            "status": "ok",
            "detail": "",
        }

    @router.post(
        "/worker/extract",
        responses={503: {"description": "LLM extraction unavailable"}},
    )
    async def worker_extract(req: ExtractRequest, request: Request):
        _require_seam(request)
        _admit(deps, request)
        language = resolve_language(request)
        kind = req.kind.strip().lower()
        if kind not in EXTRACT_KINDS:
            raise http_error(
                422,
                "worker_compute.extract_kind_invalid",
                language,
                kind=req.kind,
                allowed=", ".join(EXTRACT_KINDS),
            )
        return await asyncio.to_thread(build_extract_reply, req.text, kind, language)


def create_worker_compute_router(
    *,
    transcriber: Optional[Callable[[str], str]] = None,
    require_user: Callable[[Request], Any],
    enforce_rate_limit: Callable[[str, str], None],
) -> APIRouter:
    deps = _WorkerComputeDeps(
        transcriber=transcriber,
        require_user=require_user,
        enforce_rate_limit=enforce_rate_limit,
    )
    router = APIRouter()
    _register_parse_route(router, deps)
    _register_media_and_extract_routes(router, deps)
    return router


__all__ = [
    "EXTRACT_KINDS",
    "EXTRACT_LIMITS",
    "WORKER_COMPUTE_MESSAGES",
    "AsrRequest",
    "ExtractRequest",
    "ParseRequest",
    "build_extract_reply",
    "create_worker_compute_router",
    "register_worker_compute_messages",
    "sysinfo_payload_extras",
]
