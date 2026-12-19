"""Schema compatibility gate tests (CM-02-M2 Step 8).

Unit tests cover the gate, the cached diagnostics and the operation guard.
Integration tests run against real PostgreSQL scratch databases, including the
unmigrated, empty-revision and mismatched-revision cases. Synthetic identifiers
only; no credentials appear in assertions.
"""

import asyncio
import uuid
from collections.abc import AsyncIterator
from contextlib import ExitStack
from typing import Any
from unittest.mock import AsyncMock, patch

import pytest
from sqlalchemy import text
from sqlalchemy.engine import make_url
from sqlalchemy.ext.asyncio import AsyncEngine, create_async_engine

from code_memory.application import Application
from code_memory.config import Settings
from code_memory.database.schema import (
    EXPECTED_SCHEMA_REVISION,
    REASON_CHECK_ERROR,
    REASON_COMPATIBLE,
    REASON_MISMATCH,
    REASON_MISSING_REVISION,
    REASON_MISSING_TABLE,
    REASON_MULTIPLE_REVISIONS,
    STATUS_COMPATIBLE,
    STATUS_INCOMPATIBLE,
    STATUS_NOT_EVALUATED,
    SchemaGate,
    SchemaIncompatibleError,
)
from code_memory.health import HealthChecker

TEST_ENV = {
    "DATABASE_URL": "postgresql+asyncpg://u:secret@host/db",
    "REDIS_URL": "redis://host:6379/0",
    "QDRANT_URL": "http://qdrant:6333",
    "EMBEDDING_BASE_URL": "http://unsloth:8000/v1",
    "EMBEDDING_API_KEY": "super-secret-key",
}

WRONG_REVISION = "9999_future_revision"


class _Scalar:
    def __init__(self, value: Any) -> None:
        self._value = value

    def scalar_one(self) -> Any:
        return self._value


class _Rows:
    def __init__(self, rows: list[tuple[Any, ...]]) -> None:
        self._rows = rows

    def all(self) -> list[tuple[Any, ...]]:
        return self._rows


class _FakeConnection:
    def __init__(self, results: list[Any]) -> None:
        self._results = list(results)
        self.statements: list[str] = []

    async def execute(self, statement: Any) -> Any:
        self.statements.append(str(statement))
        return self._results.pop(0)


class _FakeContext:
    def __init__(self, connection: _FakeConnection) -> None:
        self._connection = connection

    async def __aenter__(self) -> _FakeConnection:
        return self._connection

    async def __aexit__(self, *args: object) -> None:
        return None


class _FakeEngine:
    """Engine double whose connect() either succeeds with canned results or raises."""

    def __init__(self, results: list[Any] | None = None, error: Exception | None = None) -> None:
        self._results = results if results is not None else []
        self._error = error
        self.connects = 0

    def connect(self) -> Any:
        self.connects += 1
        if self._error is not None:
            raise self._error
        return _FakeContext(_FakeConnection(self._results))


class _HangingContext:
    async def __aenter__(self) -> _FakeConnection:
        await asyncio.sleep(30)
        return _FakeConnection([])

    async def __aexit__(self, *args: object) -> None:
        return None


class HangingEngine:
    def connect(self) -> Any:
        return _HangingContext()


class _CountingEngine:
    """Wraps a real engine and counts connect() calls to prove the result is cached."""

    def __init__(self, engine: AsyncEngine) -> None:
        self._engine = engine
        self.connects = 0

    def connect(self) -> Any:
        self.connects += 1
        return self._engine.connect()


class _FakeClient:
    def __init__(self) -> None:
        self.client = None

    async def check(self) -> dict[str, bool]:
        return {"ok": True}

    async def close(self) -> None:
        return None


def _settings(database_url: str = TEST_ENV["DATABASE_URL"]) -> Settings:
    env = dict(TEST_ENV)
    env["DATABASE_URL"] = database_url
    with patch.dict("os.environ", env, clear=False):
        return Settings()


async def _protected_operation(gate: SchemaGate, executed: list[str]) -> str:
    """Stand-in for a future database-dependent MCP handler or service call."""
    gate.require_compatible()
    executed.append("select")
    return "executed"


# --- Unit: gate outcomes -----------------------------------------------------


