import logging
from types import TracebackType
from typing import Self

from redis.asyncio import Redis, from_url

logger = logging.getLogger(__name__)


class RedisDatabase:
    def __init__(self, redis_url: str) -> None:
        self._client: Redis = from_url(redis_url, decode_responses=True)

    @property
    def client(self) -> Redis:
        return self._client

    async def check(self) -> None:
        pong = await self._client.ping()
        if not pong:
            raise RuntimeError("Redis PING did not return PONG")
        logger.info("Redis connectivity check passed")

    async def close(self) -> None:
        await self._client.aclose()
        logger.info("Redis connection closed")

    async def __aenter__(self) -> Self:
        return self

    async def __aexit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        tb: TracebackType | None,
    ) -> None:
        await self.close()
