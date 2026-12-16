from contextlib import ExitStack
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
            patch.object(app_module, "STARTUP_DEADLINE_SECONDS", 0.3),
            patch.object(app_module, "STARTUP_RETRY_INTERVAL_SECONDS", 0.01),
            pytest.raises(RuntimeError, match="qdrant"),
        ):
            await application.startup()
    assert application.started is False


async def test_startup_fails_immediately_when_deadline_zero() -> None:
    import code_memory.application as app_module

    checks: list[str] = []

    class RecordingClient(FakeClient):
        def __init__(self, name: str) -> None:
            super().__init__()
            self.name = name

        async def check(self) -> dict[str, bool]:
            checks.append(self.name)
            return {"ok": True}

    with (
        patch.object(app_module, "PostgresDatabase", lambda url: RecordingClient("postgres")),
        patch.object(app_module, "RedisDatabase", lambda url: RecordingClient("redis")),
        patch.object(app_module, "QdrantDatabase", lambda *a, **k: RecordingClient("qdrant")),
        patch.object(
            app_module, "UnslothEmbeddingProvider", lambda **k: RecordingClient("embeddings")
        ),
        patch.object(app_module, "STARTUP_DEADLINE_SECONDS", 0.0),
        pytest.raises(RuntimeError, match="deadline"),
    ):
        application = app_module.Application(_settings())
        await application.startup()

    assert application.started is False
    assert checks == []  # no dependency check started after the deadline expired


async def test_startup_check_timeout_capped_by_remaining_budget() -> None:
    import asyncio
    import time

    import code_memory.application as app_module

    class HangingClient(FakeClient):
        async def check(self) -> dict[str, bool]:
            await asyncio.sleep(30)
            return {"ok": True}

    with (
        patch.object(app_module, "PostgresDatabase", return_value=HangingClient()),
        patch.object(app_module, "RedisDatabase", return_value=FakeClient()),
        patch.object(app_module, "QdrantDatabase", return_value=FakeClient()),
        patch.object(app_module, "UnslothEmbeddingProvider", return_value=FakeClient()),
        # Per-check timeout is far larger than the remaining startup budget;
        # the check must still be cut off by the remaining budget.
        patch.object(app_module, "DEPENDENCY_CHECK_TIMEOUT_SECONDS", 30.0),
        patch.object(app_module, "STARTUP_DEADLINE_SECONDS", 0.25),
        patch.object(app_module, "STARTUP_RETRY_INTERVAL_SECONDS", 0.0),
        pytest.raises(RuntimeError),
    ):
        application = app_module.Application(_settings())
        started = time.monotonic()
        await application.startup()

    assert application.started is False
    assert time.monotonic() - started < 5.0  # far below the 30s per-check timeout


async def test_startup_rounds_cannot_exceed_deadline_by_full_round() -> None:
    import asyncio
    import time

    import code_memory.application as app_module

    class HangingClient(FakeClient):
        async def check(self) -> dict[str, bool]:
            await asyncio.sleep(30)
            return {"ok": True}

    with (
        patch.object(app_module, "PostgresDatabase", return_value=HangingClient()),
        patch.object(app_module, "RedisDatabase", return_value=HangingClient()),
        patch.object(app_module, "QdrantDatabase", return_value=HangingClient()),
        patch.object(app_module, "UnslothEmbeddingProvider", return_value=HangingClient()),
        patch.object(app_module, "DEPENDENCY_CHECK_TIMEOUT_SECONDS", 0.2),
        patch.object(app_module, "STARTUP_DEADLINE_SECONDS", 0.35),
        patch.object(app_module, "STARTUP_RETRY_INTERVAL_SECONDS", 0.0),
        pytest.raises(RuntimeError),
    ):
        application = app_module.Application(_settings())
        started = time.monotonic()
        await application.startup()

    elapsed = time.monotonic() - started
    assert application.started is False
    # Sequential checks must not add one full retry round (4 x 0.2s = 0.8s).
    assert elapsed < 0.6, f"startup overran the deadline by a full round: {elapsed:.2f}s"


async def test_startup_cannot_succeed_after_deadline_expires_during_final_check() -> None:
    import code_memory.application as app_module

    class Clock:
        def __init__(self) -> None:
            self.t = 0.0

        def monotonic(self) -> float:
            return self.t

    class SlowClient(FakeClient):
        def __init__(self, clock: Clock, advance: float) -> None:
            super().__init__()
            self.clock = clock
            self.advance = advance

        async def check(self) -> dict[str, bool]:
            self.clock.t += self.advance  # succeeds, but consumes startup budget
            return {"ok": True}

    clock = Clock()
    with (
        patch.object(app_module, "time", clock),
        patch.object(app_module, "PostgresDatabase", lambda url: SlowClient(clock, 0.4)),
        patch.object(app_module, "RedisDatabase", lambda url: SlowClient(clock, 0.3)),
        patch.object(app_module, "QdrantDatabase", lambda *a, **k: SlowClient(clock, 0.2)),
        patch.object(app_module, "UnslothEmbeddingProvider", lambda **k: SlowClient(clock, 0.3)),
        patch.object(app_module, "DEPENDENCY_CHECK_TIMEOUT_SECONDS", 10.0),
        patch.object(app_module, "STARTUP_DEADLINE_SECONDS", 1.0),
        pytest.raises(RuntimeError, match="deadline"),
    ):
        application = app_module.Application(_settings())
        await application.startup()

    # Every check "succeeded", but the deadline expired during the final one.
    assert application.started is False


