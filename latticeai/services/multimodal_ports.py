from __future__ import annotations

import os
from typing import Any, Callable, Dict, Optional

from lattice_brain.ingestion import ALLOW_MULTIMODAL_ENV
from lattice_brain.multimodal import MultimodalPorts

_TRUE = {"1", "true", "yes", "on"}


def multimodal_enabled() -> bool:
    return os.getenv(ALLOW_MULTIMODAL_ENV, "0").strip().lower() in _TRUE


def build_multimodal_ports(
    *, transcriber: Optional[Callable[[str], str]] = None
) -> MultimodalPorts:
    return MultimodalPorts(transcriber=transcriber)


def describe_multimodal(ports: MultimodalPorts) -> Dict[str, Any]:
    return {"enabled": multimodal_enabled(), **ports.describe()}


__all__ = [
    "build_multimodal_ports",
    "describe_multimodal",
    "multimodal_enabled",
]
