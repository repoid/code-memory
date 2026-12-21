"""Qdrant adapter behind the provider-independent vector-backend contract.

This is the incumbent backend (MBR-01). Extraction preserves behaviour exactly:
unchanged collection names, unchanged UUIDv7 point ids as strings, unchanged
payload fields and filtering, unchanged 1024-dimension Cosine pinning, and
unchanged error semantics. The adapter owns client construction and lifecycle;
the existing write, search, and reconciliation services continue to operate on
the client it exposes, so their behaviour is unchanged.
"""

import logging
from collections.abc import Sequence
from importlib.metadata import PackageNotFoundError
from importlib.metadata import version as _pkg_version
from uuid import UUID

from qdrant_client import AsyncQdrantClient
from qdrant_client.http import models as qm
from qdrant_client.http.exceptions import UnexpectedResponse

from code_memory.backends.base import (
    BatchOp,
    BatchResult,
    Distance,
    Filter,
    RetrievedPoint,
    SearchHit,
    VectorPoint,
    VectorStoreBackend,
)
from code_memory.backends.capabilities import BackendCapabilities
from code_memory.backends.errors import (
    BackendUnavailable,
    CapabilityError,
    CollectionConfigError,
    SyncError,
)
from code_memory.config.settings import REQUIRED_EMBEDDING_DIMENSIONS
from code_memory.sync.collections import (
    EXPECTED_DIMENSIONS,
    PAYLOAD_INDEX_FIELDS,
    UUID_PAYLOAD_FIELDS,
    _ensure_payload_indexes,
)

logger = logging.getLogger(__name__)


def _distribution_version(name: str, fallback: str) -> str:
    """Installed distribution version, or ``fallback`` when not found."""
    try:
        return _pkg_version(name)
    except PackageNotFoundError:
        return fallback


#: Code Memory adapter implementation version. Identifies the adapter, not Qdrant.
ADAPTER_VERSION = _distribution_version("code-memory", "0.1.0")
#: Installed qdrant-client package version, detected at import.
QDRANT_CLIENT_VERSION = _distribution_version("qdrant-client", "unknown")

#: Qdrant provider-native features the adapter does not yet expose. Informational
#: only; runtime negotiation relies on adapter-exposed capabilities.
_QDRANT_NATIVE_CAPABILITIES: dict[str, bool] = {
    "partial_update": True,
    "sparse_vectors": True,
    "hybrid_search": True,
    "full_text_search": True,
    "quantization": True,
    "advanced_ranking": False,
    "distributed_search": True,
    "replication": True,
}

#: Capability note describing provider-native features the adapter does not expose.
_QDRANT_NATIVE_NOTE = (
    "Qdrant natively supports partial updates, sparse vectors, hybrid search, "
    "full-text search, quantization, distributed search, and replication; the "
    "Code Memory adapter does not expose them yet."
)

#: Qdrant tuning knobs verified against qdrant-client request and collection
#: models. Values are only applied once a profile has been benchmarked.
_QDRANT_TUNABLE_KEYS: frozenset[str] = frozenset(
    {
        "hnsw_ef",
        "exact",
        "indexed_only",
        "acorn",
        "quantization",
        "deleted_threshold",
        "vacuum_min_vector_number",
        "default_segment_number",
        "max_segment_size",
        "memmap_threshold",
        "indexing_threshold",
        "flush_interval_sec",
        "max_optimization_threads",
        "prevent_unoptimized",
    }
)

_DISTANCE_BY_NAME: dict[str, qm.Distance] = {
    "cosine": qm.Distance.COSINE,
    "euclid": qm.Distance.EUCLID,
    "dot": qm.Distance.DOT,
    "manhattan": qm.Distance.MANHATTAN,
}

_DISTANCE_NAME_BY_VALUE: dict[qm.Distance, str] = {
    value: name for name, value in _DISTANCE_BY_NAME.items()
}


