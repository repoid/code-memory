"""Unit tests for the Qdrant write path and reconciliation skeleton.

Uses a mocked Qdrant client and a fake embedding provider; no live services.
"""

import uuid
from types import SimpleNamespace
from unittest.mock import AsyncMock

import pytest
from qdrant_client.http import models as qm

from code_memory.embeddings import EmbeddingError, EmbeddingProvider, EmbeddingResult
from code_memory.sync.reconcile import QdrantReconciler, ReconcileSummary
from code_memory.sync.writepath import (
    DELETE_FAILED,
    EMBEDDING_FAILED,
    UPSERT_FAILED,
    DeleteSummary,
    QdrantSyncService,
    SyncSummary,
    VectorRecord,
)

DIMENSIONS = 4


class FakeEmbeddingProvider(EmbeddingProvider):
    def __init__(
        self,
        *,
        fail_embed: bool = False,
        vector_count: int | None = None,
    ) -> None:
        self._fail_embed = fail_embed
        self._vector_count = vector_count
        self.embed_calls: list[list[str]] = []

    @property
    def model(self) -> str:
        return "fake-model"

    @property
    def dimensions(self) -> int:
        return DIMENSIONS

    async def embed(self, texts: list[str]) -> EmbeddingResult:
        self.embed_calls.append(list(texts))
        if self._fail_embed:
            raise EmbeddingError("embed failed")
        count = len(texts) if self._vector_count is None else self._vector_count
        return EmbeddingResult(
            vectors=[[0.1] * DIMENSIONS for _ in range(count)],
            model=self.model,
            dimensions=DIMENSIONS,
        )

    async def check(self) -> dict[str, object]:
        return {}

    async def close(self) -> None:
        pass


def _record(file_path: str = "src/app.py") -> VectorRecord:
    return VectorRecord(
        id=uuid.uuid7(),
        text=f"def main():\n    return 0\n# {file_path}\n",
        payload={
            "project_id": str(uuid.uuid7()),
            "repository_id": str(uuid.uuid7()),
            "branch_id": str(uuid.uuid7()),
            "commit_sha": "a" * 40,
            "content_hash": uuid.uuid4().hex + uuid.uuid4().hex,
        },
    )


def _mock_client() -> AsyncMock:
    client = AsyncMock()
    client.upsert.return_value = SimpleNamespace(status="completed")
    return client


async def test_sync_records_upserts_uuid_points_with_scope_payload() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    records = [_record(), _record()]

    summary = await service.sync_records("code_chunks", records)

    assert summary.synced == 2
    assert summary.failed == 0
    client.upsert.assert_awaited_once()
    points = client.upsert.await_args.kwargs["points"]
    assert [point.id for point in points] == [str(record.id) for record in records]
    for point, record in zip(points, records, strict=True):
        assert point.payload["id"] == str(record.id)
        assert point.payload["repository_id"] == record.payload["repository_id"]
        assert point.payload["content_hash"] == record.payload["content_hash"]
        assert point.payload["embedding_model"] == "fake-model"
        assert point.payload["embedding_dimensions"] == DIMENSIONS


async def test_sync_records_empty_batch_is_noop() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)

    summary = await service.sync_records("code_chunks", [])

    assert summary == SyncSummary(synced=0, skipped=0, failed=0)
    assert provider.embed_calls == []
    client.upsert.assert_not_awaited()


async def test_embedding_failure_marks_all_records() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider(fail_embed=True)
    service = QdrantSyncService(client, provider)
    records = [_record(), _record()]

    summary = await service.sync_records("code_chunks", records)

    assert summary.synced == 0
    assert summary.failed == 2
    assert [failure.stage for failure in summary.failures] == [EMBEDDING_FAILED] * 2
    assert {failure.record_id for failure in summary.failures} == {record.id for record in records}
    assert service.failures == summary.failures
    client.upsert.assert_not_awaited()


async def test_upsert_failure_marks_all_records() -> None:
    client = _mock_client()
    client.upsert.side_effect = RuntimeError("qdrant down")
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    records = [_record()]

    summary = await service.sync_records("code_chunks", records)

    assert summary.failed == 1
    assert summary.failures[0].stage == UPSERT_FAILED
    assert summary.failures[0].error_type == "RuntimeError"


async def test_vector_count_mismatch_marks_embedding_failed() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider(vector_count=1)
    service = QdrantSyncService(client, provider)

    summary = await service.sync_records("code_chunks", [_record(), _record()])

    assert summary.failed == 2
    assert summary.failures[0].stage == EMBEDDING_FAILED
    client.upsert.assert_not_awaited()


