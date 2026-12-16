import asyncio
import logging
from typing import Any

from code_memory.config import Settings
from code_memory.database import PostgresDatabase, QdrantDatabase, RedisDatabase
from code_memory.embeddings import UnslothEmbeddingProvider
from code_memory.health import HealthChecker

logger = logging.getLogger(__name__)

STARTUP_RETRY_ATTEMPTS = 30
STARTUP_RETRY_INTERVAL_SECONDS = 5.0


class Application:
    """Centralized lifecycle for dependency clients."""

    def __init__(self, settings: Settings) -> None:
        self.settings = settings
        self.postgres: PostgresDatabase | None = None
        self.redis: RedisDatabase | None = None
        self.qdrant: QdrantDatabase | None = None
        self.embeddings: UnslothEmbeddingProvider | None = None
        self._started = False

    @property
    def started(self) -> bool:
        return self._started

    async def startup(self) -> None:
        settings = self.settings
        self.postgres = PostgresDatabase(settings.database_url)
        self.redis = RedisDatabase(settings.redis_url)
        self.qdrant = QdrantDatabase(
            settings.qdrant_url,
            api_key=settings.qdrant_api_key,
            collections=(
                settings.qdrant_code_collection,
                settings.qdrant_memory_collection,
                settings.qdrant_docs_collection,
            ),
        )
        self.embeddings = UnslothEmbeddingProvider(
            base_url=settings.embedding_base_url,
            model=settings.embedding_model,
            api_key=settings.embedding_api_key,
            dimensions=settings.embedding_dimensions,
        )

        failures: list[str] = []
        for attempt in range(1, STARTUP_RETRY_ATTEMPTS + 1):
            failures = []
            for name, client in (
                ("postgres", self.postgres),
                ("redis", self.redis),
                ("qdrant", self.qdrant),
                ("embeddings", self.embeddings),
            ):
                try:
                    await client.check()
                except Exception as exc:  # noqa: BLE001
                    if name not in failures:
                        failures.append(name)
                    logger.warning(
                        "Dependency check failed for %s (attempt %d/%d): %s",
                        name,
                        attempt,
                        STARTUP_RETRY_ATTEMPTS,
                        type(exc).__name__,
                    )

            if not failures:
                break
            if attempt < STARTUP_RETRY_ATTEMPTS:
                await asyncio.sleep(STARTUP_RETRY_INTERVAL_SECONDS)

        if failures:
            await self.shutdown()
            raise RuntimeError(
                "Required dependencies unreachable at startup: " + ", ".join(failures)
            )

        self._started = True
        logger.info("Application started; all dependencies verified")

    async def shutdown(self) -> None:
        self._started = False
        for client in (self.embeddings, self.qdrant, self.redis, self.postgres):
            if client is not None:
                try:
                    await client.close()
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
        )

    def stack_info(self) -> dict[str, Any]:
        settings = self.settings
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
        }
