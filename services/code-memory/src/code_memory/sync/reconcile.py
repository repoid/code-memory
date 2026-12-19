"""Reconciliation skeleton: orphan cleanup and missing-point backfill.

uuid-qdrant-contract.md §5: PostgreSQL is authoritative. Qdrant points whose
UUID has no matching PostgreSQL row (or whose content_hash is stale) are
deleted; PostgreSQL rows with no Qdrant point are re-embedded and upserted
through the write-path service. Idempotent and safe to interrupt.
"""

import logging
from collections.abc import Awaitable, Callable, Sequence
from dataclasses import dataclass
from typing import Any

from qdrant_client import AsyncQdrantClient
from qdrant_client.http import models as qm

from code_memory.sync.writepath import QdrantSyncService, SyncSummary, VectorRecord

logger = logging.getLogger(__name__)

SCROLL_PAGE_SIZE = 256


@dataclass(frozen=True)
class ReconcileSummary:
    collection: str
    scanned: int
    orphans_deleted: int
    backfilled: int
    failed: int


class QdrantReconciler:
    """Periodic drift repair between a PostgreSQL source and one collection."""

    def __init__(
        self,
        client: AsyncQdrantClient,
        sync_service: QdrantSyncService,
        source: Callable[[], Awaitable[Sequence[VectorRecord]]],
    ) -> None:
        self._client = client
        self._sync = sync_service
        self._source = source

    async def run(self, collection: str) -> ReconcileSummary:
        records = list(await self._source())
        by_id = {str(record.id): record for record in records}
        points = await self._scroll_points(collection)
        points_by_id = {str(point.id): point for point in points}

        deleted = [
            point_id
            for point_id, point in points_by_id.items()
            if self._is_orphan(point, by_id.get(point_id))
        ]
        if deleted:
            await self._client.delete(
                collection_name=collection,
                points_selector=qm.PointIdsList(points=deleted),
            )
            logger.info(
                "Reconciliation deleted %d orphan/stale point(s) from %s", len(deleted), collection
            )

        deleted_ids = set(deleted)
        missing = [
            record
            for point_id, record in by_id.items()
            if point_id not in points_by_id or point_id in deleted_ids
        ]
        summary: SyncSummary = SyncSummary(synced=0, skipped=0, failed=0)
        if missing:
            summary = await self._sync.sync_records(collection, missing)
            logger.info(
                "Reconciliation backfilled %d point(s) into %s (%d failed)",
                summary.synced,
                collection,
                summary.failed,
            )

        return ReconcileSummary(
            collection=collection,
            scanned=len(points),
            orphans_deleted=len(deleted),
            backfilled=summary.synced,
            failed=summary.failed,
        )

    @staticmethod
    def _is_orphan(point: qm.Record, record: VectorRecord | None) -> bool:
        if record is None:
            return True
        payload_hash = (point.payload or {}).get("content_hash")
        return payload_hash is not None and payload_hash != record.payload.get("content_hash")

    async def _scroll_points(self, collection: str) -> list[qm.Record]:
        points: list[qm.Record] = []
        offset: Any = None
        while True:
            batch, offset = await self._client.scroll(
                collection_name=collection,
                limit=SCROLL_PAGE_SIZE,
                offset=offset,
                with_payload=True,
            )
            points.extend(batch)
            if offset is None:
                return points