async def test_skip_existing_only_syncs_missing_records() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    existing, missing = _record(), _record()
    client.count.return_value = SimpleNamespace(count=1)
    client.scroll.return_value = ([SimpleNamespace(id=str(existing.id))], None)

    summary = await service.sync_records("code_chunks", [existing, missing], skip_existing=True)

    assert summary.synced == 1
    assert summary.skipped == 1
    assert provider.embed_calls == [[missing.text]]
    points = client.upsert.await_args.kwargs["points"]
    assert [point.id for point in points] == [str(missing.id)]


async def test_retry_failed_resyncs_marked_records() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider(fail_embed=True)
    service = QdrantSyncService(client, provider)
    records = [_record()]

    first = await service.sync_records("code_chunks", records)
    assert first.failed == 1

    provider._fail_embed = False
    retry = await service.retry_failed("code_chunks")

    assert retry.synced == 1
    assert retry.failed == 0
    assert service.failures == ()
    assert provider.embed_calls[-1] == [records[0].text]


async def test_retry_failure_keeps_record_tracked_when_retry_fails_again() -> None:
    client = _mock_client()
    client.upsert.side_effect = RuntimeError("qdrant down")
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    record = _record()

    first = await service.sync_records("code_chunks", [record])
    assert first.failed == 1

    retry = await service.retry_failed("code_chunks")

    assert retry.synced == 0
    assert retry.failed == 1
    assert len(service.failures) == 1
    assert service.failures[0].record_id == record.id
    assert service.failures[0].collection == "code_chunks"
    assert service.failures[0].stage == UPSERT_FAILED
    assert service.failures[0].error_type == "RuntimeError"


async def test_retry_success_clears_that_records_failure_state() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider(fail_embed=True)
    service = QdrantSyncService(client, provider)
    record = _record()

    failed = await service.sync_records("code_chunks", [record])
    assert failed.failed == 1
    assert len(service.failures) == 1

    provider._fail_embed = False
    retry = await service.retry_failed("code_chunks")

    assert retry.synced == 1
    assert service.failures == ()

    repeated = await service.retry_failed("code_chunks")
    assert repeated == SyncSummary(synced=0, skipped=0, failed=0)


async def test_retry_failed_only_retries_requested_collection() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider(fail_embed=True)
    service = QdrantSyncService(client, provider)
    record_a = _record()
    record_b = _record()

    await service.sync_records("code_chunks", [record_a])
    await service.sync_records("agent_memories", [record_b])
    assert len(service.failures) == 2

    provider._fail_embed = False
    retry = await service.retry_failed("code_chunks")

    assert retry.synced == 1
    assert client.upsert.await_args.kwargs["collection_name"] == "code_chunks"
    assert [failure.record_id for failure in service.failures] == [record_b.id]
    assert service.failures[0].collection == "agent_memories"


async def test_mixed_success_and_failure_batches_retain_remaining_failures() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider(fail_embed=True)
    service = QdrantSyncService(client, provider)
    failed_record, ok_record = _record(), _record()

    failed = await service.sync_records("code_chunks", [failed_record])
    assert failed.failed == 1

    provider._fail_embed = False
    ok = await service.sync_records("code_chunks", [ok_record])
    assert ok.synced == 1
    assert ok.failed == 0

    assert [failure.record_id for failure in service.failures] == [failed_record.id]
    assert service.failures[0].collection == "code_chunks"


# ---------------------------------------------------------------------------
# Delete path: visibility and retryability of a failed mirrored delete
# ---------------------------------------------------------------------------


async def test_delete_records_reports_the_deleted_count() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    ids = [_record().id, _record().id]

    summary = await service.delete_records("code_chunks", ids)

    assert summary == DeleteSummary(deleted=2, failed=0)
    assert service.failures == ()
    client.delete.assert_awaited_once()


async def test_delete_records_without_ids_is_a_noop() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)

    summary = await service.delete_records("code_chunks", [])

    assert summary == DeleteSummary(deleted=0, failed=0)
    client.delete.assert_not_awaited()


async def test_failed_delete_is_recorded_as_a_diagnostic() -> None:
    client = _mock_client()
    client.delete.side_effect = RuntimeError("qdrant down")
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    record = _record()

    summary = await service.delete_records("code_chunks", [record.id])

    assert summary.deleted == 0
    assert summary.failed == 1
    assert len(summary.failures) == 1
    assert summary.failures[0].collection == "code_chunks"
    assert summary.failures[0].record_id == record.id
    assert summary.failures[0].stage == DELETE_FAILED
    assert summary.failures[0].error_type == "RuntimeError"
    assert service.failures == summary.failures


