import logging
from types import TracebackType
from typing import Self

from qdrant_client import AsyncQdrantClient
from qdrant_client.http.exceptions import UnexpectedResponse

logger = logging.getLogger(__name__)


class QdrantDatabase:
    def __init__(
        self,
        url: str,
        api_key: str | None = None,
        collections: tuple[str, ...] = (),
        *,
        client: AsyncQdrantClient | None = None,
    ) -> None:
        self._client = client if client is not None else AsyncQdrantClient(url=url, api_key=api_key)
        self._collections = collections

    @property
    def client(self) -> AsyncQdrantClient:
        return self._client

    async def check(self) -> dict[str, object]:
        """Verify Qdrant is reachable and report configured collection status.

        Does not create collections; missing collections are reported, not fixed.
        HTTP 404 means the collection does not exist; any other lookup failure
        propagates so dependency readiness is degraded.
        """
        await self._client.get_collections()
        collection_status: dict[str, str] = {}
        for name in self._collections:
            try:
                await self._client.get_collection(collection_name=name)
            except UnexpectedResponse as exc:
                if exc.status_code != 404:
                    raise
                collection_status[name] = "missing"
            else:
                collection_status[name] = "present"
        logger.info(
            "Qdrant connectivity check passed; collections: %s",
            ", ".join(f"{name}={status}" for name, status in collection_status.items()),
        )
        return {"collections": collection_status}

    async def close(self) -> None:
        await self._client.close()
        logger.info("Qdrant client closed")

    async def __aenter__(self) -> Self:
        return self

    async def __aexit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        tb: TracebackType | None,
    ) -> None:
        await self.close()
