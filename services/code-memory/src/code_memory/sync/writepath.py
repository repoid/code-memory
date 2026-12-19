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
DELETE_FAILED = "delete_failed"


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


@dataclass(frozen=True)
class DeleteSummary:
    """Outcome of one mirrored delete (contract §3 delete path).

    ``deleted`` counts ids removed from Qdrant; ``failed`` counts ids whose
    delete failed. A failed delete is non-fatal — PostgreSQL is authoritative —
    but it stays visible here and in :attr:`QdrantSyncService.failures` so it is
    retried by :meth:`QdrantSyncService.retry_failed` instead of disappearing.
    """

    deleted: int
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
        self._pending_deletes: dict[str, list[uuid.UUID]] = {}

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

    async def delete_records(self, collection: str, ids: Sequence[uuid.UUID]) -> DeleteSummary:
        """Delete points by id, mirroring a PostgreSQL delete (contract §3, §7).

        A failed delete is non-fatal: the point lingers and reads ignore it
        because the PostgreSQL lookup misses. It is not silent, though — the
        ids are recorded as pending deletes with a ``DELETE_FAILED`` failure so
        :meth:`retry_failed` finishes the mirror later. The failed delete
        supersedes an older pending failed upsert for the same id, so retrying
        can never recreate a point whose row is gone; a later explicit upsert of
        a newly authoritative record supersedes the pending delete instead.
        """
        if not ids:
            return DeleteSummary(deleted=0, failed=0)
        points = qm.PointIdsList(points=[str(record_id) for record_id in ids])
        try:
            await self._client.delete(collection_name=collection, points_selector=points)
        except Exception as exc:  # noqa: BLE001
            failures = self._mark_deletes(collection, list(ids), exc)
            logger.warning(
                "Qdrant delete failed for %d point(s) in %s: %s",
                len(ids),
                collection,
                type(exc).__name__,
            )
            return DeleteSummary(deleted=0, failed=len(ids), failures=failures)
        self._clear(collection, list(ids))
        return DeleteSummary(deleted=len(ids), failed=0)

    async def retry_failed(self, collection: str) -> SyncSummary:
        """Re-sync preserved records, then retry pending deletes.

        Records that succeed are cleared from failure tracking by the
        write-path success path; records that fail again are re-marked with
        their latest failure information. Deletes that succeed are dropped from
        the pending set; deletes that fail again keep a single updated failure.
        Failures of other collections are untouched.
        """
        records = [
            record
            for (failed_collection, _record_id), record in self._failed_records.items()
            if failed_collection == collection
        ]
        summary = (
            await self.sync_records(collection, records)
            if records
            else SyncSummary(synced=0, skipped=0, failed=0)
        )
        deletes = await self._retry_deletes(collection)
        return SyncSummary(
            synced=summary.synced + deletes.deleted,
            skipped=summary.skipped,
            failed=summary.failed + deletes.failed,
            failures=(*summary.failures, *deletes.failures),
        )

    async def _retry_deletes(self, collection: str) -> DeleteSummary:
        pending = self._pending_deletes.get(collection, [])
        if not pending:
            return DeleteSummary(deleted=0, failed=0)
        return await self.delete_records(collection, list(pending))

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

    def _mark_deletes(
        self, collection: str, ids: Sequence[uuid.UUID], exc: BaseException
    ) -> tuple[SyncFailure, ...]:
        """Record ids whose mirrored delete failed, keeping one entry per id.

        The delete supersedes any older pending failed upsert for the same id:
        the stale record is dropped, so :meth:`retry_failed` cannot recreate a
        point whose PostgreSQL row is already gone. A repeated failure overwrites
        the earlier failure for the same id so the diagnostics describe the latest
        attempt, and the id stays pending so a later retry finishes the mirror.
        """
        pending = self._pending_deletes.setdefault(collection, [])
        seen = set(pending)
        for record_id in ids:
            if record_id not in seen:
                pending.append(record_id)
            self._failed_records.pop((collection, record_id), None)
        failures = tuple(
            SyncFailure(collection, record_id, DELETE_FAILED, type(exc).__name__)
            for record_id in ids
        )
        for failure in failures:
            self._replace_failure(failure)
        return failures

    def _forget_deletes(self, collection: str, ids: set[uuid.UUID]) -> None:
        pending = self._pending_deletes.get(collection)
        if pending is None:
            return
        remaining = [record_id for record_id in pending if record_id not in ids]
        if remaining:
            self._pending_deletes[collection] = remaining
        else:
            del self._pending_deletes[collection]

    def _clear(self, collection: str, ids: Sequence[uuid.UUID]) -> None:
        id_set = set(ids)
        self._failures = [
            failure
            for failure in self._failures
            if not (failure.collection == collection and failure.record_id in id_set)
        ]
        for record_id in id_set:
            self._failed_records.pop((collection, record_id), None)
        self._forget_deletes(collection, id_set)