async def test_retry_failed_finishes_a_failed_delete() -> None:
    client = _mock_client()
    client.delete.side_effect = RuntimeError("qdrant down")
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    record = _record()

    await service.delete_records("code_chunks", [record.id])

    client.delete.side_effect = None
    retry = await service.retry_failed("code_chunks")

    assert retry == SyncSummary(synced=1, skipped=0, failed=0)
    assert service.failures == ()
    client.delete.assert_awaited_with(
        collection_name="code_chunks", points_selector=qm.PointIdsList(points=[str(record.id)])
    )


async def test_retry_failed_keeps_one_failure_per_pending_delete_id() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    records = [_record(), _record()]

    client.delete.side_effect = RuntimeError("qdrant down")
    await service.delete_records("code_chunks", [record.id for record in records])
    assert len(service.failures) == 2

    client.delete.side_effect = ValueError("still down")
    retry = await service.retry_failed("code_chunks")

    assert retry.synced == 0
    assert retry.failed == 2
    assert len(service.failures) == 2
    assert {failure.record_id for failure in service.failures} == {record.id for record in records}
    assert all(failure.stage == DELETE_FAILED for failure in service.failures)
    assert all(failure.error_type == "ValueError" for failure in service.failures)


async def test_repeated_failure_for_one_id_keeps_a_single_failure() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    record = _record()

    client.delete.side_effect = RuntimeError("first")
    await service.delete_records("code_chunks", [record.id])
    client.delete.side_effect = RuntimeError("second")
    await service.delete_records("code_chunks", [record.id])

    assert len(service.failures) == 1
    assert service.failures[0].record_id == record.id
    assert service.failures[0].stage == DELETE_FAILED


async def test_successful_upsert_clears_a_pending_delete() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    record = _record()

    client.delete.side_effect = RuntimeError("qdrant down")
    await service.delete_records("code_chunks", [record.id])
    assert len(service.failures) == 1

    client.delete.side_effect = None
    retry = await service.retry_failed("code_chunks")

    assert retry.synced == 1
    assert service.failures == ()

    client.delete.side_effect = RuntimeError("qdrant down")
    second = await service.delete_records("code_chunks", [record.id])

    assert second.deleted == 0
    assert second.failed == 1
    assert len(second.failures) == 1


async def test_delete_supersedes_a_stale_failed_upsert() -> None:
    """A failed delete must drop the stale upsert so retry cannot revive it."""
    client = _mock_client()
    client.upsert.side_effect = RuntimeError("qdrant down")
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    record = _record()

    upsert_failure = await service.sync_records("code_chunks", [record])

    assert upsert_failure.failed == 1
    assert upsert_failure.failures[0].stage == UPSERT_FAILED
    assert client.upsert.await_count == 1
    assert provider.embed_calls == [[record.text]]

    client.delete.side_effect = RuntimeError("still down")
    delete_failure = await service.delete_records("code_chunks", [record.id])

    assert delete_failure.failed == 1
    assert [failure.stage for failure in service.failures] == [DELETE_FAILED]

    client.upsert.side_effect = None
    client.delete.side_effect = None
    retry = await service.retry_failed("code_chunks")

    assert retry.synced == 1
    assert retry.failed == 0
    assert service.failures == ()
    assert client.upsert.await_count == 1
    assert provider.embed_calls == [[record.text]]
    client.delete.assert_awaited_with(
        collection_name="code_chunks", points_selector=qm.PointIdsList(points=[str(record.id)])
    )


async def test_superseded_upsert_stays_stale_while_the_delete_keeps_failing() -> None:
    client = _mock_client()
    client.upsert.side_effect = RuntimeError("qdrant down")
    client.delete.side_effect = RuntimeError("qdrant down")
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    record = _record()

    await service.sync_records("code_chunks", [record])
    await service.delete_records("code_chunks", [record.id])

    client.delete.side_effect = None
    retry = await service.retry_failed("code_chunks")

    assert retry.synced == 1
    assert retry.failed == 0
    assert client.upsert.await_count == 1

    client.delete.side_effect = RuntimeError("down again")
    repeated = await service.delete_records("code_chunks", [record.id])

    assert repeated.failed == 1
    assert len(service.failures) == 1
    assert service.failures[0].stage == DELETE_FAILED
    assert service.failures[0].record_id == record.id