class _Clock:
    def __init__(self) -> None:
        self.t = 0.0

    def monotonic(self) -> float:
        return self.t


class _AdvancingClient(FakeClient):
    def __init__(self, clock: _Clock, advance: float, fail: bool = False) -> None:
        super().__init__(fail=fail)
        self.clock = clock
        self.advance = advance

    async def check(self) -> dict[str, bool]:
        self.clock.t += self.advance
        if self.fail:
            raise ConnectionError("dependency not reachable")
        return {"ok": True}


def _patch_startup_clients(clock: _Clock, clients: list[_AdvancingClient]) -> ExitStack:
    import code_memory.application as app_module

    stack = ExitStack()
    stack.enter_context(patch.object(app_module, "time", clock))
    stack.enter_context(patch.object(app_module, "PostgresDatabase", lambda url: clients[0]))
    stack.enter_context(patch.object(app_module, "RedisDatabase", lambda url: clients[1]))
    stack.enter_context(patch.object(app_module, "QdrantDatabase", lambda *a, **k: clients[2]))
    stack.enter_context(
        patch.object(app_module, "UnslothEmbeddingProvider", lambda **k: clients[3])
    )
    stack.enter_context(patch.object(app_module, "DEPENDENCY_CHECK_TIMEOUT_SECONDS", 10.0))
    stack.enter_context(patch.object(app_module, "STARTUP_RETRY_INTERVAL_SECONDS", 0.0))
    return stack


async def test_stale_failure_not_reported_when_round_interrupted() -> None:
    import code_memory.application as app_module

    clock = _Clock()
    # Round 1: embeddings fails; the others pass but consume most of the budget.
    # Round 2 starts past the deadline, so embeddings is never re-checked.
    clients = [
        _AdvancingClient(clock, 0.4),
        _AdvancingClient(clock, 0.3),
        _AdvancingClient(clock, 0.2),
        _AdvancingClient(clock, 0.0, fail=True),
    ]
    with (
        _patch_startup_clients(clock, clients),
        patch.object(app_module, "STARTUP_DEADLINE_SECONDS", 1.0),
        pytest.raises(RuntimeError) as exc_info,
    ):
        application = app_module.Application(_settings())
        await application.startup()

    message = str(exc_info.value)
    assert "unreachable" not in message  # stale embeddings failure not reported
    assert "not verified: redis, qdrant, embeddings" in message
    assert application.started is False


async def test_current_round_failure_reported_accurately_in_incomplete_round() -> None:
    import code_memory.application as app_module

    clock = _Clock()
    # Round 1: postgres fails immediately; embeddings is left unchecked when
    # the deadline expires mid-round.
    clients = [
        _AdvancingClient(clock, 0.0, fail=True),
        _AdvancingClient(clock, 0.3),
        _AdvancingClient(clock, 0.3),
        _AdvancingClient(clock, 0.0),
    ]
    with (
        _patch_startup_clients(clock, clients),
        patch.object(app_module, "STARTUP_DEADLINE_SECONDS", 0.5),
        pytest.raises(RuntimeError) as exc_info,
    ):
        application = app_module.Application(_settings())
        await application.startup()

    message = str(exc_info.value)
    assert "unreachable: postgres" in message
    assert "not verified: embeddings" in message
    assert "deadline" in message
    assert application.started is False


async def test_deadline_expiry_without_failures_reports_incomplete_not_unreachable() -> None:
    import code_memory.application as app_module

    clock = _Clock()
    # All checked dependencies pass; the deadline expires before the last two.
    clients = [
        _AdvancingClient(clock, 0.4),
        _AdvancingClient(clock, 0.2),
        _AdvancingClient(clock, 0.0),
        _AdvancingClient(clock, 0.0),
    ]
    with (
        _patch_startup_clients(clock, clients),
        patch.object(app_module, "STARTUP_DEADLINE_SECONDS", 0.5),
        pytest.raises(RuntimeError) as exc_info,
    ):
        application = app_module.Application(_settings())
        await application.startup()

    message = str(exc_info.value)
    assert "unreachable" not in message
    assert "not verified: qdrant, embeddings" in message
    assert application.started is False


async def test_startup_retries_until_dependency_available_before_deadline() -> None:
    import code_memory.application as app_module

    class EventuallyAvailableClient(FakeClient):
        def __init__(self, fail_until: int) -> None:
            super().__init__()
            self.calls = 0
            self.fail_until = fail_until

        async def check(self) -> dict[str, bool]:
            self.calls += 1
            if self.calls <= self.fail_until:
                raise ConnectionError("not ready yet")
            return {"ok": True}

    flaky = EventuallyAvailableClient(fail_until=2)
    with (
        patch.object(app_module, "PostgresDatabase", return_value=FakeClient()),
        patch.object(app_module, "RedisDatabase", return_value=FakeClient()),
        patch.object(app_module, "QdrantDatabase", return_value=flaky),
        patch.object(app_module, "UnslothEmbeddingProvider", return_value=FakeClient()),
        patch.object(app_module, "STARTUP_DEADLINE_SECONDS", 5.0),
        patch.object(app_module, "STARTUP_RETRY_INTERVAL_SECONDS", 0.01),
    ):
        application = app_module.Application(_settings())
        await application.startup()

    assert application.started is True
    assert flaky.calls == 3
    await application.shutdown()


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
