from __future__ import annotations

import pytest

from latticeai.services.model_errors import ModelRuntimeError
from latticeai.services.model_runtime.download import (
    DEFAULT_HF_ENDPOINT,
    check_download_cancelled,
    clear_download_cancel,
    get_public_mirror_repos,
    has_hf_auth_token,
    is_download_cancelled,
    request_download_cancel,
    resolve_hf_endpoint,
)


def test_cooperative_download_cancel_lifecycle() -> None:
    clear_download_cancel()
    assert not is_download_cancelled("google/embeddinggemma-2")
    request_download_cancel("local_mlx:google/embeddinggemma-2")
    assert is_download_cancelled("google/embeddinggemma-2")
    assert is_download_cancelled("local_mlx:google/embeddinggemma-2")
    with pytest.raises(ModelRuntimeError) as exc_info:
        check_download_cancelled("google/embeddinggemma-2")
    assert exc_info.value.status_code == 499
    clear_download_cancel("google/embeddinggemma-2")
    assert not is_download_cancelled("google/embeddinggemma-2")


def test_hf_auth_token_and_endpoint_resolution() -> None:
    assert has_hf_auth_token({}) is False
    assert has_hf_auth_token({"HF_TOKEN": "   "}) is False
    assert has_hf_auth_token({"HF_TOKEN": "hf_abc123"}) is True
    assert has_hf_auth_token({"HUGGING_FACE_HUB_TOKEN": "hf_xyz"}) is True
    assert has_hf_auth_token({"HUGGINGFACE_TOKEN": "hf_legacy"}) is True
    assert resolve_hf_endpoint({}) == DEFAULT_HF_ENDPOINT
    assert (
        resolve_hf_endpoint({"HF_ENDPOINT": "https://hf-mirror.com/"})
        == "https://hf-mirror.com"
    )
    assert (
        resolve_hf_endpoint({"LATTICEAI_HF_MIRROR": "https://mirror.local"})
        == "https://mirror.local"
    )


def test_public_mirrors_cover_gguf_repos_only() -> None:
    assert get_public_mirror_repos("ggml-org/Qwen3.8-27B-GGUF", "llamacpp") == [
        "unsloth/Qwen3.8-27B-GGUF"
    ]
    assert get_public_mirror_repos("google/embeddinggemma-2", "local_mlx") == []
    assert get_public_mirror_repos("", "local_mlx") == []