async def test_later_upsert_supersedes_a_pending_delete() -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    record = _record()

    client.delete.side_effect = RuntimeError("qdrant down")
    await service.delete_records("code_chunks", [record.id])

    client.delete.side_effect = None
    superseding = await service.sync_records("code_chunks", [record])

    assert superseding.synced == 1
    assert service.failures == ()

    retry = await service.retry_failed("code_chunks")

    assert retry == SyncSummary(synced=0, skipped=0, failed=0)
    assert client.delete.await_count == 1


async def test_pending_delete_in_another_collection_is_unaffected() -> None:
    client = _mock_client()
    client.delete.side_effect = RuntimeError("qdrant down")
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(client, provider)
    first, second = _record(), _record()

    await service.delete_records("code_chunks", [first.id])
    await service.delete_records("agent_memories", [second.id])

    client.delete.side_effect = None
    retry = await service.retry_failed("code_chunks")

    assert retry.synced == 1
    assert retry.failed == 0
    assert [failure.record_id for failure in service.failures] == [second.id]
    assert service.failures[0].collection == "agent_memories"
    assert service.failures[0].stage == DELETE_FAILED
    assert client.delete.await_count == 3
    assert client.delete.await_args.kwargs["collection_name"] == "code_chunks"


# ---------------------------------------------------------------------------
# Reconciliation skeleton
# ---------------------------------------------------------------------------


def _point(point_id: uuid.UUID, content_hash: str | None) -> SimpleNamespace:
    payload: dict[str, object] = {}
    if content_hash is not None:
        payload["content_hash"] = content_hash
    return SimpleNamespace(id=str(point_id), payload=payload)


async def test_reconciler_deletes_orphans_and_backfills_missing() -> None:
    client = AsyncMock()
    sync_service = AsyncMock()
    synced_record = _record()
    missing_record = _record()
    orphan_id = uuid.uuid7()
    client.scroll.return_value = (
        [
            _point(synced_record.id, str(synced_record.payload["content_hash"])),
            _point(orphan_id, None),
        ],
        None,
    )
    sync_service.sync_records.return_value = SyncSummary(synced=1, skipped=0, failed=0)
    reconciler = QdrantReconciler(
        client, sync_service, lambda: _async_return([synced_record, missing_record])
    )

    summary = await reconciler.run("code_chunks")

    assert summary.scanned == 2
    assert summary.orphans_deleted == 1
    assert summary.backfilled == 1
    client.delete.assert_awaited_once()
    selector = client.delete.await_args.kwargs["points_selector"]
    assert isinstance(selector, qm.PointIdsList)
    assert selector.points == [str(orphan_id)]
    sync_service.sync_records.assert_awaited_once()
    assert [record.id for record in sync_service.sync_records.await_args.args[1]] == [
        missing_record.id
    ]


async def test_reconciler_deletes_stale_point_and_backfills_in_same_run() -> None:
    client = AsyncMock()
    sync_service = AsyncMock()
    record = _record()
    client.scroll.return_value = (
        [_point(record.id, "f" * 64)],
        None,
    )
    sync_service.sync_records.return_value = SyncSummary(synced=1, skipped=0, failed=0)
    reconciler = QdrantReconciler(client, sync_service, lambda: _async_return([record]))

    summary = await reconciler.run("code_chunks")

    assert summary.scanned == 1
    assert summary.orphans_deleted == 1
    assert summary.backfilled == 1
    assert summary.failed == 0
    selector = client.delete.await_args.kwargs["points_selector"]
    assert isinstance(selector, qm.PointIdsList)
    assert selector.points == [str(record.id)]
    sync_service.sync_records.assert_awaited_once()
    assert sync_service.sync_records.await_args.args[0] == "code_chunks"
    assert [backfilled.id for backfilled in sync_service.sync_records.await_args.args[1]] == [
        record.id
    ]


async def test_reconciler_treats_point_without_content_hash_as_stale() -> None:
    client = AsyncMock()
    sync_service = AsyncMock()
    record = _record()
    client.scroll.return_value = (
        [_point(record.id, None)],
        None,
    )
    sync_service.sync_records.return_value = SyncSummary(synced=1, skipped=0, failed=0)
    reconciler = QdrantReconciler(client, sync_service, lambda: _async_return([record]))

    summary = await reconciler.run("code_chunks")

    assert summary.scanned == 1
    assert summary.orphans_deleted == 1
    assert summary.backfilled == 1
    assert summary.failed == 0
    selector = client.delete.await_args.kwargs["points_selector"]
    assert isinstance(selector, qm.PointIdsList)
    assert selector.points == [str(record.id)]
    sync_service.sync_records.assert_awaited_once()
    assert [backfilled.id for backfilled in sync_service.sync_records.await_args.args[1]] == [
        record.id
    ]


