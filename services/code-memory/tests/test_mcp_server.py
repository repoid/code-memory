from contextlib import ExitStack
from types import SimpleNamespace
from unittest.mock import AsyncMock, patch

from fastmcp import Client

from code_memory.config import Settings
from code_memory.mcp_server import create_app

TEST_ENV = {
    "DATABASE_URL": "postgresql+asyncpg://u:secret@host/db",
    "REDIS_URL": "redis://host:6379/0",
    "QDRANT_URL": "http://qdrant:6333",
    "EMBEDDING_BASE_URL": "http://unsloth:8000/v1",
    "EMBEDDING_API_KEY": "super-secret-key",
}


def _settings() -> Settings:
    with patch.dict("os.environ", TEST_ENV, clear=False):
        return Settings()


class _FakeClient:
    async def check(self) -> dict[str, bool]:
        return {"ok": True}

    async def close(self) -> None:
        return None


def _patched_dependencies(embeddings: object = None) -> ExitStack:
    import code_memory.application as app_module

    stack = ExitStack()
    stack.enter_context(patch.object(app_module, "PostgresDatabase", return_value=_FakeClient()))
    stack.enter_context(patch.object(app_module, "RedisDatabase", return_value=_FakeClient()))
    stack.enter_context(patch.object(app_module, "QdrantDatabase", return_value=_FakeClient()))
    stack.enter_context(
        patch.object(
            app_module,
            "UnslothEmbeddingProvider",
            return_value=embeddings or _FakeClient(),
        )
    )
    return stack


async def test_stack_info_tool() -> None:
    mcp = create_app(_settings())
    with _patched_dependencies():
        async with Client(mcp) as client:
            result = await client.call_tool("stack_info", {})

    data = result.data if hasattr(result, "data") else result.structured_content
    rendered = str(data)
    assert "super-secret-key" not in rendered
    assert "secret@" not in rendered
    assert data["service"] == "Code Memory"
    assert data["embedding_model"] == "unsloth/Qwen3-Embedding-0.6B"
    assert data["embedding_dimensions"] == 1024
    assert set(data["qdrant_collections"]) == {"code", "memory", "docs"}


async def test_embedding_diagnostic_tool() -> None:
    provider = AsyncMock()
    provider.embed.return_value = SimpleNamespace(
        vectors=[[0.1] * 1024],
        model="unsloth/Qwen3-Embedding-0.6B",
        dimensions=1024,
        token_usage=7,
    )
    mcp = create_app(_settings())
    with _patched_dependencies(embeddings=provider):
        async with Client(mcp) as client:
            result = await client.call_tool("embedding_diagnostic", {})

    data = result.data if hasattr(result, "data") else result.structured_content
    assert data["status"] == "ok"
    assert data["dimensions"] == 1024
    assert data["token_usage"] == 7
    rendered = str(data)
    assert "0.1" not in rendered  # no raw vectors


async def test_embedding_diagnostic_sanitized_error() -> None:
    from code_memory.embeddings import EmbeddingError

    provider = AsyncMock()
    provider.embed.side_effect = EmbeddingError("embedding request timed out")
    mcp = create_app(_settings())
    with _patched_dependencies(embeddings=provider):
        async with Client(mcp) as client:
            result = await client.call_tool("embedding_diagnostic", {})

    data = result.data if hasattr(result, "data") else result.structured_content
    assert data["status"] == "error"
    assert data["error_type"] == "EmbeddingError"
    assert data["message"] == "embedding request timed out"


async def test_embedding_diagnostic_unexpected_error_is_generic() -> None:
    provider = AsyncMock()
    provider.embed.side_effect = ValueError("internal state leaked-secret-value")
    mcp = create_app(_settings())
    with _patched_dependencies(embeddings=provider):
        async with Client(mcp) as client:
            result = await client.call_tool("embedding_diagnostic", {})

    data = result.data if hasattr(result, "data") else result.structured_content
    assert data["status"] == "error"
    assert data["error_type"] == "ValueError"
    assert "leaked-secret-value" not in str(data)
    assert "internal state" not in str(data)


async def test_health_routes() -> None:
    from starlette.testclient import TestClient

    mcp = create_app(_settings())
    with _patched_dependencies(), TestClient(mcp.http_app()) as http:
        live = http.get("/health/live")
        assert live.status_code == 200
        assert live.json()["status"] == "ok"

        ready = http.get("/health/ready")
        # The patched Postgres double exposes no engine, so the startup schema gate
        # is never evaluated; readiness fails closed rather than reporting ok.
        assert ready.status_code == 503
        body = ready.json()
        assert body["status"] == "degraded"
        assert body["schema"]["status"] == "not_evaluated"
        assert set(body["dependencies"]) == {
            "postgres",
            "redis",
            "qdrant",
            "embeddings",
        }