def test_expected_revision_is_pinned_by_the_application() -> None:
    assert EXPECTED_SCHEMA_REVISION == "0001_baseline"
    # No environment variable may silently redefine which schema is compatible.
    assert not [name for name in Settings.model_fields if "revision" in name or "schema" in name]
    assert SchemaGate().expected_revision == EXPECTED_SCHEMA_REVISION


async def test_compatible_revision_is_detected() -> None:
    engine = _FakeEngine([_Scalar(1), _Rows([(EXPECTED_SCHEMA_REVISION,)])])
    diagnostic = await SchemaGate().evaluate(engine)

    assert diagnostic.status == STATUS_COMPATIBLE
    assert diagnostic.reason == REASON_COMPATIBLE
    assert diagnostic.compatible
    assert diagnostic.expected_revision == EXPECTED_SCHEMA_REVISION
    assert diagnostic.actual_revision == EXPECTED_SCHEMA_REVISION
    assert engine.connects == 1


async def test_missing_revision_table_is_reported() -> None:
    engine = _FakeEngine([_Scalar(None)])
    diagnostic = await SchemaGate().evaluate(engine)

    assert diagnostic.status == STATUS_INCOMPATIBLE
    assert diagnostic.reason == REASON_MISSING_TABLE
    assert diagnostic.actual_revision is None
    assert not diagnostic.compatible
    assert engine.connects == 1


async def test_empty_revision_table_is_reported() -> None:
    engine = _FakeEngine([_Scalar(1), _Rows([])])
    diagnostic = await SchemaGate().evaluate(engine)

    assert diagnostic.reason == REASON_MISSING_REVISION
    assert diagnostic.status == STATUS_INCOMPATIBLE


async def test_mismatched_revision_reports_expected_and_actual() -> None:
    engine = _FakeEngine([_Scalar(1), _Rows([(WRONG_REVISION,)])])
    diagnostic = await SchemaGate().evaluate(engine)

    assert diagnostic.reason == REASON_MISMATCH
    assert diagnostic.actual_revision == WRONG_REVISION
    assert diagnostic.expected_revision == EXPECTED_SCHEMA_REVISION


async def test_multiple_revisions_including_the_expected_one_are_incompatible() -> None:
    # Deliberately unordered: no row may stand in for the schema state.
    engine = _FakeEngine([_Scalar(1), _Rows([(WRONG_REVISION,), (EXPECTED_SCHEMA_REVISION,)])])
    diagnostic = await SchemaGate().evaluate(engine)

    assert diagnostic.status == STATUS_INCOMPATIBLE
    assert diagnostic.reason == REASON_MULTIPLE_REVISIONS
    assert not diagnostic.compatible
    assert diagnostic.actual_revision is None
    assert diagnostic.actual_revisions == (WRONG_REVISION, EXPECTED_SCHEMA_REVISION)


async def test_multiple_revisions_without_the_expected_one_are_incompatible() -> None:
    engine = _FakeEngine([_Scalar(1), _Rows([(WRONG_REVISION,), (f"0002_{WRONG_REVISION}",)])])
    diagnostic = await SchemaGate().evaluate(engine)

    assert diagnostic.status == STATUS_INCOMPATIBLE
    assert diagnostic.reason == REASON_MULTIPLE_REVISIONS
    assert not diagnostic.compatible
    assert EXPECTED_SCHEMA_REVISION not in (diagnostic.actual_revisions or ())


async def test_multiple_revisions_are_reported_without_secrets() -> None:
    engine = _FakeEngine([_Scalar(1), _Rows([(WRONG_REVISION,), (EXPECTED_SCHEMA_REVISION,)])])
    diagnostic = await SchemaGate().evaluate(engine)

    rendered = str(diagnostic.as_dict()) + diagnostic.describe()
    assert "secret" not in rendered
    assert "postgresql://" not in rendered


async def test_check_error_is_sanitized() -> None:
    engine = _FakeEngine(error=OSError("postgresql://user:secret@host/db refused"))
    diagnostic = await SchemaGate().evaluate(engine)

    assert diagnostic.reason == REASON_CHECK_ERROR
    assert diagnostic.status == STATUS_INCOMPATIBLE
    assert diagnostic.error_type == "OSError"
    rendered = str(diagnostic.as_dict())
    assert "secret" not in rendered
    assert "postgresql://" not in rendered
    assert "refused" not in rendered


