from types import SimpleNamespace
from unittest.mock import AsyncMock, patch

import pytest

from code_memory.embeddings.base import EmbeddingResult
from code_memory.embeddings.unsloth import EmbeddingError, UnslothEmbeddingProvider

VALID_VECTOR = [0.1] * 1024


def _provider() -> UnslothEmbeddingProvider:
    with patch("code_memory.embeddings.unsloth.AsyncOpenAI"):
        return UnslothEmbeddingProvider(
            base_url="http://unsloth:8000/v1",
            model="unsloth/Qwen3-Embedding-0.6B",
            api_key="test-key",
        )


def _response(vectors: list[list[float]], total_tokens: int | None = 12) -> SimpleNamespace:
    return SimpleNamespace(
        data=[SimpleNamespace(embedding=v) for v in vectors],
        model="unsloth/Qwen3-Embedding-0.6B",
        usage=SimpleNamespace(total_tokens=total_tokens) if total_tokens else None,
    )


async def test_embed_formats_request_and_validates_response() -> None:
    provider = _provider()
    provider._client = AsyncMock()
    provider._client.embeddings.create.return_value = _response([VALID_VECTOR, VALID_VECTOR])

    result = await provider.embed(["hello", "world"])

    kwargs = provider._client.embeddings.create.call_args.kwargs
    assert kwargs["model"] == "unsloth/Qwen3-Embedding-0.6B"
    assert kwargs["input"] == ["hello", "world"]
    assert isinstance(result, EmbeddingResult)
    assert len(result.vectors) == 2
    assert result.dimensions == 1024
    assert result.token_usage == 12
    await provider.close()


async def test_embed_rejects_wrong_dimension() -> None:
    provider = _provider()
    provider._client = AsyncMock()
    provider._client.embeddings.create.return_value = _response([[0.1] * 512])

    with pytest.raises(EmbeddingError, match="dimensions"):
        await provider.embed(["hello"])


async def test_embed_rejects_empty_vector() -> None:
    provider = _provider()
    provider._client = AsyncMock()
    provider._client.embeddings.create.return_value = _response([[]])

    with pytest.raises(EmbeddingError, match="empty"):
        await provider.embed(["hello"])


async def test_embed_rejects_count_mismatch() -> None:
    provider = _provider()
    provider._client = AsyncMock()
    provider._client.embeddings.create.return_value = _response([VALID_VECTOR])

    with pytest.raises(EmbeddingError, match="for 2 inputs"):
        await provider.embed(["a", "b"])


async def test_embed_rejects_empty_input() -> None:
    provider = _provider()
    with pytest.raises(EmbeddingError):
        await provider.embed([])


async def test_embed_handles_api_errors_without_leaking_key() -> None:
    import httpx
    import openai

    provider = _provider()
    provider._client = AsyncMock()
    request = httpx.Request("POST", "http://unsloth:8000/v1/embeddings")
    response = httpx.Response(401, request=request)
    provider._client.embeddings.create.side_effect = openai.APIStatusError(
        "bad",
        response=response,  # type: ignore[arg-type]
        body=None,
    )

    with pytest.raises(EmbeddingError) as exc_info:
        await provider.embed(["hello"])
    assert "test-key" not in str(exc_info.value)
    assert "401" in str(exc_info.value)


async def test_embed_handles_timeout() -> None:
    import httpx
    import openai

    provider = _provider()
    provider._client = AsyncMock()
    request = httpx.Request("POST", "http://unsloth:8000/v1/embeddings")
    provider._client.embeddings.create.side_effect = openai.APITimeoutError(
        request  # type: ignore[arg-type]
    )

    with pytest.raises(EmbeddingError, match="timed out"):
        await provider.embed(["hello"])


async def test_check_uses_model_list_not_embeddings() -> None:
    provider = _provider()
    provider._client = AsyncMock()
    provider._client.models.list.return_value = SimpleNamespace(
        data=[SimpleNamespace(id="unsloth/Qwen3-Embedding-0.6B")]
    )

    result = await provider.check()

    assert result == {"models_available": True, "model_count": 1}
    provider._client.embeddings.create.assert_not_called()
    await provider.close()
