import os
from pathlib import Path

AGENT_ROOT = Path(os.getenv("LATTICEAI_AGENT_ROOT") or "agent_workspace").resolve()
DOCUMENT_OUTPUT_DIR = "generated_documents"
PRESENTATION_OUTPUT_DIR = "generated_presentations"
SPREADSHEET_OUTPUT_DIR = "generated_spreadsheets"

PDF_OUTPUT_DIR = "generated_pdfs"
_SUPPORTED_READ_EXTENSIONS = (".pdf", ".txt", ".md", ".csv")
DOCUMENT_MAX_READ_BYTES = 10_000_000


class ToolError(ValueError):
    pass


def ensure_agent_root() -> Path:
    AGENT_ROOT.mkdir(parents=True, exist_ok=True)
    return AGENT_ROOT