async def test_check_timeout_is_reported_as_check_error() -> None:
    diagnostic = await SchemaGate().evaluate(HangingEngine(), timeout=0.05)
    assert diagnostic.reason == REASON_CHECK_ERROR
    assert diagnostic.error_type == "TimeoutError"


# --- Unit: operation guard ---------------------------------------------------


async def test_guard_rejects_incompatible_schema_before_sql() -> None:
    gate = SchemaGate()
    await gate.evaluate(_FakeEngine([_Scalar(1), _Rows([(WRONG_REVISION,)])]))

    executed: list[str] = []
    with pytest.raises(SchemaIncompatibleError) as exc_info:
        await _protected_operation(gate, executed)

    assert executed == []  # no protected SQL ran before the rejection
    assert exc_info.value.diagnostic.actual_revision == WRONG_REVISION
    assert exc_info.value.diagnostic.expected_revision == EXPECTED_SCHEMA_REVISION
    assert exc_info.value.diagnostic.reason == REASON_MISMATCH
    assert "secret" not in str(exc_info.value)


async def test_guard_rejects_when_the_gate_was_never_evaluated() -> None:
    executed: list[str] = []
    with pytest.raises(SchemaIncompatibleError):
        await _protected_operation(SchemaGate(), executed)
    assert executed == []


async def test_guard_permits_compatible_schema() -> None:
    gate = SchemaGate()
    await gate.evaluate(_FakeEngine([_Scalar(1), _Rows([(EXPECTED_SCHEMA_REVISION,)])]))

    executed: list[str] = []
    assert await _protected_operation(gate, executed) == "executed"
    assert executed == ["select"]


# --- Unit: health reporting --------------------------------------------------


async def test_readiness_reports_incompatible_schema_and_stays_degraded() -> None:
    gate = SchemaGate()
    await gate.evaluate(_FakeEngine([_Scalar(1), _Rows([(WRONG_REVISION,)])]))

    checker = HealthChecker(postgres=_FakeClient(), schema=gate)
    report = await checker.readiness()

    assert report["status"] == "degraded"
    assert report["dependencies"]["postgres"]["status"] == "ok"
    assert report["schema"]["reason"] == REASON_MISMATCH
    assert report["schema"]["actual_revision"] == WRONG_REVISION
    assert "secret" not in str(report["schema"])


async def test_readiness_reports_compatible_schema() -> None:
    gate = SchemaGate()
    await gate.evaluate(_FakeEngine([_Scalar(1), _Rows([(EXPECTED_SCHEMA_REVISION,)])]))

    report = await HealthChecker(postgres=_FakeClient(), schema=gate).readiness()
    assert report["status"] == "ok"
    assert report["schema"]["status"] == STATUS_COMPATIBLE


async def test_readiness_fails_closed_when_the_gate_was_never_evaluated() -> None:
    checker = HealthChecker(postgres=_FakeClient(), schema=SchemaGate())
    report = await checker.readiness()

    assert report["status"] == "degraded"  # an unverified schema is not ready
    assert report["dependencies"]["postgres"]["status"] == "ok"
    assert report["schema"]["status"] == STATUS_NOT_EVALUATED
    assert report["schema"]["reason"] == STATUS_NOT_EVALUATED
    assert report["schema"]["expected_revision"] == EXPECTED_SCHEMA_REVISION
    assert "actual_revision" not in report["schema"]


async def test_readiness_reports_multiple_revisions_as_degraded() -> None:
    gate = SchemaGate()
    await gate.evaluate(
        _FakeEngine([_Scalar(1), _Rows([(WRONG_REVISION,), (EXPECTED_SCHEMA_REVISION,)])])
    )

    report = await HealthChecker(postgres=_FakeClient(), schema=gate).readiness()

    assert report["status"] == "degraded"
    assert report["schema"]["reason"] == REASON_MULTIPLE_REVISIONS
    assert report["schema"]["actual_revisions"] == [WRONG_REVISION, EXPECTED_SCHEMA_REVISION]
    assert "actual_revision" not in report["schema"]


async def test_readiness_without_a_gate_keeps_the_existing_contract() -> None:
    report = await HealthChecker(postgres=_FakeClient()).readiness()

    assert report["status"] == "ok"
    assert "schema" not in report


