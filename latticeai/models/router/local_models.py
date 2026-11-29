import json
import re
from pathlib import Path
from typing import Optional

from latticeai.core.hf_revisions import (
    REVISION_UNPINNED,
    fetch_pinned_snapshot,
    is_commit_sha,
    managed_revision_matches,
    require_pinned_revision,
    require_sha256_enabled,
    resolve_revision,
    verified_cached_snapshot,
    verify_snapshot_integrity,
)

HF_MODELS_ROOT = Path.home() / ".ltcai" / "hf-models"


def hf_model_dir(repo_id: str) -> Path:
    root = HF_MODELS_ROOT / repo_id.replace("/", "__")
    revision = resolve_revision(repo_id).revision
    return (
        root / "revisions" / revision
        if revision is not None and is_commit_sha(revision)
        else root
    )


def hf_cache_model_dir(repo_id: str) -> Optional[Path]:
    cache_root = Path.home() / ".cache" / "huggingface" / "hub"
    found = verified_cached_snapshot(
        resolve_revision(repo_id), [cache_root], _looks_like_hf_model_dir
    )
    return found.path if found is not None else None


def _looks_like_hf_model_dir(path: Path) -> bool:
    if not path.exists() or not path.is_dir():
        return False
    has_config = (path / "config.json").exists()
    has_weights = any(path.glob("*.safetensors")) or any(path.glob("*.bin"))
    has_tokenizer = (
        (path / "tokenizer.json").exists()
        or (path / "tokenizer.model").exists()
        or (path / "tokenizer_config.json").exists()
    )
    return has_config and has_weights and has_tokenizer


def _resolve_local_hf_model(model_id: str) -> str:
    explicit_path = Path(model_id).expanduser()
    if explicit_path.exists():
        return str(explicit_path)
    request = resolve_revision(model_id)
    local_dir = hf_model_dir(model_id)
    if _looks_like_hf_model_dir(local_dir) and managed_revision_matches(
        local_dir, request
    ):
        verify_snapshot_integrity(local_dir, model_id)
        return str(local_dir)
    cached_dir = hf_cache_model_dir(model_id)
    if cached_dir is not None:
        return str(cached_dir)
    require_pinned_revision(request)
    if request.source == REVISION_UNPINNED and not require_sha256_enabled():
        return model_id
    return str(fetch_pinned_snapshot(request).path)


def _is_gemma4_model_id(model_id: str) -> bool:
    raw = str(model_id or "").lower()
    return bool(re.search(r"gemma[-_/ ]?4|gemma4", raw))


def _local_model_type(path_or_model_id: str) -> Optional[str]:
    raw = str(path_or_model_id or "").strip()
    candidates = []
    explicit = Path(raw).expanduser()
    if raw and explicit.exists():
        candidates.append(explicit / "config.json")
    candidates.append(hf_model_dir(raw) / "config.json")
    for config_path in candidates:
        try:
            if config_path.exists():
                data = json.loads(config_path.read_text(encoding="utf-8"))
                model_type = str(data.get("model_type") or "").strip().lower()
                if model_type:
                    return model_type
        except (OSError, ValueError, TypeError, UnicodeDecodeError) as e:
            print(f"⚠️ Model config read skipped for {config_path}: {e}")
    return None
