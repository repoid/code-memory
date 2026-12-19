"""Schema compatibility gate (ADR-006, CM-02-M2 Step 8).

The service pins the Alembic revision it considers compatible and observes the
database revision at startup. The gate never migrates, creates tables, or
repairs schema; it only reports, so operators keep ownership of schema changes.
"""

import asyncio
import logging
from dataclasses import dataclass
from typing import Any, Protocol

from sqlalchemy import text

logger = logging.getLogger(__name__)

# Pinned by the application, not by configuration: an environment variable must
# not silently redefine which schema this build considers compatible.
EXPECTED_SCHEMA_REVISION = "0001_baseline"

ALEMBIC_VERSION_TABLE = "alembic_version"

STATUS_COMPATIBLE = "compatible"
STATUS_INCOMPATIBLE = "incompatible"
STATUS_NOT_EVALUATED = "not_evaluated"

REASON_COMPATIBLE = "compatible"
REASON_MISSING_TABLE = "missing_table"
REASON_MISSING_REVISION = "missing_revision"
REASON_MISMATCH = "mismatch"
REASON_MULTIPLE_REVISIONS = "multiple_revisions"
REASON_CHECK_ERROR = "check_error"

TABLE_EXISTS_SQL = text(f"SELECT to_regclass('public.{ALEMBIC_VERSION_TABLE}')")
# Every current head, not just one: Alembic may record several rows, and ordering
# is irrelevant to the decision (only a single row can be compatible).
CURRENT_REVISIONS_SQL = text(
    f"SELECT version_num FROM {ALEMBIC_VERSION_TABLE} ORDER BY version_num"
)

# Bounded so an unresponsive database cannot stall startup beyond the check budget.
SCHEMA_CHECK_TIMEOUT_SECONDS = 10.0


class EngineConnector(Protocol):
    """Minimal engine surface used by the gate; accepts AsyncEngine and test doubles."""

    def connect(self) -> Any: ...


@dataclass(frozen=True, slots=True)
class SchemaDiagnostic:
    """Safe schema compatibility result; never carries URLs, credentials or SQL errors."""

    status: str
    reason: str
    expected_revision: str
    actual_revision: str | None = None
    actual_revisions: tuple[str, ...] | None = None
    error_type: str | None = None

    @property
    def compatible(self) -> bool:
        return self.status == STATUS_COMPATIBLE

    @property
    def evaluated(self) -> bool:
        return self.status != STATUS_NOT_EVALUATED

    def as_dict(self) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "status": self.status,
            "reason": self.reason,
            "expected_revision": self.expected_revision,
        }
        if self.actual_revision is not None:
            payload["actual_revision"] = self.actual_revision
        if self.actual_revisions is not None:
            payload["actual_revisions"] = list(self.actual_revisions)
        if self.error_type is not None:
            payload["error_type"] = self.error_type
        return payload

    def describe(self) -> str:
        if self.actual_revisions is not None:
            heads = ", ".join(self.actual_revisions)
            return f"expected {self.expected_revision}, current heads {heads} ({self.reason})"
        if self.actual_revision is None:
            return f"expected {self.expected_revision}, actual revision unavailable ({self.reason})"
        return f"expected {self.expected_revision}, actual {self.actual_revision} ({self.reason})"


class SchemaIncompatibleError(RuntimeError):
    """Raised by the operation guard; carries only safe diagnostic details."""

    def __init__(self, diagnostic: SchemaDiagnostic) -> None:
        super().__init__(f"schema_incompatible: {diagnostic.describe()}")
        self.diagnostic = diagnostic