async def test_application_without_an_evaluated_gate_reports_degraded() -> None:
    application = Application(_settings())
    report = await application.health_checker().readiness()

    assert application.schema.evaluated is False
    assert report["status"] == "degraded"
    assert report["schema"]["status"] == STATUS_NOT_EVALUATED
    assert report["schema"]["expected_revision"] == EXPECTED_SCHEMA_REVISION

    with pytest.raises(SchemaIncompatibleError):
        application.require_schema()


async def test_liveness_ignores_schema_state() -> None:
    gate = SchemaGate()
    await gate.evaluate(_FakeEngine(error=OSError("down")))
    assert HealthChecker(schema=gate).liveness()["status"] == "ok"
    assert HealthChecker(schema=SchemaGate()).liveness()["status"] == "ok"


# --- Integration: real PostgreSQL -------------------------------------------


async def _create_database(admin_url: str, name: str) -> str:
    engine = create_async_engine(make_url(admin_url), isolation_level="AUTOCOMMIT")
    try:
        async with engine.connect() as conn:
            await conn.execute(text(f'CREATE DATABASE "{name}"'))
    finally:
        await engine.dispose()
    return make_url(admin_url).set(database=name).render_as_string(hide_password=False)


async def _drop_database(admin_url: str, name: str) -> None:
    url = make_url(admin_url).set(database="postgres")
    engine = create_async_engine(url, isolation_level="AUTOCOMMIT")
    try:
        async with engine.connect() as conn:
            await conn.execute(text(f'DROP DATABASE IF EXISTS "{name}" WITH (FORCE)'))
    finally:
        await engine.dispose()


@pytest.fixture
async def unmigrated_database_url(admin_database_url: str) -> AsyncIterator[str]:
    """A dedicated database with no Code Memory schema at all."""
    name = f"code_memory_unmigrated_{uuid.uuid4().hex[:12]}"
    url = await _create_database(admin_database_url, name)
    try:
        yield url
    finally:
        await _drop_database(admin_database_url, name)


def _patch_runtime_dependencies() -> ExitStack:
    import code_memory.application as app_module

    stack = ExitStack()
    stack.enter_context(patch.object(app_module, "RedisDatabase", return_value=_FakeClient()))
    stack.enter_context(patch.object(app_module, "QdrantDatabase", return_value=_FakeClient()))
    stack.enter_context(
        patch.object(app_module, "UnslothEmbeddingProvider", return_value=_FakeClient())
    )
    stack.enter_context(
        patch.object(app_module, "ensure_collections", new=AsyncMock(return_value={}))
    )
    return stack


class _PostgresWithEngine(_FakeClient):
    """Postgres double exposing an engine, as the real PostgresDatabase does."""

    def __init__(self, engine: Any) -> None:
        super().__init__()
        self.engine = engine


async def _started(settings: Settings, postgres_engine: Any) -> Application:
    """Start a real Application against a real engine double or the real client."""
    import code_memory.application as app_module

    postgres = _FakeClient() if postgres_engine is None else _PostgresWithEngine(postgres_engine)
    with (
        _patch_runtime_dependencies(),
        patch.object(app_module, "PostgresDatabase", return_value=postgres),
    ):
        application = Application(settings)
        await application.startup()
    return application


async def test_integration_compatible_database_passes_the_gate(
    scratch_database_url: str,
) -> None:
    engine = create_async_engine(scratch_database_url)
    try:
        diagnostic = await SchemaGate().evaluate(engine)
    finally:
        await engine.dispose()

    assert diagnostic.compatible
    assert diagnostic.actual_revision == EXPECTED_SCHEMA_REVISION

    application = await _started(
        _settings(scratch_database_url), create_async_engine(scratch_database_url)
    )
    try:
        assert application.started
        application.require_schema()  # must not raise
        report = await application.health_checker().readiness()
        assert report["status"] == "ok"
        assert report["schema"]["reason"] == REASON_COMPATIBLE
        assert application.stack_info()["schema"]["status"] == STATUS_COMPATIBLE
    finally:
        await application.shutdown()