class QdrantBackend(VectorStoreBackend):
    """Qdrant implementation of :class:`~code_memory.backends.base.VectorStoreBackend`."""

    def __init__(
        self,
        url: str,
        api_key: str | None = None,
        collections: tuple[str, ...] = (),
        *,
        client: AsyncQdrantClient | None = None,
    ) -> None:
        if client is not None:
            self._client = client
            self._owns_client = False
        else:
            self._client = AsyncQdrantClient(url=url, api_key=api_key)
            self._owns_client = True
        self._collections = collections
        self._tuning_knobs: dict[str, object] = {}

    @property
    def name(self) -> str:
        return "qdrant"

    @property
    def client(self) -> AsyncQdrantClient:
        """The underlying client, for services that already depend on it."""
        return self._client

    @property
    def owns_client(self) -> bool:
        """Whether this backend constructed the client and is responsible for closing it."""
        return self._owns_client

    def capabilities(self) -> BackendCapabilities:
        return BackendCapabilities(
            backend=self.name,
            version=ADAPTER_VERSION,
            dense_search=True,
            metadata_filtering=True,
            crud=True,
            get_by_ids_with_vectors=True,
            batch_interface=True,
            # Adapter-exposed optional capabilities: none implemented yet. The
            # Qdrant features below are provider-native and reported separately,
            # never negotiated through the portable contract.
            partial_update=False,
            sparse_vectors=False,
            hybrid_search=False,
            full_text_search=False,
            quantization=False,
            advanced_ranking=False,
            distributed_search=False,
            replication=False,
            dimensions=REQUIRED_EMBEDDING_DIMENSIONS,
            distance="cosine",
            client_version=QDRANT_CLIENT_VERSION,
            server_version="unknown",
            native_capabilities=dict(_QDRANT_NATIVE_CAPABILITIES),
            notes=(_QDRANT_NATIVE_NOTE,),
        )

    def tuning_mappings(self) -> dict[str, dict[str, object]]:
        """Implemented Qdrant tuning mappings, keyed by profile name.

        Empty until a profile has been benchmarked against the deployed Qdrant
        version, so selecting ``native_tuned`` fails clearly rather than
        silently doing nothing.
        """
        return {}

    def apply_tuning(self, knobs: dict[str, object]) -> None:
        """Apply validated Qdrant tuning knobs; reject keys the backend does not know."""
        unknown = set(knobs) - _QDRANT_TUNABLE_KEYS
        if unknown:
            raise CapabilityError(
                f"Unknown Qdrant tuning knobs: {', '.join(sorted(unknown))}",
                stage="config",
            )
        self._tuning_knobs = dict(knobs)

    async def initialize(self) -> None:
        """Idempotent: the client is constructed eagerly and needs no handshake."""

    async def health(self) -> dict[str, object]:
        """Reachability plus configured collection status. Never creates."""
        try:
            await self._client.get_collections()
        except Exception as exc:
            raise BackendUnavailable(f"Qdrant unreachable: {type(exc).__name__}") from exc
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

    async def ensure_collection(
        self, name: str, *, dimensions: int = EXPECTED_DIMENSIONS, distance: Distance = "cosine"
    ) -> bool:
        return await _ensure_qdrant_collection(
            self._client, name, dimensions=dimensions, distance=_resolve_distance(distance)
        )

    async def upsert(self, collection: str, points: Sequence[VectorPoint]) -> int:
        if not points:
            return 0
        self.require("crud")
        try:
            await self._client.upsert(
                collection_name=collection,
                points=[
                    qm.PointStruct(
                        id=str(point.id),
                        vector=list(point.vector),
                        payload=dict(point.payload),
                    )
                    for point in points
                ],
            )
        except Exception as exc:
            raise SyncError(
                f"Qdrant upsert failed: {type(exc).__name__}",
                collection=collection,
                record_ids=tuple(point.id for point in points),
                stage="upsert",
            ) from exc
        return len(points)

    async def delete(self, collection: str, ids: Sequence[UUID]) -> int:
        if not ids:
            return 0
        self.require("crud")
        try:
            await self._client.delete(
                collection_name=collection,
                points_selector=qm.PointIdsList(points=[str(record_id) for record_id in ids]),
            )
        except Exception as exc:
            raise SyncError(
                f"Qdrant delete failed: {type(exc).__name__}",
                collection=collection,
                record_ids=tuple(ids),
                stage="delete",
            ) from exc
        return len(ids)

    async def get_by_ids(
        self, collection: str, ids: Sequence[UUID], *, with_vectors: bool = True
    ) -> list[RetrievedPoint]:
        """Retrieve by id, including vectors. Required for migration transfer."""
        if not ids:
            return []
        self.require("get_by_ids_with_vectors")
        try:
            points, _ = await self._client.scroll(
                collection_name=collection,
                scroll_filter=qm.Filter(
                    must=[qm.HasIdCondition(has_id=[str(record_id) for record_id in ids])]
                ),
                limit=len(ids),
                with_payload=True,
                with_vectors=with_vectors,
            )
        except Exception as exc:
            raise SyncError(
                f"Qdrant retrieval failed: {type(exc).__name__}",
                collection=collection,
                record_ids=tuple(ids),
                stage="get_by_ids",
            ) from exc
        return [
            RetrievedPoint(
                id=UUID(str(point.id)),
                vector=list(point.vector) if with_vectors and point.vector is not None else None,  # type: ignore[arg-type]
                payload=dict(point.payload or {}),
            )
            for point in points
        ]

    async def existing_ids(self, collection: str, ids: Sequence[UUID]) -> set[UUID]:
        if not ids:
            return set()
        self.require("crud")
        try:
            result = await self._client.count(
                collection_name=collection,
                count_filter=qm.Filter(
                    must=[qm.HasIdCondition(has_id=[str(record_id) for record_id in ids])]
                ),
                exact=True,
            )
            count = result.count
            if count == 0:
                return set()
            found, _ = await self._client.scroll(
                collection_name=collection,
                scroll_filter=qm.Filter(
                    must=[qm.HasIdCondition(has_id=[str(record_id) for record_id in ids])]
                ),
                limit=count,
                with_payload=False,
            )
        except Exception as exc:
            raise SyncError(
                f"Qdrant existence check failed: {type(exc).__name__}",
                collection=collection,
                record_ids=tuple(ids),
                stage="existing_ids",
            ) from exc
        return {UUID(str(point.id)) for point in found}

    async def batch(self, collection: str, ops: Sequence[BatchOp]) -> BatchResult:
        """Batched operations with per-record fallback on partial failure."""
        self.require("batch_interface")
        succeeded = 0
        failures: list[tuple[UUID, str]] = []
        for op in ops:
            if op.kind == "upsert":
                try:
                    succeeded += await self.upsert(collection, op.points)
                except SyncError as exc:
                    failures.extend((point.id, type(exc.__cause__).__name__) for point in op.points)
            elif op.kind == "delete":
                try:
                    succeeded += await self.delete(collection, op.ids)
                except SyncError as exc:
                    failures.extend(
                        (record_id, type(exc.__cause__).__name__) for record_id in op.ids
                    )
            else:
                raise CapabilityError(
                    f"Unsupported batch operation kind {op.kind!r}",
                    collection=collection,
                    stage="batch",
                )
        return BatchResult(succeeded=succeeded, failed=len(failures), failures=tuple(failures))

    async def search(
        self,
        collection: str,
        vector: Sequence[float],
        filters: Filter,
        *,
        limit: int,
        with_payload: bool = False,
    ) -> list[SearchHit]:
        self.require("dense_search")
        self.require("metadata_filtering")
        try:
            response = await self._client.query_points(
                collection_name=collection,
                query=list(vector),
                limit=limit,
                with_payload=with_payload,
                query_filter=_to_qdrant_filter(filters),
            )
        except Exception as exc:
            raise SyncError(
                f"Qdrant query failed: {type(exc).__name__}",
                collection=collection,
                stage="search",
            ) from exc
        return [
            SearchHit(
                id=UUID(str(point.id)),
                score=float(point.score),
                payload=dict(point.payload or {}),
            )
            for point in response.points
        ]

    async def collection_info(self, collection: str) -> dict[str, object]:
        self.require("crud")
        try:
            info = await self._client.get_collection(collection_name=collection)
        except UnexpectedResponse as exc:
            if exc.status_code == 404:
                raise SyncError(
                    f"Collection {collection!r} not found", collection=collection, stage="info"
                ) from exc
            raise
        except Exception as exc:
            raise BackendUnavailable(f"Qdrant info failed: {type(exc).__name__}") from exc
        vectors = info.config.params.vectors
        size = getattr(vectors, "size", None)
        distance = getattr(vectors, "distance", None)
        distance_name = _DISTANCE_NAME_BY_VALUE.get(distance) if distance is not None else None  # type: ignore[arg-type]
        return {
            "name": collection,
            "dimensions": size,
            "distance": distance_name,
            "points_count": getattr(info, "points_count", None),
            "indexed": getattr(info, "status", None),
            "payload_schema": sorted(getattr(info, "payload_schema", None) or []),
        }

    async def close(self) -> None:
        """Close the client only when this backend owns it; a caller's client stays open."""
        if self._owns_client:
            await self._client.close()
            logger.info("Qdrant client closed")

    async def check(self) -> dict[str, object]:
        """Compatibility alias for :meth:`health`, satisfying ``Checkable``."""
        return await self.health()


