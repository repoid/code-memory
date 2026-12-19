"""Integration tests for the Qdrant write path and reconciliation against a live Qdrant.

Skipped when Qdrant is unreachable. Collections are UUID-suffixed and torn down
so repeated runs stay idempotent.
"""

import hashlib
import os
import uuid
from collections.abc import AsyncIterator, Sequence

import pytest
from qdrant_client import AsyncQdrantClient
from qdrant_client.http.exceptions import UnexpectedResponse
from qdrant_client.http.models import Distance, PointStruct, VectorParams
from sqlalchemy.ext.asyncio import AsyncEngine

from code_memory.documentation import (
    ChunkInput,
    DocumentationChunkService,
    DocumentationSourceService,
    SourceInput,
)
from code_memory.embeddings import EmbeddingError, EmbeddingProvider, EmbeddingResult
from code_memory.memory import AgentMemoryService, MemoryInput
from code_memory.registry import ProjectRegistryService, RepositoryRegistryService
from code_memory.sync.reconcile import QdrantReconciler
from code_memory.sync.writepath import QdrantSyncService, VectorRecord

QDRANT_URL = os.environ.get("QDRANT_URL", "http://localhost:6333")
QDRANT_API_KEY = os.environ.get("QDRANT_API_KEY")

DIMENSIONS = 4


class FakeEmbeddingProvider(EmbeddingProvider):
    def __init__(self) -> None:
        self.fail = False

    @property
    def model(self) -> str:
        return "fake-model"

    @property
    def dimensions(self) -> int:
        return DIMENSIONS

    async def embed(self, texts: list[str]) -> EmbeddingResult:
        if self.fail:
            raise EmbeddingError("embed failed")
        return EmbeddingResult(
            vectors=[[0.1] * DIMENSIONS for _ in texts],
            model=self.model,
            dimensions=DIMENSIONS,
        )

    async def check(self) -> dict[str, object]:
        return {}

    async def close(self) -> None:
        pass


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


def _record(content_hash: str = "a" * 64) -> VectorRecord:
    return VectorRecord(
        id=uuid.uuid7(),
        text="def main():\n    return 0\n",
        payload={
            "project_id": str(uuid.uuid7()),
            "repository_id": str(uuid.uuid7()),
            "branch_id": str(uuid.uuid7()),
            "commit_sha": "a" * 40,
            "content_hash": content_hash,
        },
    )


async def _create_collection(client: AsyncQdrantClient, name: str) -> None:
    await client.create_collection(
        collection_name=name,
        vectors_config=VectorParams(size=DIMENSIONS, distance=Distance.COSINE),
    )


async def _delete_if_present(client: AsyncQdrantClient, name: str) -> None:
    try:
        await client.delete_collection(collection_name=name)
    except UnexpectedResponse as exc:
        if exc.status_code != 404:
            raise


async def _point_hashes(client: AsyncQdrantClient, name: str) -> dict[str, object]:
    points, _offset = await client.scroll(collection_name=name, limit=100, with_payload=True)
    return {str(point.id): (point.payload or {}).get("content_hash") for point in points}


async def _async_return(items: Sequence[VectorRecord]) -> Sequence[VectorRecord]:
    return items


async def test_reconciler_repairs_stale_point_against_live_qdrant(
    qdrant_client: AsyncQdrantClient,
) -> None:
    name = _collection_name("repair")
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(qdrant_client, provider)
    record = _record()
    try:
        await _create_collection(qdrant_client, name)

        synced = await service.sync_records(name, [record])
        assert synced.synced == 1

        await qdrant_client.upsert(
            collection_name=name,
            points=[
                PointStruct(
                    id=str(record.id),
                    vector=[0.2] * DIMENSIONS,
                    payload={**record.payload, "content_hash": "f" * 64},
                )
            ],
        )
        assert await _point_hashes(qdrant_client, name) == {str(record.id): "f" * 64}

        reconciler = QdrantReconciler(qdrant_client, service, lambda: _async_return([record]))
        summary = await reconciler.run(name)

        assert summary.scanned == 1
        assert summary.orphans_deleted == 1
        assert summary.backfilled == 1
        assert summary.failed == 0
        assert await _point_hashes(qdrant_client, name) == {str(record.id): "a" * 64}

        second = await reconciler.run(name)
        assert second.scanned == 1
        assert second.orphans_deleted == 0
        assert second.backfilled == 0
        assert second.failed == 0
    finally:
        await _delete_if_present(qdrant_client, name)


async def test_reconciler_repairs_point_missing_content_hash_against_live_qdrant(
    qdrant_client: AsyncQdrantClient,
) -> None:
    name = _collection_name("missing-hash")
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(qdrant_client, provider)
    record = _record()
    try:
        await _create_collection(qdrant_client, name)

        await qdrant_client.upsert(
            collection_name=name,
            points=[
                PointStruct(
                    id=str(record.id),
                    vector=[0.2] * DIMENSIONS,
                    payload={"id": str(record.id), "scope": "code"},
                )
            ],
        )
        assert await _point_hashes(qdrant_client, name) == {str(record.id): None}

        reconciler = QdrantReconciler(qdrant_client, service, lambda: _async_return([record]))
        summary = await reconciler.run(name)

        assert summary.scanned == 1
        assert summary.orphans_deleted == 1
        assert summary.backfilled == 1
        assert summary.failed == 0
        assert await _point_hashes(qdrant_client, name) == {str(record.id): "a" * 64}

        second = await reconciler.run(name)
        assert second.scanned == 1
        assert second.orphans_deleted == 0
        assert second.backfilled == 0
        assert second.failed == 0
    finally:
        await _delete_if_present(qdrant_client, name)