async def test_integration_missing_revision_table_keeps_service_available(
    unmigrated_database_url: str,
) -> None:
    engine = create_async_engine(unmigrated_database_url)
    application = await _started(_settings(unmigrated_database_url), engine)

    try:
        assert application.started is True  # no crash, no restart loop
        assert application.schema.compatible is False
        assert application.schema.evaluated
        diagnostic = application.schema.diagnostic
        assert diagnostic is not None
        assert diagnostic.reason == REASON_MISSING_TABLE
        assert diagnostic.actual_revision is None

        assert application.health_checker().liveness()["status"] == "ok"

        report = await application.health_checker().readiness()
        assert report["status"] == "degraded"
        assert report["schema"]["reason"] == REASON_MISSING_TABLE
        assert report["schema"]["expected_revision"] == EXPECTED_SCHEMA_REVISION
        assert "actual_revision" not in report["schema"]

        with pytest.raises(SchemaIncompatibleError):
            application.require_schema()

        rendered = application.stack_info()
        assert rendered["schema"]["reason"] == REASON_MISSING_TABLE
        assert "secret" not in str(rendered)
    finally:
        await application.shutdown()
        await engine.dispose()


async def _snapshot_revisions(engine: AsyncEngine) -> list[str]:
    async with engine.connect() as conn:
        rows = (await conn.execute(text("SELECT version_num FROM alembic_version"))).all()
    return [str(row[0]) for row in rows]


async def _restore_revisions(engine: AsyncEngine, revisions: list[str]) -> None:
    """The scratch database is shared by every test in the session."""
    async with engine.begin() as conn:
        await conn.execute(text("DELETE FROM alembic_version"))
        for revision in revisions:
            await conn.execute(
                text("INSERT INTO alembic_version (version_num) VALUES (:revision)"),
                {"revision": revision},
            )


async def test_integration_empty_revision_table_reports_missing_revision(
    db_engine: AsyncEngine,
) -> None:
    url = db_engine.url.render_as_string(hide_password=False)
    saved = await _snapshot_revisions(db_engine)
    async with db_engine.begin() as conn:
        await conn.execute(text("DELETE FROM alembic_version"))

    engine = create_async_engine(url)
    try:
        diagnostic = await SchemaGate().evaluate(engine)
        assert diagnostic.reason == REASON_MISSING_REVISION
        assert diagnostic.status == STATUS_INCOMPATIBLE
    finally:
        await engine.dispose()
        await _restore_revisions(db_engine, saved)


async def test_integration_mismatched_revision_reports_both_revisions(
    db_engine: AsyncEngine,
) -> None:
    url = db_engine.url.render_as_string(hide_password=False)
    saved = await _snapshot_revisions(db_engine)
    async with db_engine.begin() as conn:
        await conn.execute(
            text("UPDATE alembic_version SET version_num = :revision"), {"revision": WRONG_REVISION}
        )

    engine = create_async_engine(url)
    try:
        diagnostic = await SchemaGate().evaluate(engine)
        assert diagnostic.reason == REASON_MISMATCH
        assert diagnostic.actual_revision == WRONG_REVISION
        assert diagnostic.expected_revision == EXPECTED_SCHEMA_REVISION
    finally:
        await engine.dispose()

    try:
        application = await _started(_settings(url), create_async_engine(url))
        try:
            assert application.started is True
            assert application.schema.compatible is False
            report = await application.health_checker().readiness()
            assert report["status"] == "degraded"
            assert report["schema"]["actual_revision"] == WRONG_REVISION
        finally:
            await application.shutdown()
    finally:
        await _restore_revisions(db_engine, saved)


async def test_integration_multiple_revisions_are_incompatible(db_engine: AsyncEngine) -> None:
    """Two current heads are ambiguous even when one row matches the pin."""
    url = db_engine.url.render_as_string(hide_password=False)
    saved = await _snapshot_revisions(db_engine)
    async with db_engine.begin() as conn:
        await conn.execute(
            text("INSERT INTO alembic_version (version_num) VALUES (:revision)"),
            {"revision": WRONG_REVISION},
        )

    try:
        engine = create_async_engine(url)
        try:
            diagnostic = await SchemaGate().evaluate(engine)
            assert diagnostic.status == STATUS_INCOMPATIBLE
            assert diagnostic.reason == REASON_MULTIPLE_REVISIONS
            assert diagnostic.actual_revision is None
            assert diagnostic.actual_revisions is not None
            assert EXPECTED_SCHEMA_REVISION in diagnostic.actual_revisions
            assert len(diagnostic.actual_revisions) == 2
        finally:
            await engine.dispose()

        application = await _started(_settings(url), create_async_engine(url))
        try:
            assert application.started is True
            assert application.schema.compatible is False
            assert application.health_checker().liveness()["status"] == "ok"

            report = await application.health_checker().readiness()
            assert report["status"] == "degraded"
            assert report["schema"]["reason"] == REASON_MULTIPLE_REVISIONS
            assert report["schema"]["actual_revisions"] == [
                EXPECTED_SCHEMA_REVISION,
                WRONG_REVISION,
            ]

            with pytest.raises(SchemaIncompatibleError):
                application.require_schema()
        finally:
            await application.shutdown()
    finally:
        await _restore_revisions(db_engine, saved)