def as_backend(client: AsyncQdrantClient, collections: tuple[str, ...] = ()) -> QdrantBackend:
    """Wrap an existing Qdrant client in the backend contract without a new client.

    The supplied client is passed through the constructor, so exactly one client
    exists and no throwaway client is constructed. The backend does not own the
    client: :meth:`QdrantBackend.close` leaves it open for the caller. Existing
    callers that already hold an ``AsyncQdrantClient`` — including test doubles —
    keep working unchanged while gaining access to the portable contract.
    """
    return QdrantBackend(url="", api_key=None, collections=collections, client=client)


def _resolve_distance(distance: Distance) -> qm.Distance:
    resolved = _DISTANCE_BY_NAME.get(distance)
    if resolved is None:
        raise CapabilityError(f"Unsupported distance metric {distance!r}", stage="config")
    return resolved


def _to_qdrant_filter(filters: Filter) -> qm.Filter:
    """Translate the neutral filter expression into Qdrant payload conditions."""
    conditions: list[qm.FieldCondition] = []
    for condition in filters.must:
        if condition.value is not None:
            conditions.append(
                qm.FieldCondition(key=condition.key, match=qm.MatchValue(value=condition.value))
            )
        else:
            conditions.append(
                qm.FieldCondition(
                    key=condition.key, match=qm.MatchAny(any=list(condition.values))
                )
            )
    return qm.Filter(must=conditions)


async def _ensure_qdrant_collection(
    client: AsyncQdrantClient,
    name: str,
    *,
    dimensions: int,
    distance: qm.Distance,
) -> bool:
    """Create the collection if missing; verify its config if present.

    Mirrors ``sync.collections.ensure_collection`` exactly so extraction does
    not change behaviour: a non-404 lookup failure propagates, a missing
    collection is created with payload indexes, and an existing collection with
    a different size or distance raises ``CollectionConfigError``.
    """
    try:
        info = await client.get_collection(collection_name=name)
    except UnexpectedResponse as exc:
        if exc.status_code != 404:
            raise
        await client.create_collection(
            collection_name=name,
            vectors_config=qm.VectorParams(size=dimensions, distance=distance),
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
            f"expected size={dimensions} distance={distance.value}",
            collection=name,
            stage="ensure_collection",
        )
    await _ensure_payload_indexes(client, name)
    return False


__all__ = [
    "ADAPTER_VERSION",
    "PAYLOAD_INDEX_FIELDS",
    "QDRANT_CLIENT_VERSION",
    "UUID_PAYLOAD_FIELDS",
    "QdrantBackend",
    "as_backend",
]