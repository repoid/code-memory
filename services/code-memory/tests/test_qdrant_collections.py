"""Integration tests for Qdrant collection bootstrap against a live Qdrant.

Skipped when Qdrant is unreachable. Collection names are UUID-suffixed and
torn down so repeated runs stay idempotent.
"""

import os
import uuid
from collections.abc import AsyncIterator

import pytest
from qdrant_client import AsyncQdrantClient
from qdrant_client.http.exceptions import UnexpectedResponse
from qdrant_client.http.models import Distance, VectorParams

from code_memory.sync.collections import (
    EXPECTED_DIMENSIONS,
    PAYLOAD_INDEX_FIELDS,
    CollectionConfigError,
    ensure_collection,
    ensure_collections,
)

QDRANT_URL = os.environ.get("QDRANT_URL", "http://localhost:6333")
QDRANT_API_KEY = os.environ.get("QDRANT_API_KEY")


@pytest.fixture
async def qdrant_client() -> AsyncIterator[AsyncQdrantClient]:
    client = AsyncQdrantClient(url=QDRANT_URL, api_key=QDRANT_API_KEY)
    try:
        await client.get_collections()
    except Exception as exc:  # noqa: BLE001
        await client.close()
        pytest.skip(f"Qdrant unreachable at {QDRANT_URL}: {type(exc).__name__}")
    try:
        yield client
    finally:
        await client.close()


def _collection_name(prefix: str) -> str:
    return f"test_sync_{prefix}_{uuid.uuid4().hex[:8]}"


async def _delete_if_present(client: AsyncQdrantClient, name: str) -> None:
    try:
        await client.delete_collection(collection_name=name)
    except UnexpectedResponse as exc:
        if exc.status_code != 404:
            raise


async def test_ensure_collection_creates_then_is_idempotent(
    qdrant_client: AsyncQdrantClient,
) -> None:
    name = _collection_name("create")
    try:
        assert await ensure_collection(qdrant_client, name) is True

        info = await qdrant_client.get_collection(collection_name=name)
        vectors = info.config.params.vectors
        assert getattr(vectors, "size", None) == EXPECTED_DIMENSIONS
        assert getattr(vectors, "distance", None) == Distance.COSINE
        payload_schema = getattr(info, "payload_schema", None) or {}
        assert set(PAYLOAD_INDEX_FIELDS) <= set(payload_schema)

        assert await ensure_collection(qdrant_client, name) is False
    finally:
        await _delete_if_present(qdrant_client, name)


async def test_ensure_collection_rejects_mismatched_vector_config(
    qdrant_client: AsyncQdrantClient,
) -> None:
    name = _collection_name("mismatch")
    try:
        await qdrant_client.create_collection(
            collection_name=name,
            vectors_config=VectorParams(size=4, distance=Distance.COSINE),
        )
        with pytest.raises(CollectionConfigError):
            await ensure_collection(qdrant_client, name)
    finally:
        await _delete_if_present(qdrant_client, name)


async def test_ensure_collections_creates_all_configured_names(
    qdrant_client: AsyncQdrantClient,
) -> None:
    names = (
        _collection_name("code"),
        _collection_name("memory"),
        _collection_name("docs"),
    )
    try:
        created = await ensure_collections(qdrant_client, names)
        assert created == {name: True for name in names}
        for name in names:
            assert await ensure_collection(qdrant_client, name) is False
    finally:
        for name in names:
            await _delete_if_present(qdrant_client, name)