class SchemaGate:
    """Caches the startup schema compatibility result for reuse by operations."""

    def __init__(self, expected_revision: str = EXPECTED_SCHEMA_REVISION) -> None:
        self.expected_revision = expected_revision
        self._diagnostic: SchemaDiagnostic | None = None

    @property
    def diagnostic(self) -> SchemaDiagnostic | None:
        return self._diagnostic

    @property
    def evaluated(self) -> bool:
        return self._diagnostic is not None

    @property
    def compatible(self) -> bool:
        return self._diagnostic is not None and self._diagnostic.compatible

    def cached(self) -> SchemaDiagnostic:
        """Cached diagnostic, or an explicit not-evaluated one when never checked."""
        diagnostic = self._diagnostic
        return (
            diagnostic
            if diagnostic is not None
            else not_evaluated_diagnostic(self.expected_revision)
        )

    async def evaluate(
        self, engine: EngineConnector, timeout: float | None = None
    ) -> SchemaDiagnostic:
        """Read the database revision once and cache the comparison result."""
        if timeout is None:
            diagnostic = await _read_diagnostic(engine, self.expected_revision)
        else:
            try:
                diagnostic = await asyncio.wait_for(
                    _read_diagnostic(engine, self.expected_revision), timeout=timeout
                )
            except TimeoutError:
                diagnostic = _incompatible(
                    self.expected_revision, REASON_CHECK_ERROR, error_type="TimeoutError"
                )
        self._diagnostic = diagnostic
        logger.info("Schema compatibility check: %s", diagnostic.describe())
        return diagnostic

    def require_compatible(self) -> SchemaDiagnostic:
        """Fail closed for database-dependent operations before any SQL executes.

        Fail-closed on an unverified gate as well: an operation runs only when the
        startup check proved compatibility, so a never-evaluated gate rejects too.
        """
        diagnostic = self._diagnostic
        if diagnostic is None:
            raise SchemaIncompatibleError(not_evaluated_diagnostic(self.expected_revision))
        if not diagnostic.compatible:
            raise SchemaIncompatibleError(diagnostic)
        return diagnostic

    def reset(self) -> None:
        """Drop the cached result so the next startup re-evaluates the schema."""
        self._diagnostic = None


def not_evaluated_diagnostic(expected_revision: str) -> SchemaDiagnostic:
    """Explicit "no check has run yet" diagnostic; never treated as compatible."""
    return SchemaDiagnostic(
        status=STATUS_NOT_EVALUATED,
        reason=STATUS_NOT_EVALUATED,
        expected_revision=expected_revision,
    )


def _incompatible(
    expected_revision: str,
    reason: str,
    actual_revision: str | None = None,
    actual_revisions: tuple[str, ...] | None = None,
    error_type: str | None = None,
) -> SchemaDiagnostic:
    return SchemaDiagnostic(
        status=STATUS_INCOMPATIBLE,
        reason=reason,
        expected_revision=expected_revision,
        actual_revision=actual_revision,
        actual_revisions=actual_revisions,
        error_type=error_type,
    )


async def _read_diagnostic(engine: EngineConnector, expected_revision: str) -> SchemaDiagnostic:
    try:
        async with engine.connect() as connection:
            table_result = await connection.execute(TABLE_EXISTS_SQL)
            table_exists = bool(table_result.scalar_one())
            if not table_exists:
                return _incompatible(expected_revision, REASON_MISSING_TABLE)
            rows = (await connection.execute(CURRENT_REVISIONS_SQL)).all()
            revisions = tuple(str(row[0]) for row in rows if row[0] is not None)
            if not revisions:
                return _incompatible(expected_revision, REASON_MISSING_REVISION)
            if len(revisions) > 1:
                # Several current heads: no single row may stand in for the schema.
                return _incompatible(
                    expected_revision, REASON_MULTIPLE_REVISIONS, actual_revisions=revisions
                )
            actual = revisions[0]
            if actual == expected_revision:
                return SchemaDiagnostic(
                    status=STATUS_COMPATIBLE,
                    reason=REASON_COMPATIBLE,
                    expected_revision=expected_revision,
                    actual_revision=actual,
                )
            return _incompatible(expected_revision, REASON_MISMATCH, actual_revision=actual)
    except Exception as exc:  # noqa: BLE001 - report the type only, never the message
        return _incompatible(expected_revision, REASON_CHECK_ERROR, error_type=type(exc).__name__)