async def test_reconciler_deletes_orphan_without_backfill_against_live_qdrant(
    qdrant_client: AsyncQdrantClient,
) -> None:
    name = _collection_name("orphan")
    provider = FakeEmbeddingProvider()
    service = QdrantSyncService(qdrant_client, provider)
    record = _record()
    orphan_id = uuid.uuid7()
    try:
        await _create_collection(qdrant_client, name)

        await service.sync_records(name, [record])
        await qdrant_client.upsert(
            collection_name=name,
            points=[
                PointStruct(
                    id=str(orphan_id),
                    vector=[0.3] * DIMENSIONS,
                    payload={"id": str(orphan_id), "content_hash": "b" * 64},
                )
            ],
        )

        reconciler = QdrantReconciler(qdrant_client, service, lambda: _async_return([record]))
        summary = await reconciler.run(name)

        assert summary.orphans_deleted == 1
        assert summary.backfilled == 0
        assert await _point_hashes(qdrant_client, name) == {str(record.id): "a" * 64}
    finally:
        await _delete_if_present(qdrant_client, name)


async def test_retry_failed_resyncs_against_live_qdrant(
    qdrant_client: AsyncQdrantClient,
) -> None:
    name = _collection_name("retry")
    provider = FakeEmbeddingProvider()
    provider.fail = True
    service = QdrantSyncService(qdrant_client, provider)
    record = _record()
    try:
        await _create_collection(qdrant_client, name)

        failed = await service.sync_records(name, [record])
        assert failed.failed == 1
        assert len(service.failures) == 1

        provider.fail = False
        retry = await service.retry_failed(name)

        assert retry.synced == 1
        assert service.failures == ()
        assert await _point_hashes(qdrant_client, name) == {str(record.id): "a" * 64}
    finally:
        await _delete_if_present(qdrant_client, name)


async def test_memory_point_matches_its_postgresql_row_against_live_qdrant(
    qdrant_client: AsyncQdrantClient, db_engine: AsyncEngine
) -> None:
    name = _collection_name("memory")
    projects = ProjectRegistryService(db_engine)
    repositories = RepositoryRegistryService(db_engine)
    project = await projects.create_project(slug="memory-live", display_name="Memory Live")
    repository = await repositories.register_repository(
        project.id, "https://github.com/repoid/memory-live.git", name="memory-live"
    )
    sync = QdrantSyncService(qdrant_client, FakeEmbeddingProvider())
    memories = AgentMemoryService(db_engine, sync=sync, collection=name)
    try:
        await _create_collection(qdrant_client, name)

        memory = await memories.create_memory(
            MemoryInput(
                scope="repository",
                memory_type="decision",
                title="Live memory",
                content="Agent memories mirror into Qdrant with matching UUIDs.",
                project_id=project.id,
                repository_id=repository.id,
            )
        )

        points, _offset = await qdrant_client.scroll(
            collection_name=name, limit=10, with_payload=True
        )
        assert [str(point.id) for point in points] == [str(memory.id)]
        payload = points[0].payload or {}
        assert payload["id"] == str(memory.id)
        assert payload["scope"] == "repository"
        assert payload["project_id"] == str(project.id)
        assert payload["repository_id"] == str(repository.id)
        assert payload["content_hash"] == hashlib.sha256(memory.content.encode("utf-8")).hexdigest()

        await memories.delete_memory(
            memory.id, scope="repository", project_id=project.id, repository_id=repository.id
        )
        remaining, _offset = await qdrant_client.scroll(collection_name=name, limit=10)
        assert remaining == []
    finally:
        await _delete_if_present(qdrant_client, name)


async def test_documentation_chunk_points_match_their_postgresql_rows_against_live_qdrant(
    qdrant_client: AsyncQdrantClient, db_engine: AsyncEngine
) -> None:
    name = _collection_name("docchunks")
    projects = ProjectRegistryService(db_engine)
    repositories = RepositoryRegistryService(db_engine)
    project = await projects.create_project(slug="docs-live", display_name="Docs Live")
    repository = await repositories.register_repository(
        project.id, "https://github.com/repoid/docs-live.git", name="docs-live"
    )
    sync = QdrantSyncService(qdrant_client, FakeEmbeddingProvider())
    sources = DocumentationSourceService(db_engine, sync=sync, collection=name)
    chunks = DocumentationChunkService(db_engine, sync=sync, collection=name)
    try:
        await _create_collection(qdrant_client, name)

        source = await sources.create_source(
            SourceInput(
                scope="repository",
                source_type="text",
                title="Live docs",
                content="Documentation chunks carry their source scope.",
                project_id=project.id,
                repository_id=repository.id,
            )
        )
        created = await chunks.insert_chunks(
            source.id,
            [
                ChunkInput(ordinal=0, content="First chunk."),
                ChunkInput(ordinal=1, content="Second."),
            ],
            scope="repository",
            project_id=project.id,
            repository_id=repository.id,
        )

        points, _offset = await qdrant_client.scroll(
            collection_name=name, limit=10, with_payload=True
        )
        assert sorted(str(point.id) for point in points) == sorted(
            str(chunk.id) for chunk in created
        )
        payload = (
            next(point.payload for point in points if str(point.id) == str(created[0].id)) or {}
        )
        assert payload["scope"] == "repository"
        assert payload["source_id"] == str(source.id)
        assert payload["project_id"] == str(project.id)
        assert payload["repository_id"] == str(repository.id)
        assert payload["content_hash"] == created[0].content_hash

        await sources.delete_source(
            source.id, scope="repository", project_id=project.id, repository_id=repository.id
        )
        remaining, _offset = await qdrant_client.scroll(collection_name=name, limit=10)
        assert remaining == []
    finally:
        await _delete_if_present(qdrant_client, name)
