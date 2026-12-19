"""Idempotent Qdrant collection bootstrap (OQ-8 default: service-owned).

Collections are derived state (ADR-006 allows the service to create them).
All three shared collections use 1024 dimensions and Cosine distance; scope
payload fields are indexed at creation (uuid-qdrant-contract.md §2).
"""

import logging

from qdrant_client import AsyncQdrantClient
from qdrant_client.http.exceptions import UnexpectedResponse
from qdrant_client.http.models import Distance, PayloadSchemaType, VectorParams

from code_memory.config.settings import REQUIRED_EMBEDDING_DIMENSIONS

logger = logging.getLogger(__name__)

EXPECTED_DIMENSIONS = REQUIRED_EMBEDDING_DIMENSIONS
EXPECTED_DISTANCE = Distance.COSINE

UUID_PAYLOAD_FIELDS = ("project_id", "repository_id", "branch_id")
KEYWORD_PAYLOAD_FIELDS = ("commit_sha", "scope", "content_hash")
PAYLOAD_INDEX_FIELDS: tuple[str, ...] = UUID_PAYLOAD_FIELDS + KEYWORD_PAYLOAD_FIELDS


class CollectionConfigError(RuntimeError):
    """Raised when an existing collection does not match the required vector config."""


def _schema_type(field: str) -> PayloadSchemaType:
    return PayloadSchemaType.UUID if field in UUID_PAYLOAD_FIELDS else PayloadSchemaType.KEYWORD


async def ensure_collection(
    client: AsyncQdrantClient,
    name: str,
    *,
    dimensions: int = EXPECTED_DIMENSIONS,
    distance: Distance = EXPECTED_DISTANCE,
) -> bool:
    """Create the collection if missing; verify its config if present.

    Returns True when the collection was created, False when it already
    existed. An existing collection whose vector size or distance differs from
    the required config raises CollectionConfigError; missing payload indexes
    are created idempotently in both cases.
    """
    try:
        info = await client.get_collection(collection_name=name)
    except UnexpectedResponse as exc:
        if exc.status_code != 404:
            raise
        await client.create_collection(
            collection_name=name,
            vectors_config=VectorParams(size=dimensions, distance=distance),
        )
        await _ensure_payload_indexes(client, name)
        logger.info(
            "Created Qdrant collection %s (%d dimensions, %s distance)",
            name,
            dimensions,
            distance.value,
        )
        return True

    vectors = info.config.params.vectors
    size = getattr(vectors, "size", None)
    existing_distance = getattr(vectors, "distance", None)
    if size != dimensions or existing_distance != distance:
        raise CollectionConfigError(
            f"Collection {name!r} has vector config size={size} distance={existing_distance}; "
            f"expected size={dimensions} distance={distance.value}"
        )
    await _ensure_payload_indexes(client, name)
    return False


async def ensure_collections(
    client: AsyncQdrantClient,
    names: tuple[str, ...],
    *,
    dimensions: int = EXPECTED_DIMENSIONS,
    distance: Distance = EXPECTED_DISTANCE,
) -> dict[str, bool]:
    """Ensure every named collection; returns name -> created."""
    return {
        name: await ensure_collection(client, name, dimensions=dimensions, distance=distance)
        for name in names
    }


async def _ensure_payload_indexes(client: AsyncQdrantClient, name: str) -> None:
    info = await client.get_collection(collection_name=name)
    existing = set(getattr(info, "payload_schema", None) or {})
    for field in PAYLOAD_INDEX_FIELDS:
        if field in existing:
            continue
        await client.create_payload_index(
            collection_name=name,
            field_name=field,
            field_schema=_schema_type(field),
        )
