from __future__ import annotations

import os
from typing import Any, Callable, List, Optional

from fastapi import APIRouter, Request
from pydantic import BaseModel, Field

from latticeai.core.messages import http_error, resolve_language

SEAM_ENV_VAR = "LATTICEAI_AGENT_TOOL_SEAM"

MIN_MAX_TOKENS = 1
MAX_MAX_TOKENS = 8192
MIN_TEMPERATURE = 0.0
MAX_TEMPERATURE = 2.0

MAX_STOP_STRINGS = 8

MAX_PREFIX_CHARS = 256

SEAM_RATE_BUCKET = "agent_seam"


class AgentLLMRequest(BaseModel):
    model_id: Optional[str] = None
    message: str
    context: Optional[str] = None
    max_tokens: int = 4096
    temperature: float = 0.2
    stop: Optional[List[str]] = Field(default=None, max_length=MAX_STOP_STRINGS)
    prefix: Optional[str] = Field(default=None, max_length=MAX_PREFIX_CHARS)


def _seam_open() -> bool:
    return os.environ.get(SEAM_ENV_VAR) == "1"


def create_agent_worker_seam_router(
    *,
    model_router: Any,
    require_user: Callable[[Request], Any],
    enforce_rate_limit: Callable[[str, str], None],
) -> APIRouter:
    router = APIRouter()

    def _admit(request: Request) -> str:
        current_user = require_user(request)
        enforce_rate_limit(current_user, SEAM_RATE_BUCKET)
        return str(current_user or "")

    @router.post("/agent/llm")
    async def agent_llm(req: AgentLLMRequest, request: Request):
        _admit(request)
        language = resolve_language(request)
        if not req.message.strip():
            raise http_error(422, "agent_seam.message_required", language)
        if req.max_tokens < MIN_MAX_TOKENS or req.max_tokens > MAX_MAX_TOKENS:
            raise http_error(
                422,
                "agent_seam.max_tokens_out_of_range",
                language,
                min=MIN_MAX_TOKENS,
                max=MAX_MAX_TOKENS,
            )
        if req.temperature < MIN_TEMPERATURE or req.temperature > MAX_TEMPERATURE:
            raise http_error(
                422,
                "agent_seam.temperature_out_of_range",
                language,
                min=MIN_TEMPERATURE,
                max=MAX_TEMPERATURE,
            )
        text = await model_router.generate_as(
            req.model_id or None,
            message=req.message,
            context=req.context,
            max_tokens=req.max_tokens,
            temperature=req.temperature,
            stop=req.stop or None,
            prefix=req.prefix or None,
            cite_sources=False,
        )
        return {"text": str(text)}

    return router


__all__ = [
    "MAX_MAX_TOKENS",
    "MAX_PREFIX_CHARS",
    "MAX_TEMPERATURE",
    "MIN_MAX_TOKENS",
    "MIN_TEMPERATURE",
    "SEAM_ENV_VAR",
    "SEAM_RATE_BUCKET",
    "AgentLLMRequest",
    "create_agent_worker_seam_router",
]
