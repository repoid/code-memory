from unittest.mock import AsyncMock, patch

import pytest

from code_memory.database.postgres import PostgresDatabase
from code_memory.database.redis import RedisDatabase
from code_memory.database.qdrant import QdrantDatabase


async def test_postgres_check_success():
    with patch("code_memory.database.postgres.create_async_engine") as mock_factory:
        engine = AsyncMock()
        mock_factory.return_value = engine
        connection = AsyncMock()
        engine.connect.return_value.__aenter__.return_value = connection

        db = PostgresDatabase("postgresql+asyncpg://x:y@host/db")
        await db.check()

        connection.execute.assert_awaited_once()
        await db.close()
        engine.dispose.assert_awaited_once()


async def test_postgres_check_failure_propagates():
    with patch("code_memory.database.postgres.create_async_engine") as mock_factory:
        engine = AsyncMock()
        engine.connect.side_effect = OSError("connection refused")
        mock_factory.return_value = engine

        db = PostgresDatabase("postgresql+asyncpg://x:y@host/db")
        with pytest.raises(OSError):
            await db.check()


async def test_redis_check_success():
    with patch("code_memory.database.redis.from_url") as mock_factory:
        client = AsyncMock()
        client.ping.return_value = True
        mock_factory.return_value = client

        db = RedisDatabase("redis://localhost:6379/0")
        await db.check()

        client.ping.assert_awaited_once()
        await db.close()
        client.aclose.assert_awaited_once()


async def test_redis_check_no_pong():
    with patch("code_memory.database.redis.from_url") as mock_factory:
        client = AsyncMock()
        client.ping.return_value = False
        mock_factory.return_value = client

        db = RedisDatabase("redis://localhost:6379/0")
        with pytest.raises(RuntimeError):
            await db.check()


async def test_qdrant_check_reports_collection_status():
    with patch("code_memory.database.qdrant.AsyncQdrantClient") as mock_client:
        from qdrant_client.http.exceptions import UnexpectedResponse

        client = AsyncMock()
        mock_client.return_value = client
        client.get_collection.side_effect = UnexpectedResponse(
            response=AsyncMock(status_code=404),
            body=b"{}",
            content_type="application/json",
        )

        db = QdrantDatabase("http://qdrant:6333", collections=("code_chunks",))
        result = await db.check()

        assert result == {"collections": {"code_chunks": "missing"}}
        client.get_collections.assert_awaited_once()
        await db.close()
        client.close.assert_awaited_once()


async def test_qdrant_check_unreachable():
    with patch("code_memory.database.qdrant.AsyncQdrantClient") as mock_client:
        client = AsyncMock()
        client.get_collections.side_effect = OSError("unreachable")
        mock_client.return_value = client

        db = QdrantDatabase("http://qdrant:6333")
        with pytest.raises(OSError):
            await db.check()