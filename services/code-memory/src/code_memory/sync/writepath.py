"""PostgreSQL-first write path into Qdrant (uuid-qdrant-contract.md §3, §7).

Callers commit the PostgreSQL row first, then hand the record to
QdrantSyncService, which embeds and upserts. On failure the record is marked
for reconciliation; PostgreSQL stays authoritative and nothing rolls back.
"""

import logging
import uuid
from collections.abc import Sequence
from dataclasses import dataclass, field

from qdrant_client import AsyncQdrantClient
from qdrant_client.http import models as qm

from code_memory.embeddings import EmbeddingError, EmbeddingProvider

logger = logging.getLogger(__name__)

EMBEDDING_FAILED = "embedding_failed"
UPSERT_FAILED = "upsert_failed"


@dataclass(frozen=True)
class VectorRecord:
    """One embeddable row: its UUID, the text to embed, and scope payload."""

    id: uuid.UUID
    text: str
    payload: dict[str, object] = field(default_factory=dict)


@dataclass(frozen=True)
class SyncFailure:
    collection: str
    record_id: uuid.UUID
    stage: str
    error_type: str


@dataclass(frozen=True)
class SyncSummary:
    synced: int
    skipped: int
    failed: int
    failures: tuple[SyncFailure, ...] = ()


class QdrantSyncService:
    """Upserts VectorRecords into a shared collection, marking failures."""

    def __init__(
        self,
        client: AsyncQdrantClient,
        embeddings: EmbeddingProvider,
    ) -> None:
        self._client = client
        self._embeddings = embeddings
        self._failures: list[SyncFailure] = []
        self._failed_records: dict[tuple[str, uuid.UUID], VectorRecord] = {}

    @property
    def failures(self) -> tuple[SyncFailure, ...]:
        return tuple(self._failures)

    async def sync_records(
        self,
        collection: str,
        records: Sequence[VectorRecord],
        *,
        skip_existing: bool = False,
    ) -> SyncSummary:
        if not records:
            return SyncSummary(synced=0, skipped=0, failed=0)

        targets = list(records)
        skipped = 0
        if skip_existing:
            existing = await self._existing_ids(collection, targets)
            targets = [record for record in targets if record.id not in existing]
            skipped = len(records) - len(targets)
            if not targets:
                return SyncSummary(synced=0, skipped=skipped, failed=0)

        try:
            result = await self._embeddings.embed([record.text for record in targets])
        except Exception as exc:  # noqa: BLE001
            failures = self._mark(collection, targets, EMBEDDING_FAILED, exc)
            logger.warning(
                "Embedding failed for %d record(s) in %s: %s",
                len(targets),
                collection,
                type(exc).__name__,
            )
            return SyncSummary(synced=0, skipped=skipped, failed=len(targets), failures=failures)

        if len(result.vectors) != len(targets) or any(
            len(vector) != result.dimensions for vector in result.vectors
        ):
            mismatch = EmbeddingError("vector count or size mismatch")
            failures = self._mark(collection, targets, EMBEDDING_FAILED, mismatch)
            logger.warning(
                "Embedding returned mismatched vectors for %d record(s) in %s",
                len(targets),
                collection,
            )
            return SyncSummary(synced=0, skipped=skipped, failed=len(targets), failures=failures)

        points = [
            qm.PointStruct(
                id=str(record.id),
                vector=vector,
                payload={
                    **record.payload,
                    "id": str(record.id),
                    "embedding_model": self._embeddings.model,
                    "embedding_dimensions": result.dimensions,
                },
            )
            for record, vector in zip(targets, result.vectors, strict=True)
        ]

        try:
            await self._client.upsert(collection_name=collection, points=points)
        except Exception as exc:  # noqa: BLE001
            failures = self._mark(collection, targets, UPSERT_FAILED, exc)
            logger.warning(
                "Qdrant upsert failed for %d record(s) in %s: %s",
                len(targets),
                collection,
                type(exc).__name__,
            )
            return SyncSummary(synced=0, skipped=skipped, failed=len(targets), failures=failures)

        self._clear(collection, [record.id for record in targets])
        return SyncSummary(synced=len(targets), skipped=skipped, failed=0)

    async def delete_records(self, collection: str, ids: Sequence[uuid.UUID]) -> int:
        """Delete points by id, mirroring a PostgreSQL delete (contract §3, §7).

        Returns the number of ids removed. A failed delete is non-fatal: the
        point lingers and reconciliation removes it, and reads ignore it
        because the PostgreSQL lookup misses.
        """
        if not ids:
            return 0
        points = qm.PointIdsList(points=[str(record_id) for record_id in ids])
        try:
            await self._client.delete(collection_name=collection, points_selector=points)
        except Exception as exc:  # noqa: BLE001
            logger.warning(
                "Qdrant delete failed for %d point(s) in %s: %s",
                len(ids),
                collection,
                type(exc).__name__,
            )
            return 0
        self._clear(collection, list(ids))
        return len(ids)

    async def retry_failed(self, collection: str) -> SyncSummary:
        """Re-sync the records whose failures belong to the given collection.

        Records that succeed are cleared from failure tracking by the
        write-path success path; records that fail again are re-marked with
        their latest failure information. Failures of other collections are
        untouched.
        """
        records = [
            record
            for (failed_collection, _record_id), record in self._failed_records.items()
            if failed_collection == collection
        ]
        if not records:
            return SyncSummary(synced=0, skipped=0, failed=0)
        return await self.sync_records(collection, records)

    async def _existing_ids(
        self, collection: str, records: Sequence[VectorRecord]
    ) -> set[uuid.UUID]:
        result = await self._client.count(
            collection_name=collection,
            count_filter=qm.Filter(must=[qm.HasIdCondition(has_id=[str(r.id) for r in records])]),
            exact=True,
        )
        count = result.count
        if count == 0:
            return set()
        found = await self._client.scroll(
            collection_name=collection,
            scroll_filter=qm.Filter(must=[qm.HasIdCondition(has_id=[str(r.id) for r in records])]),
            limit=count,
            with_payload=False,
        )
        return {uuid.UUID(str(point.id)) for point in found[0]}

    def _mark(
        self, collection: str, records: Sequence[VectorRecord], stage: str, exc: BaseException
    ) -> tuple[SyncFailure, ...]:
        failures = tuple(
            SyncFailure(collection, record.id, stage, type(exc).__name__) for record in records
        )
        for failure in failures:
            self._replace_failure(failure)
        for record in records:
            self._failed_records[(collection, record.id)] = record
        return failures

    def _replace_failure(self, failure: SyncFailure) -> None:
        self._failures = [
            existing
            for existing in self._failures
            if (existing.collection, existing.record_id) != (failure.collection, failure.record_id)
        ]
        self._failures.append(failure)

    def _clear(self, collection: str, ids: Sequence[uuid.UUID]) -> None:
        id_set = set(ids)
        self._failures = [
            failure
            for failure in self._failures
            if not (failure.collection == collection and failure.record_id in id_set)
        ]
        for record_id in id_set:
            self._failed_records.pop((collection, record_id), None)
