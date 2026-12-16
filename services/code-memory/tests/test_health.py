from unittest.mock import patch

import pytest

from code_memory.application import Application
from code_memory.config import Settings
from code_memory.health import HealthChecker

TEST_ENV = {
    "DATABASE_URL": "postgresql+asyncpg://u:p@host/db",
    "REDIS_URL": "redis://host:6379/0",
    "QDRANT_URL": "http://qdrant:6333",
    "EMBEDDING_BASE_URL": "http://unsloth:8000/v1",
}


def _settings() -> Settings:
    with patch.dict("os.environ", TEST_ENV, clear=False):
        return Settings()


class FakeClient:
    def __init__(self, fail: bool = False) -> None:
        self.fail = fail

    async def check(self) -> dict[str, bool]:
        if self.fail:
            raise ConnectionError("postgresql://user:secret@host unreachable")
        return {"ok": True}

    async def close(self) -> None:
        return None


def test_liveness() -> None:
    checker = HealthChecker()
    assert checker.liveness()["status"] == "ok"


async def test_readiness_all_ok() -> None:
    checker = HealthChecker(
        postgres=FakeClient(), redis=FakeClient(), qdrant=FakeClient(), embeddings=FakeClient()
    )
    report = await checker.readiness()
    assert report["status"] == "ok"
    assert set(report["dependencies"]) == {"postgres", "redis", "qdrant", "embeddings"}


async def test_readiness_partial_failure_degrades_and_sanitizes() -> None:
    checker = HealthChecker(
        postgres=FakeClient(),
        redis=FakeClient(fail=True),
        qdrant=FakeClient(),
        embeddings=FakeClient(),
    )
    report = await checker.readiness()
    assert report["status"] == "degraded"
    assert report["dependencies"]["redis"]["status"] == "error"
    message = report["dependencies"]["redis"]["error"]["message"]
    assert "secret" not in message
    assert "***" in message


async def test_startup_fails_when_dependency_unreachable() -> None:
    import code_memory.application as app_module

    with (
        patch.object(app_module, "PostgresDatabase", return_value=FakeClient()),
        patch.object(app_module, "RedisDatabase", return_value=FakeClient()),
        patch.object(app_module, "QdrantDatabase", return_value=FakeClient(fail=True)),
        patch.object(app_module, "UnslothEmbeddingProvider", return_value=FakeClient()),
    ):
        application = app_module.Application(_settings())
        with (
            patch.object(app_module, "STARTUP_DEADLINE_SECONDS", 0.0),
            patch.object(app_module, "STARTUP_RETRY_INTERVAL_SECONDS", 0.0),
            pytest.raises(RuntimeError, match="qdrant"),
        ):
            await application.startup()
    assert application.started is False


async def test_startup_check_timeout_is_bounded() -> None:
    import asyncio

    import code_memory.application as app_module

    closed: list[str] = []

    class HangingClient(FakeClient):
        def __init__(self, name: str) -> None:
            super().__init__()
            self.name = name

        async def check(self) -> dict[str, bool]:
            await asyncio.sleep(30)
            return {"ok": True}

        async def close(self) -> None:
            closed.append(self.name)

    with (
        patch.object(app_module, "PostgresDatabase", lambda url: HangingClient("postgres")),
        patch.object(app_module, "RedisDatabase", lambda url: HangingClient("redis")),
        patch.object(app_module, "QdrantDatabase", lambda *a, **k: HangingClient("qdrant")),
        patch.object(
            app_module, "UnslothEmbeddingProvider", lambda **k: HangingClient("embeddings")
        ),
        patch.object(app_module, "DEPENDENCY_CHECK_TIMEOUT_SECONDS", 0.05),
        patch.object(app_module, "STARTUP_RETRY_INTERVAL_SECONDS", 0.0),
        patch.object(app_module, "STARTUP_DEADLINE_SECONDS", 0.3),
        pytest.raises(RuntimeError, match="unreachable"),
    ):
        application = app_module.Application(_settings())
        await application.startup()

    assert application.started is False
    assert set(closed) == {"postgres", "redis", "qdrant", "embeddings"}


async def test_startup_cancellation_closes_partial_clients() -> None:
    import asyncio

    import code_memory.application as app_module

    closed: list[str] = []

    class CancellingClient(FakeClient):
        def __init__(self, name: str) -> None:
            super().__init__()
            self.name = name

        async def check(self) -> dict[str, bool]:
            raise asyncio.CancelledError

        async def close(self) -> None:
            closed.append(self.name)

    with (
        patch.object(app_module, "PostgresDatabase", lambda url: CancellingClient("postgres")),
        patch.object(app_module, "RedisDatabase", lambda url: CancellingClient("redis")),
        patch.object(app_module, "QdrantDatabase", lambda *a, **k: CancellingClient("qdrant")),
        patch.object(
            app_module, "UnslothEmbeddingProvider", lambda **k: CancellingClient("embeddings")
        ),
    ):
        application = app_module.Application(_settings())
        with pytest.raises(asyncio.CancelledError):
            await application.startup()

    assert application.started is False
    assert set(closed) == {"postgres", "redis", "qdrant", "embeddings"}


async def test_startup_and_shutdown_order() -> None:
    import code_memory.application as app_module

    closed: list[str] = []

    class TrackingClient(FakeClient):
        def __init__(self, name: str) -> None:
            super().__init__()
            self.name = name

        async def close(self) -> None:
            closed.append(self.name)

    with (
        patch.object(app_module, "PostgresDatabase", lambda url: TrackingClient("postgres")),
        patch.object(app_module, "RedisDatabase", lambda url: TrackingClient("redis")),
        patch.object(app_module, "QdrantDatabase", lambda *a, **k: TrackingClient("qdrant")),
        patch.object(
            app_module, "UnslothEmbeddingProvider", lambda **k: TrackingClient("embeddings")
        ),
    ):
        application = app_module.Application(_settings())
        await application.startup()
        assert application.started
        await application.shutdown()

    assert closed == ["embeddings", "qdrant", "redis", "postgres"]
    assert application.started is False


async def test_stack_info_has_no_secrets() -> None:
    application = await _started_application()
    info = application.stack_info()
    rendered = str(info)
    for secret in ("secret", "u:p@", "test-key", "DATABASE_URL"):
        assert secret not in rendered
    assert info["embedding_model"] == "unsloth/Qwen3-Embedding-0.6B"
    assert info["embedding_dimensions"] == 1024


async def _started_application() -> Application:
    import code_memory.application as app_module

    with (
        patch.object(app_module, "PostgresDatabase", return_value=FakeClient()),
        patch.object(app_module, "RedisDatabase", return_value=FakeClient()),
        patch.object(app_module, "QdrantDatabase", return_value=FakeClient()),
        patch.object(app_module, "UnslothEmbeddingProvider", return_value=FakeClient()),
    ):
        application = app_module.Application(_settings())
        await application.startup()
    return application
