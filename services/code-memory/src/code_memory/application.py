import asyncio
import logging
import time
from typing import Any

from code_memory.backends import VectorStoreBackend
from code_memory.backends.factory import create_backend
from code_memory.config import Settings
from code_memory.database import PostgresDatabase, QdrantDatabase, RedisDatabase, SchemaGate
from code_memory.database.schema import (
    SCHEMA_CHECK_TIMEOUT_SECONDS,
    STATUS_NOT_EVALUATED,
)
from code_memory.embeddings import UnslothEmbeddingProvider
from code_memory.health import HealthChecker
from code_memory.sync import ensure_collections

logger = logging.getLogger(__name__)

# Startup retry policy. Each dependency check is individually bounded so a
# single slow dependency cannot stall the loop; the overall deadline bounds
# total startup time regardless of check durations.
DEPENDENCY_CHECK_TIMEOUT_SECONDS = 10.0
STARTUP_RETRY_INTERVAL_SECONDS = 5.0
STARTUP_DEADLINE_SECONDS = 180.0


class Application:
    """Centralized lifecycle for dependency clients."""

    def __init__(self, settings: Settings) -> None:
        self.settings = settings
        self.postgres: PostgresDatabase | None = None
        self.redis: RedisDatabase | None = None
        self.qdrant: QdrantDatabase | None = None
        self.vector_backend: VectorStoreBackend | None = None
        self.embeddings: UnslothEmbeddingProvider | None = None
        self.schema = SchemaGate()
        self._started = False

    @property
    def started(self) -> bool:
        return self._started

    async def startup(self) -> None:
        settings = self.settings
        self.postgres = PostgresDatabase(settings.database_url)
        self.redis = RedisDatabase(settings.redis_url)
        self.vector_backend = create_backend(settings)
        self.qdrant = QdrantDatabase(
            settings.qdrant_url,
            api_key=settings.qdrant_api_key,
            collections=(
                settings.qdrant_code_collection,
                settings.qdrant_memory_collection,
                settings.qdrant_docs_collection,
            ),
            client=self.vector_backend.client,
        )
        self.embeddings = UnslothEmbeddingProvider(
            base_url=settings.embedding_base_url,
            model=settings.embedding_model,
            api_key=settings.embedding_api_key,
            dimensions=settings.embedding_dimensions,
        )

        try:
            await self._verify_dependencies()
        except BaseException:
            await self._shutdown_quietly()
            raise

        await self._check_schema()
        await self._bootstrap_collections()

        self._started = True
        logger.info("Application started; all dependencies verified")

    async def _check_schema(self) -> None:
        """Verify the pinned schema revision against the database (ADR-006).

        Never fatal: a connectivity failure already failed startup above, and an
        incompatible schema must not crash or restart-loop the service. The result
        is cached and re-evaluated only on startup; nothing here migrates or repairs
        schema.
        """
        postgres = self.postgres
        engine = getattr(postgres, "engine", None)
        if engine is None:
            logger.warning("PostgreSQL engine unavailable; schema compatibility not evaluated")
            return
        try:
            diagnostic = await self.schema.evaluate(engine, timeout=SCHEMA_CHECK_TIMEOUT_SECONDS)
        except Exception as exc:  # noqa: BLE001 - evaluate() already reports; this is a backstop
            logger.warning(
                "Schema compatibility check failed (%s); database-dependent operations gated",
                type(exc).__name__,
            )
            self.schema.reset()
            return
        logger.info("Schema compatibility: %s", diagnostic.describe())

    def require_schema(self) -> None:
        """Fail closed for database-dependent operations before any SQL executes."""
        self.schema.require_compatible()

    async def _bootstrap_collections(self) -> None:
        """Create configured Qdrant collections if missing (OQ-8 default).

        Failure is non-fatal: PostgreSQL stays authoritative and the health
        check reports missing collections until the next startup or a
        reconciliation run.
        """
        if self.qdrant is None:
            return
        settings = self.settings
        try:
            created = await ensure_collections(
                self.qdrant.client,
                (
                    settings.qdrant_code_collection,
                    settings.qdrant_memory_collection,
                    settings.qdrant_docs_collection,
                ),
            )
        except Exception as exc:  # noqa: BLE001
            logger.warning(
                "Qdrant collection bootstrap failed (%s); vector index may be degraded",
                type(exc).__name__,
            )
            return
        logger.info(
            "Qdrant collection bootstrap complete; newly created: %s",
            ", ".join(name for name, was_created in created.items() if was_created) or "none",
        )

    async def _check_dependency(self, name: str, client: Any, budget: float) -> None:
        timeout = min(DEPENDENCY_CHECK_TIMEOUT_SECONDS, budget)
        try:
            await asyncio.wait_for(client.check(), timeout=timeout)
        except TimeoutError:
            raise RuntimeError(
                f"Dependency check for {name} timed out after {timeout:.2f}s"
            ) from None
        except Exception as exc:  # noqa: BLE001
            raise RuntimeError(
                f"Dependency check failed for {name}: {type(exc).__name__}"
            ) from None

    async def _verify_dependencies(self) -> None:
        deadline = time.monotonic() + STARTUP_DEADLINE_SECONDS
        attempt = 0

        while True:
            attempt += 1
            failures: list[str] = []
            unchecked: list[str] = []
            for name, client in (
                ("postgres", self.postgres),
                ("redis", self.redis),
                ("qdrant", self.qdrant),
                ("embeddings", self.embeddings),
            ):
                if client is None:
                    continue
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    unchecked.append(name)
                    continue
                try:
                    await self._check_dependency(name, client, remaining)
                except RuntimeError as exc:
                    failures.append(name)
                    logger.warning("Startup check (attempt %d): %s", attempt, exc)

            if not failures and not unchecked and time.monotonic() < deadline:
                return

            if failures:
                if unchecked:
                    raise RuntimeError(
                        "Dependency verification incomplete at startup deadline; "
                        f"unreachable: {', '.join(failures)}; "
                        f"not verified: {', '.join(unchecked)}"
                    )
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise RuntimeError(
                        "Required dependencies unreachable at startup: " + ", ".join(failures)
                    )
                await asyncio.sleep(min(STARTUP_RETRY_INTERVAL_SECONDS, remaining))
                continue

            detail = f"; not verified: {', '.join(unchecked)}" if unchecked else ""
            raise RuntimeError("Startup deadline exceeded during dependency verification" + detail)

    async def _shutdown_quietly(self) -> None:
        """Close partially initialized clients without masking the original error."""
        try:
            await self.shutdown()
        except Exception as exc:  # noqa: BLE001
            logger.warning("Error during cleanup: %s", type(exc).__name__)

    async def shutdown(self) -> None:
        self._started = False
        self.schema.reset()
        for client in (self.embeddings, self.qdrant, self.redis, self.postgres):
            if client is not None:
                try:
                    await asyncio.wait_for(client.close(), timeout=10.0)
                except Exception as exc:  # noqa: BLE001
                    logger.warning(
                        "Error closing %s: %s", type(client).__name__, type(exc).__name__
                    )
        logger.info("Application shutdown complete")

    def health_checker(self) -> HealthChecker:
        return HealthChecker(
            postgres=self.postgres,
            redis=self.redis,
            qdrant=self.qdrant,
            embeddings=self.embeddings,
            schema=self.schema,
        )

    def stack_info(self) -> dict[str, Any]:
        settings = self.settings
        schema = self.schema
        diagnostic = schema.diagnostic
        schema_info: dict[str, Any] = {"expected_revision": schema.expected_revision}
        if diagnostic is not None:
            schema_info.update(diagnostic.as_dict())
        else:
            schema_info["status"] = STATUS_NOT_EVALUATED
        return {
            "service": "Code Memory",
            "environment": settings.app_env,
            "embedding_model": settings.embedding_model,
            "embedding_dimensions": settings.embedding_dimensions,
            "qdrant_collections": {
                "code": settings.qdrant_code_collection,
                "memory": settings.qdrant_memory_collection,
                "docs": settings.qdrant_docs_collection,
            },
            "schema": schema_info,
        }
