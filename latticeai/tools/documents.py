from __future__ import annotations

from pathlib import Path
from typing import Any, Dict, Optional, Tuple

from latticeai.tools._shared import (
    _SUPPORTED_READ_EXTENSIONS,
    DOCUMENT_MAX_READ_BYTES,
    DOCUMENT_OUTPUT_DIR,
    PDF_OUTPUT_DIR,
    PRESENTATION_OUTPUT_DIR,
    SPREADSHEET_OUTPUT_DIR,
    ToolError,
)


def _safe_filename(name: str, suffix: str) -> str:
    base = Path(name or f"artifact{suffix}").name
    if not base.lower().endswith(suffix):
        base += suffix
    safe = "".join(
        ch if ch.isalnum() or ch in ("-", "_", ".", " ") else "_" for ch in base
    ).strip()
    return safe or f"artifact{suffix}"


_DOCUMENT_TOOL_TARGETS: Dict[str, Tuple[str, str]] = {
    "create_docx": (DOCUMENT_OUTPUT_DIR, ".docx"),
    "create_xlsx": (SPREADSHEET_OUTPUT_DIR, ".xlsx"),
    "create_pptx": (PRESENTATION_OUTPUT_DIR, ".pptx"),
    "create_pdf": (PDF_OUTPUT_DIR, ".pdf"),
}


def document_output_target(tool_name: str, filename: str) -> Optional[str]:
    entry = _DOCUMENT_TOOL_TARGETS.get(tool_name)
    if entry is None:
        return None
    output_dir, suffix = entry
    return f"{output_dir}/{_safe_filename(filename, suffix)}"


def _read_pdf(target: Path, meta: Dict[str, Any]) -> str:
    try:
        import pdfplumber
        from pdfplumber.utils.exceptions import MalformedPDFException

    except ImportError as exc:
        raise ToolError("PDF fallback requires ltcai[pdf]") from exc
    try:
        with pdfplumber.open(str(target)) as pdf:
            meta["pages"] = len(pdf.pages)
            return "\n\n".join((p.extract_text() or "") for p in pdf.pages).strip()
    except (
        MalformedPDFException,
        OSError,
        ValueError,
        TypeError,
        RuntimeError,
        EOFError,
    ) as exc:
        raise ToolError(f"PDF 읽기 실패: {exc}") from exc


def read_document(path: str) -> Dict[str, Any]:
    target = Path(path).expanduser().resolve()
    if not target.exists():
        raise ToolError(f"파일이 없습니다: {path}")
    if not target.is_file():
        raise ToolError(f"파일이 아닙니다: {path}")
    if target.stat().st_size > DOCUMENT_MAX_READ_BYTES:
        raise ToolError(f"파일이 너무 큽니다 ({target.stat().st_size:,} bytes).")

    ext = target.suffix.lower()
    if ext not in _SUPPORTED_READ_EXTENSIONS:
        raise ToolError(
            f"지원하지 않는 형식입니다: {ext}. 지원: {', '.join(_SUPPORTED_READ_EXTENSIONS)}"
        )

    meta: Dict[str, Any] = {"path": str(target), "ext": ext}

    if ext == ".pdf":
        text = _read_pdf(target, meta)
    else:
        try:
            text = target.read_text(encoding="utf-8", errors="replace")
        except OSError as exc:
            raise ToolError(f"파일 읽기 실패: {exc}") from exc

    meta["chars"] = len(text)
    meta["preview"] = text[:500]
    meta["content"] = text[:50_000]
    return meta
