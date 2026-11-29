import asyncio
import hashlib
import json
import logging
import math
import os
import platform
import re
import shutil
import sqlite3
import time
import zipfile
from collections import Counter
from contextlib import contextmanager
from datetime import datetime
from pathlib import Path
from typing import Any, Dict, Iterable, Iterator, List, Optional, Tuple

from ...embeddings import LocalEmbeddingModel
from ...quiet import quiet
from .._kg_constants import (
    _KG_DB_FORMAT_KEY,
    _KG_DB_FORMAT_VERSION,
    _PROJECTION_VERSION,
    _V2_WRITE_MASTER_KEY,
    COMMON_EXCLUDED_DIRS,
    COMMON_EXCLUDED_FILE_NAMES,
    COMMON_EXCLUDED_FILE_SUFFIXES,
    GRAPH_SCHEMA_VERSION,
    LINUX_EXCLUDED_PREFIXES,
    LOCAL_CODE_EXTENSIONS,
    LOCAL_DOCUMENT_EXTENSIONS,
    LOCAL_IMAGE_EXTENSIONS,
    LOCAL_SIZE_LIMITS,
    LOCAL_SLIDE_EXTENSIONS,
    LOCAL_SPREADSHEET_EXTENSIONS,
    LOCAL_SUPPORTED_EXTENSIONS,
    LOCAL_TEXT_EXTENSIONS,
    MACOS_EXCLUDED_PREFIXES,
    SENSITIVE_PATH_KEYWORDS,
    WINDOWS_EXCLUDED_NAMES,
)
from ..json_utils import _json, _safe_loads
from ..runtime import get_llm_router, set_llm_router
from .extraction import (
    _CONCEPT_STOP,
    _LLM_EXTRACT_CONCEPT_PROMPT,
    _LLM_EXTRACT_TRIPLE_PROMPT,
    ENABLE_LLM_EXTRACTION,
    _extract_concepts,
    _extract_concepts_rules,
    _extract_triples,
    _extract_triples_rules,
    _llm_extract_concepts,
    _llm_extract_triples,
    _semantic_items,
    _topic_candidates,
)
from .relations import (
    _NOT_PERSON_WORDS,
    COOCCURRENCE_CONCEPT_LIMIT,
    COOCCURRENCE_EDGE_WEIGHT,
    EDGE_VERB,
    VERB_EDGE_WEIGHT,
    _classify_node_type,
    _infer_edge,
    infer_edge_relation,
)
from .text import _chunks, _clean_text

__all__ = [
    "Any",
    "COMMON_EXCLUDED_DIRS",
    "COMMON_EXCLUDED_FILE_NAMES",
    "COMMON_EXCLUDED_FILE_SUFFIXES",
    "COOCCURRENCE_CONCEPT_LIMIT",
    "COOCCURRENCE_EDGE_WEIGHT",
    "Counter",
    "Dict",
    "EDGE_VERB",
    "ENABLE_LLM_EXTRACTION",
    "GRAPH_SCHEMA_VERSION",
    "Iterable",
    "Iterator",
    "LINUX_EXCLUDED_PREFIXES",
    "LOCAL_CODE_EXTENSIONS",
    "LOCAL_DOCUMENT_EXTENSIONS",
    "LOCAL_IMAGE_EXTENSIONS",
    "LOCAL_SIZE_LIMITS",
    "LOCAL_SLIDE_EXTENSIONS",
    "LOCAL_SPREADSHEET_EXTENSIONS",
    "LOCAL_SUPPORTED_EXTENSIONS",
    "LOCAL_TEXT_EXTENSIONS",
    "List",
    "LocalEmbeddingModel",
    "MACOS_EXCLUDED_PREFIXES",
    "Optional",
    "Path",
    "SENSITIVE_PATH_KEYWORDS",
    "Tuple",
    "VERB_EDGE_WEIGHT",
    "WINDOWS_EXCLUDED_NAMES",
    "_CONCEPT_STOP",
    "_KG_DB_FORMAT_KEY",
    "_KG_DB_FORMAT_VERSION",
    "_LLM_EXTRACT_CONCEPT_PROMPT",
    "_LLM_EXTRACT_TRIPLE_PROMPT",
    "_NOT_PERSON_WORDS",
    "_PROJECTION_VERSION",
    "_V2_WRITE_MASTER_KEY",
    "_chunks",
    "_classify_node_type",
    "_clean_text",
    "_extract_concepts",
    "_extract_concepts_rules",
    "_extract_triples",
    "_extract_triples_rules",
    "_infer_edge",
    "_json",
    "_llm_extract_concepts",
    "_llm_extract_triples",
    "_safe_loads",
    "_semantic_items",
    "_topic_candidates",
    "asyncio",
    "contextmanager",
    "datetime",
    "get_llm_router",
    "hashlib",
    "infer_edge_relation",
    "json",
    "logging",
    "math",
    "os",
    "platform",
    "quiet",
    "re",
    "set_llm_router",
    "shutil",
    "sqlite3",
    "time",
    "zipfile",
]