async def test_reconciler_treats_null_content_hash_as_stale() -> None:
    client = AsyncMock()
    sync_service = AsyncMock()
    record = _record()
    client.scroll.return_value = (
        [SimpleNamespace(id=str(record.id), payload={"content_hash": None})],
        None,
    )
    sync_service.sync_records.return_value = SyncSummary(synced=1, skipped=0, failed=0)
    reconciler = QdrantReconciler(client, sync_service, lambda: _async_return([record]))

    summary = await reconciler.run("code_chunks")

    assert summary.orphans_deleted == 1
    assert summary.backfilled == 1
    selector = client.delete.await_args.kwargs["points_selector"]
    assert selector.points == [str(record.id)]
    sync_service.sync_records.assert_awaited_once()


async def test_reconciler_orphan_point_is_deleted_without_backfill() -> None:
    client = AsyncMock()
    sync_service = AsyncMock()
    kept_record = _record()
    orphan_id = uuid.uuid7()
    client.scroll.return_value = (
        [
            _point(kept_record.id, str(kept_record.payload["content_hash"])),
            _point(orphan_id, None),
        ],
        None,
    )
    reconciler = QdrantReconciler(client, sync_service, lambda: _async_return([kept_record]))

    summary = await reconciler.run("code_chunks")

    assert summary.orphans_deleted == 1
    assert summary.backfilled == 0
    selector = client.delete.await_args.kwargs["points_selector"]
    assert isinstance(selector, qm.PointIdsList)
    assert selector.points == [str(orphan_id)]
    sync_service.sync_records.assert_not_awaited()


async def test_reconciler_after_successful_repair_reports_no_drift() -> None:
    client = AsyncMock()
    sync_service = AsyncMock()
    record = _record()
    client.scroll.side_effect = [
        ([_point(record.id, "f" * 64)], None),
        ([_point(record.id, str(record.payload["content_hash"]))], None),
    ]
    sync_service.sync_records.return_value = SyncSummary(synced=1, skipped=0, failed=0)
    reconciler = QdrantReconciler(client, sync_service, lambda: _async_return([record]))

    first = await reconciler.run("code_chunks")
    assert first.orphans_deleted == 1
    assert first.backfilled == 1

    second = await reconciler.run("code_chunks")

    assert second == ReconcileSummary(
        collection="code_chunks", scanned=1, orphans_deleted=0, backfilled=0, failed=0
    )
    assert client.delete.await_count == 1
    assert sync_service.sync_records.await_count == 1


async def test_reconciler_handles_multiple_scroll_pages() -> None:
    client = AsyncMock()
    sync_service = AsyncMock()
    first_record, stale_record = _record(), _record()
    client.scroll.side_effect = [
        (
            [_point(first_record.id, str(first_record.payload["content_hash"]))],
            256,
        ),
        ([_point(stale_record.id, "f" * 64)], None),
    ]
    sync_service.sync_records.return_value = SyncSummary(synced=1, skipped=0, failed=0)
    reconciler = QdrantReconciler(
        client, sync_service, lambda: _async_return([first_record, stale_record])
    )

    summary = await reconciler.run("code_chunks")

    assert summary.scanned == 2
    assert summary.orphans_deleted == 1
    assert summary.backfilled == 1
    assert client.scroll.await_count == 2
    assert client.scroll.await_args_list[1].kwargs["offset"] == 256
    backfilled = sync_service.sync_records.await_args.args[1]
    assert [record.id for record in backfilled] == [stale_record.id]


async def test_reconciler_without_drift_is_noop() -> None:
    client = AsyncMock()
    sync_service = AsyncMock()
    record = _record()
    client.scroll.return_value = (
        [_point(record.id, str(record.payload["content_hash"]))],
        None,
    )
    reconciler = QdrantReconciler(client, sync_service, lambda: _async_return([record]))

    summary = await reconciler.run("code_chunks")

    assert summary == ReconcileSummary(
        collection="code_chunks", scanned=1, orphans_deleted=0, backfilled=0, failed=0
    )
    client.delete.assert_not_awaited()
    sync_service.sync_records.assert_not_awaited()


async def _async_return(items: list[VectorRecord]) -> list[VectorRecord]:
    return items


@pytest.mark.parametrize("stage", [EMBEDDING_FAILED, UPSERT_FAILED, DELETE_FAILED])
async def test_failure_stage_constants_are_stable(stage: str) -> None:
    assert stage in ("embedding_failed", "upsert_failed", "delete_failed")