async def test_integration_check_error_keeps_service_available() -> None:
    """An unreadable revision table does not crash the service."""
    engine = create_async_engine("postgresql+asyncpg://code_memory:secret@127.0.0.1:1/nope")
    application = await _started(_settings(), engine)

    try:
        assert application.started is True
        assert application.schema.compatible is False
        diagnostic = application.schema.diagnostic
        assert diagnostic is not None
        assert diagnostic.reason == REASON_CHECK_ERROR
        assert diagnostic.error_type is not None
        assert "secret" not in str(application.stack_info())

        report = await application.health_checker().readiness()
        assert report["status"] == "degraded"
        assert report["schema"]["reason"] == REASON_CHECK_ERROR

        with pytest.raises(SchemaIncompatibleError):
            application.require_schema()
    finally:
        await application.shutdown()
        await engine.dispose()


async def test_integration_cached_result_is_not_re_queried(
    scratch_database_url: str,
) -> None:
    engine = create_async_engine(scratch_database_url)
    counting = _CountingEngine(engine)
    try:
        gate = SchemaGate()
        await gate.evaluate(counting)
        assert counting.connects == 1

        checker = HealthChecker(postgres=_FakeClient(), schema=gate)
        first = await checker.readiness()
        second = await checker.readiness()
        third = gate.require_compatible()

        assert counting.connects == 1  # health and guard use the cached result
        assert first["schema"]["status"] == STATUS_COMPATIBLE
        assert second["schema"]["status"] == STATUS_COMPATIBLE
        assert third.actual_revision == EXPECTED_SCHEMA_REVISION
    finally:
        await engine.dispose()


async def test_integration_startup_evaluates_once_and_is_cached(
    scratch_database_url: str,
) -> None:
    engine = create_async_engine(scratch_database_url)
    counting = _CountingEngine(engine)
    application = await _started(_settings(scratch_database_url), counting)

    try:
        assert counting.connects == 1  # evaluated during startup
        assert application.schema.compatible

        for _ in range(3):
            report = await application.health_checker().readiness()
            assert report["status"] == "ok"
            assert report["schema"]["status"] == STATUS_COMPATIBLE

        assert counting.connects == 1  # readiness never re-reads alembic_version
    finally:
        await application.shutdown()
        await engine.dispose()


# --- Integration: HTTP health routes -----------------------------------------


async def test_http_ready_degrades_on_unmigrated_schema(
    unmigrated_database_url: str,
) -> None:
    from starlette.testclient import TestClient

    from code_memory.mcp_server import create_app

    engine = create_async_engine(unmigrated_database_url)
    import code_memory.application as app_module

    with (
        _patch_runtime_dependencies(),
        patch.object(app_module, "PostgresDatabase", return_value=_PostgresWithEngine(engine)),
        TestClient(create_app(_settings(unmigrated_database_url)).http_app()) as http,
    ):
        live = http.get("/health/live")
        assert live.status_code == 200  # liveness is independent of schema state
        assert live.json()["status"] == "ok"

        ready = http.get("/health/ready")
        assert ready.status_code == 503
        assert ready.json()["status"] == "degraded"
        assert ready.json()["schema"]["reason"] == REASON_MISSING_TABLE
        assert "secret" not in ready.text
    await engine.dispose()


async def test_http_ready_passes_on_compatible_schema(
    scratch_database_url: str,
) -> None:
    from starlette.testclient import TestClient

    from code_memory.mcp_server import create_app

    engine = create_async_engine(scratch_database_url)
    import code_memory.application as app_module

    with (
        _patch_runtime_dependencies(),
        patch.object(app_module, "PostgresDatabase", return_value=_PostgresWithEngine(engine)),
        TestClient(create_app(_settings(scratch_database_url)).http_app()) as http,
    ):
        ready = http.get("/health/ready")
        assert ready.status_code == 200
        assert ready.json()["schema"]["status"] == STATUS_COMPATIBLE
    await engine.dispose()
