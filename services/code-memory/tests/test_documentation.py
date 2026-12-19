"""Tests for documentation source and chunk persistence (CM-02-M2 Step 7).

PostgreSQL integration tests run against the migrated scratch database. The
derived Qdrant write path is exercised against a mocked client and a fake
embedding provider so failure modes can be injected without a live vector store;
live-collection behaviour is covered in test_qdrant_sync_integration.py.
"""

import uuid
from types import SimpleNamespace
from unittest.mock import AsyncMock

import pytest
from sqlalchemy import select
from sqlalchemy.ext.asyncio import AsyncEngine

from code_memory.db_models.documentation import DocumentationChunk, DocumentationSource
from code_memory.db_models.registry import Project, Repository
from code_memory.documentation import (
    ChunkConflictError,
    ChunkInput,
    DocumentationChunkNotFoundError,
    DocumentationChunkService,
    DocumentationSourceNotFoundError,
    DocumentationSourceService,
    InvalidChunkInputError,
    InvalidSourceInputError,
    SourceConflictError,
    SourceInput,
    SourceUpdate,
    content_hash,
)
from code_memory.embeddings import EmbeddingError, EmbeddingProvider, EmbeddingResult
from code_memory.registry import (
    ProjectNotFoundError,
    ProjectRegistryService,
    RepositoryNotFoundError,
    RepositoryRegistryService,
)
from code_memory.sync import QdrantSyncService

DIMENSIONS = 4
CHUNK_COLLECTION = "documentation_chunks"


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


def _source(**overrides: object) -> SourceInput:
    defaults: dict[str, object] = {
        "scope": "global",
        "source_type": "text",
        "title": "Architecture overview",
        "content": "The service keeps PostgreSQL authoritative.",
    }
    defaults.update(overrides)
    return SourceInput(**defaults)  # type: ignore[arg-type]


def _chunk(ordinal: int, **overrides: object) -> ChunkInput:
    defaults: dict[str, object] = {
        "ordinal": ordinal,
        "content": f"Chunk {ordinal} of the architecture overview.",
    }
    defaults.update(overrides)
    return ChunkInput(**defaults)  # type: ignore[arg-type]


async def _register(engine: AsyncEngine, slug: str) -> tuple[Project, Repository]:
    projects = ProjectRegistryService(engine)
    repositories = RepositoryRegistryService(engine)
    project = await projects.create_project(slug=slug, display_name=slug.title())
    repository = await repositories.register_repository(
        project.id, f"https://github.com/repoid/{slug}.git", name=slug
    )
    return project, repository


def _mock_client() -> AsyncMock:
    client = AsyncMock()
    client.upsert.return_value = SimpleNamespace(status="completed")
    client.delete.return_value = SimpleNamespace(status="completed")
    return client


def _source_service(
    engine: AsyncEngine, client: AsyncMock | None = None
) -> DocumentationSourceService:
    if client is None:
        return DocumentationSourceService(engine)
    return DocumentationSourceService(
        engine, sync=QdrantSyncService(client, FakeEmbeddingProvider()), collection=CHUNK_COLLECTION
    )


def _chunk_service(
    engine: AsyncEngine, client: AsyncMock | None = None
) -> DocumentationChunkService:
    if client is None:
        return DocumentationChunkService(engine)
    return DocumentationChunkService(
        engine, sync=QdrantSyncService(client, FakeEmbeddingProvider()), collection=CHUNK_COLLECTION
    )


def _sync(service: DocumentationChunkService) -> QdrantSyncService:
    """The service's write path, narrowed so the type checker accepts it."""
    sync = service._sync
    assert sync is not None
    return sync


# ---------------------------------------------------------------------------
# Scope and ownership lattice
# ---------------------------------------------------------------------------


async def test_create_global_source_carries_no_ownership(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    source = await service.create_source(_source())
    assert source.scope == "global"
    assert source.project_id is None
    assert source.repository_id is None
    assert source.content_hash == content_hash(_source().content)


async def test_global_source_rejects_ownership_columns(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(_source(project_id=project.id))


async def test_global_source_rejects_repository_without_project(db_engine: AsyncEngine) -> None:
    _project, repository = await _register(db_engine, "alpha")
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(_source(repository_id=repository.id))


async def test_project_scope_requires_project_id(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(_source(scope="project"))


async def test_project_scope_rejects_repository(db_engine: AsyncEngine) -> None:
    project, repository = await _register(db_engine, "alpha")
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(
            _source(scope="project", project_id=project.id, repository_id=repository.id)
        )


async def test_repository_scope_requires_project_and_repository(db_engine: AsyncEngine) -> None:
    _project, repository = await _register(db_engine, "alpha")
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(_source(scope="repository", repository_id=repository.id))


async def test_repository_scope_carries_project_and_repository(db_engine: AsyncEngine) -> None:
    project, repository = await _register(db_engine, "alpha")
    service = _source_service(db_engine)
    source = await service.create_source(
        _source(scope="repository", project_id=project.id, repository_id=repository.id)
    )
    assert source.scope == "repository"
    assert source.project_id == project.id
    assert source.repository_id == repository.id


async def test_project_scope_carries_only_its_project(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    service = _source_service(db_engine)
    source = await service.create_source(_source(scope="project", project_id=project.id))
    assert source.project_id == project.id
    assert source.repository_id is None


async def test_repository_of_another_project_is_rejected(db_engine: AsyncEngine) -> None:
    alpha_project, _alpha_repository = await _register(db_engine, "alpha")
    _beta_project, beta_repository = await _register(db_engine, "beta")
    service = _source_service(db_engine)
    with pytest.raises(RepositoryNotFoundError):
        await service.create_source(
            _source(
                scope="repository", project_id=alpha_project.id, repository_id=beta_repository.id
            )
        )


async def test_unknown_project_is_rejected(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(ProjectNotFoundError):
        await service.create_source(_source(scope="project", project_id=uuid.uuid7()))


async def test_unknown_scope_is_rejected(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(_source(scope="workspace"))


# ---------------------------------------------------------------------------
# Field validation and content-hash identity
# ---------------------------------------------------------------------------


async def test_unknown_source_type_is_rejected(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(_source(source_type="wiki"))


async def test_blank_title_or_content_is_rejected(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(_source(title="   "))
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(_source(content=""))


async def test_blank_uri_is_rejected(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(_source(source_type="url", uri="  "))


async def test_url_source_requires_a_uri(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(_source(source_type="url"))


async def test_text_source_carries_no_uri(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(_source(source_type="text", uri="https://example.org"))


async def test_file_source_may_carry_a_uri(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    created = await service.create_source(_source(source_type="file", uri="https://example.org"))
    assert created.source_type == "file"
    assert created.uri == "https://example.org"


async def test_update_to_url_source_needs_a_uri(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    source = await service.create_source(_source(source_type="file"))
    with pytest.raises(InvalidSourceInputError):
        await service.update_source(source.id, SourceUpdate(source_type="url"), scope="global")


async def test_update_to_text_source_must_drop_its_uri(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    source = await service.create_source(_source(source_type="url", uri="https://example.org"))
    with pytest.raises(InvalidSourceInputError):
        await service.update_source(source.id, SourceUpdate(source_type="text"), scope="global")


async def test_clearing_the_uri_of_a_url_source_is_rejected(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    source = await service.create_source(_source(source_type="url", uri="https://example.org"))
    with pytest.raises(InvalidSourceInputError):
        await service.update_source(source.id, SourceUpdate(clear_uri=True), scope="global")


async def test_supplied_content_hash_must_match_content(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(_source(content_hash="f" * 64))


async def test_commit_sha_is_not_accepted_as_content_hash(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.create_source(_source(content_hash="a" * 40))


async def test_matching_content_hash_is_accepted(db_engine: AsyncEngine) -> None:
    source = _source()
    service = _source_service(db_engine)
    created = await service.create_source(
        _source(content=source.content, content_hash=content_hash(source.content))
    )
    assert created.content_hash == content_hash(source.content)


async def test_source_id_is_a_uuid7(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    source = await service.create_source(_source())
    assert source.id.version == 7


# ---------------------------------------------------------------------------
# Retrieval, listing, and isolation
# ---------------------------------------------------------------------------


async def test_get_source_by_id(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    source = await service.create_source(_source())
    assert (await service.get_source(source.id, scope="global")).id == source.id


async def test_unknown_source_raises(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(DocumentationSourceNotFoundError):
        await service.get_source(uuid.uuid7(), scope="global")


async def test_get_source_with_mismatched_scope_raises(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    service = _source_service(db_engine)
    source = await service.create_source(_source())
    with pytest.raises(DocumentationSourceNotFoundError):
        await service.get_source(source.id, scope="project", project_id=project.id)


async def test_get_source_with_mismatched_project_raises(db_engine: AsyncEngine) -> None:
    alpha, _alpha_repository = await _register(db_engine, "alpha")
    beta, _beta_repository = await _register(db_engine, "beta")
    service = _source_service(db_engine)
    source = await service.create_source(_source(scope="project", project_id=alpha.id))

    with pytest.raises(DocumentationSourceNotFoundError):
        await service.get_source(source.id, scope="project", project_id=beta.id)


async def test_list_sources_is_scoped_to_one_project(db_engine: AsyncEngine) -> None:
    alpha, _alpha_repository = await _register(db_engine, "alpha")
    _beta, _beta_repository = await _register(db_engine, "beta")
    service = _source_service(db_engine)
    await service.create_source(_source(scope="project", project_id=alpha.id))
    await service.create_source(_source(scope="project", project_id=_beta.id))
    await service.create_source(_source())

    found = await service.list_sources(scope="project", project_id=alpha.id)

    assert [row.project_id for row in found] == [alpha.id]


async def test_list_sources_does_not_return_another_repository(db_engine: AsyncEngine) -> None:
    alpha, alpha_repository = await _register(db_engine, "alpha")
    beta, beta_repository = await _register(db_engine, "beta")
    service = _source_service(db_engine)
    await service.create_source(
        _source(scope="repository", project_id=alpha.id, repository_id=alpha_repository.id)
    )
    await service.create_source(
        _source(scope="repository", project_id=beta.id, repository_id=beta_repository.id)
    )

    found = await service.list_sources(
        scope="repository", project_id=alpha.id, repository_id=alpha_repository.id
    )

    assert [row.repository_id for row in found] == [alpha_repository.id]


async def test_list_sources_paginates(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    service = _source_service(db_engine)
    for index in range(3):
        await service.create_source(
            _source(scope="project", project_id=project.id, content=f"Document {index} body.")
        )

    page = await service.list_sources(scope="project", project_id=project.id, limit=2, offset=1)

    assert len(page) == 2


async def test_list_sources_rejects_invalid_pagination(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.list_sources(scope="global", limit=0)
    with pytest.raises(InvalidSourceInputError):
        await service.list_sources(scope="global", offset=-1)


async def test_list_sources_rejects_project_scope_without_project(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.list_sources(scope="project")


async def test_global_source_is_not_found_in_a_scoped_context(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    service = _source_service(db_engine)
    source = await service.create_source(_source())

    assert (await service.get_source(source.id, scope="global")).id == source.id
    with pytest.raises(DocumentationSourceNotFoundError):
        await service.get_source(source.id, scope="project", project_id=project.id)


async def test_update_and_delete_respect_the_context(db_engine: AsyncEngine) -> None:
    alpha, _alpha_repository = await _register(db_engine, "alpha")
    beta, _beta_repository = await _register(db_engine, "beta")
    service = _source_service(db_engine)
    source = await service.create_source(_source(scope="project", project_id=alpha.id))

    with pytest.raises(DocumentationSourceNotFoundError):
        await service.update_source(
            source.id, SourceUpdate(title="Renamed"), scope="project", project_id=beta.id
        )
    with pytest.raises(DocumentationSourceNotFoundError):
        await service.delete_source(source.id, scope="project", project_id=beta.id)

    async with db_engine.connect() as connection:
        title = (
            await connection.execute(
                select(DocumentationSource.title).where(DocumentationSource.id == source.id)
            )
        ).scalar_one()
    assert title == source.title


async def test_inconsistent_context_is_rejected(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(InvalidSourceInputError):
        await service.get_source(uuid.uuid7(), scope="global", project_id=uuid.uuid7())
    with pytest.raises(InvalidSourceInputError):
        await service.get_source(uuid.uuid7(), scope="project")
    with pytest.raises(InvalidSourceInputError):
        await service.get_source(uuid.uuid7(), scope="repository", project_id=uuid.uuid7())
    with pytest.raises(InvalidSourceInputError):
        await service.update_source(
            uuid.uuid7(), SourceUpdate(title="Renamed"), scope="global", repository_id=uuid.uuid7()
        )


# ---------------------------------------------------------------------------
# Duplicate content rejection (OQ-5 default)
# ---------------------------------------------------------------------------


async def test_duplicate_global_content_is_rejected(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    await service.create_source(_source())
    with pytest.raises(SourceConflictError) as excinfo:
        await service.create_source(_source())
    assert excinfo.value.code == "source_conflict"
    assert excinfo.value.scope == "global"


async def test_duplicate_project_content_is_rejected(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    service = _source_service(db_engine)
    await service.create_source(_source(scope="project", project_id=project.id))
    with pytest.raises(SourceConflictError):
        await service.create_source(_source(scope="project", project_id=project.id))


async def test_duplicate_repository_content_is_rejected(db_engine: AsyncEngine) -> None:
    project, repository = await _register(db_engine, "alpha")
    service = _source_service(db_engine)
    await service.create_source(
        _source(scope="repository", project_id=project.id, repository_id=repository.id)
    )
    with pytest.raises(SourceConflictError):
        await service.create_source(
            _source(scope="repository", project_id=project.id, repository_id=repository.id)
        )


async def test_same_content_in_another_project_is_allowed(db_engine: AsyncEngine) -> None:
    alpha, _alpha_repository = await _register(db_engine, "alpha")
    beta, _beta_repository = await _register(db_engine, "beta")
    service = _source_service(db_engine)
    await service.create_source(_source(scope="project", project_id=alpha.id))
    other = await service.create_source(_source(scope="project", project_id=beta.id))
    assert other.project_id == beta.id


async def test_same_content_in_another_scope_is_allowed(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    service = _source_service(db_engine)
    await service.create_source(_source())
    scoped = await service.create_source(_source(scope="project", project_id=project.id))
    assert scoped.scope == "project"


async def test_duplicate_rejection_leaves_one_row(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    await service.create_source(_source())
    with pytest.raises(SourceConflictError):
        await service.create_source(_source())
    async with db_engine.connect() as connection:
        rows = (await connection.execute(select(DocumentationSource))).all()
    assert len(rows) == 1


# ---------------------------------------------------------------------------
# Metadata updates
# ---------------------------------------------------------------------------


async def test_update_source_preserves_identity_and_hash(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    service = _source_service(db_engine)
    source = await service.create_source(_source(scope="project", project_id=project.id))

    updated = await service.update_source(
        source.id,
        SourceUpdate(title="Renamed", uri="https://example.org/docs", source_type="url"),
        scope="project",
        project_id=project.id,
    )

    assert updated.id == source.id
    assert updated.project_id == project.id
    assert updated.content_hash == source.content_hash
    assert updated.title == "Renamed"
    assert updated.uri == "https://example.org/docs"
    assert updated.source_type == "url"


async def test_update_source_clears_uri(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    source = await service.create_source(_source(source_type="file", uri="https://example.org"))
    updated = await service.update_source(source.id, SourceUpdate(clear_uri=True), scope="global")
    assert updated.uri is None


async def test_update_source_rejects_unknown_source_type(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    source = await service.create_source(_source())
    with pytest.raises(InvalidSourceInputError):
        await service.update_source(source.id, SourceUpdate(source_type="wiki"), scope="global")


async def test_update_unknown_source_raises(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    with pytest.raises(DocumentationSourceNotFoundError):
        await service.update_source(uuid.uuid7(), SourceUpdate(title="Renamed"), scope="global")


# ---------------------------------------------------------------------------
# Chunk persistence
# ---------------------------------------------------------------------------


async def test_insert_chunks_preserves_ordinals_and_provenance(db_engine: AsyncEngine) -> None:
    service = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    source = await service.create_source(_source())

    created = await chunks.insert_chunks(
        source.id,
        [_chunk(0), _chunk(1), _chunk(2, token_count=7, start_char=0, end_char=10)],
        scope="global",
    )

    assert [chunk.ordinal for chunk in created] == [0, 1, 2]
    assert all(chunk.source_id == source.id for chunk in created)
    assert created[2].token_count == 7
    assert created[2].start_char == 0
    assert created[2].end_char == 10
    assert all(chunk.id.version == 7 for chunk in created)
    assert all(chunk.content_hash == content_hash(chunk.content) for chunk in created)


async def test_list_chunks_is_ordered_by_ordinal(db_engine: AsyncEngine) -> None:
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    source = await sources.create_source(_source())
    await chunks.insert_chunks(source.id, [_chunk(2), _chunk(0), _chunk(1)], scope="global")

    found = await chunks.list_chunks(source.id, scope="global")

    assert [chunk.ordinal for chunk in found] == [0, 1, 2]


async def test_insert_chunks_for_unknown_source_raises(db_engine: AsyncEngine) -> None:
    chunks = _chunk_service(db_engine)
    with pytest.raises(DocumentationSourceNotFoundError):
        await chunks.insert_chunks(uuid.uuid7(), [_chunk(0)], scope="global")


async def test_duplicate_ordinal_in_one_batch_is_rejected(db_engine: AsyncEngine) -> None:
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    source = await sources.create_source(_source())
    with pytest.raises(InvalidChunkInputError):
        await chunks.insert_chunks(source.id, [_chunk(0), _chunk(0)], scope="global")


async def test_duplicate_ordinal_across_batches_is_rejected(db_engine: AsyncEngine) -> None:
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    source = await sources.create_source(_source())
    await chunks.insert_chunks(source.id, [_chunk(0)], scope="global")
    with pytest.raises(ChunkConflictError) as excinfo:
        await chunks.insert_chunks(source.id, [_chunk(0), _chunk(1)], scope="global")
    assert excinfo.value.code == "chunk_conflict"


async def test_conflicting_batch_rolls_back_entirely(db_engine: AsyncEngine) -> None:
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    source = await sources.create_source(_source())
    await chunks.insert_chunks(source.id, [_chunk(0)], scope="global")

    with pytest.raises(ChunkConflictError):
        await chunks.insert_chunks(source.id, [_chunk(1), _chunk(0)], scope="global")

    assert [chunk.ordinal for chunk in await chunks.list_chunks(source.id, scope="global")] == [0]


async def test_chunk_validation_rejects_bad_input(db_engine: AsyncEngine) -> None:
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    source = await sources.create_source(_source())

    with pytest.raises(InvalidChunkInputError):
        await chunks.insert_chunks(source.id, [ChunkInput(ordinal=-1, content="x")], scope="global")
    with pytest.raises(InvalidChunkInputError):
        await chunks.insert_chunks(source.id, [ChunkInput(ordinal=0, content="")], scope="global")
    with pytest.raises(InvalidChunkInputError):
        await chunks.insert_chunks(
            source.id, [ChunkInput(ordinal=0, content="x", token_count=-1)], scope="global"
        )
    with pytest.raises(InvalidChunkInputError):
        await chunks.insert_chunks(
            source.id,
            [ChunkInput(ordinal=0, content="x", start_char=5, end_char=2)],
            scope="global",
        )
    with pytest.raises(InvalidChunkInputError):
        await chunks.insert_chunks(
            source.id, [ChunkInput(ordinal=0, content="x", content_hash="a" * 40)], scope="global"
        )


async def test_chunk_content_hash_must_match_content(db_engine: AsyncEngine) -> None:
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    source = await sources.create_source(_source())
    with pytest.raises(InvalidChunkInputError):
        await chunks.insert_chunks(
            source.id, [ChunkInput(ordinal=0, content="x", content_hash="f" * 64)], scope="global"
        )


async def test_get_chunk_by_id(db_engine: AsyncEngine) -> None:
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    source = await sources.create_source(_source())
    created = await chunks.insert_chunks(source.id, [_chunk(0)], scope="global")
    assert (await chunks.get_chunk(created[0].id, scope="global")).id == created[0].id


async def test_unknown_chunk_raises(db_engine: AsyncEngine) -> None:
    chunks = _chunk_service(db_engine)
    with pytest.raises(DocumentationChunkNotFoundError):
        await chunks.get_chunk(uuid.uuid7(), scope="global")


async def test_empty_batch_is_a_no_op(db_engine: AsyncEngine) -> None:
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    source = await sources.create_source(_source())
    assert await chunks.insert_chunks(source.id, [], scope="global") == []


async def test_chunks_are_isolated_per_source(db_engine: AsyncEngine) -> None:
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    first = await sources.create_source(_source())
    second = await sources.create_source(
        _source(title="Second", content="Another document entirely.")
    )
    await chunks.insert_chunks(first.id, [_chunk(0)], scope="global")
    await chunks.insert_chunks(second.id, [_chunk(0)], scope="global")

    assert [chunk.source_id for chunk in await chunks.list_chunks(first.id, scope="global")] == [
        first.id
    ]
    assert [chunk.source_id for chunk in await chunks.list_chunks(second.id, scope="global")] == [
        second.id
    ]


async def test_chunks_respect_the_caller_context(db_engine: AsyncEngine) -> None:
    alpha, _alpha_repository = await _register(db_engine, "alpha")
    beta, _beta_repository = await _register(db_engine, "beta")
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    source = await sources.create_source(_source(scope="project", project_id=alpha.id))

    created = await chunks.insert_chunks(
        source.id, [_chunk(0)], scope="project", project_id=alpha.id
    )

    assert (await chunks.get_chunk(created[0].id, scope="project", project_id=alpha.id)).id == (
        created[0].id
    )
    with pytest.raises(DocumentationSourceNotFoundError):
        await chunks.list_chunks(source.id, scope="project", project_id=beta.id)
    with pytest.raises(DocumentationSourceNotFoundError):
        await chunks.insert_chunks(source.id, [_chunk(1)], scope="project", project_id=beta.id)
    with pytest.raises(DocumentationChunkNotFoundError):
        await chunks.get_chunk(created[0].id, scope="project", project_id=beta.id)


async def test_chunks_of_a_global_source_need_a_global_context(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    source = await sources.create_source(_source())
    created = await chunks.insert_chunks(source.id, [_chunk(0)], scope="global")

    with pytest.raises(DocumentationChunkNotFoundError):
        await chunks.get_chunk(created[0].id, scope="project", project_id=project.id)


# ---------------------------------------------------------------------------
# Source deletion and cascade
# ---------------------------------------------------------------------------


async def test_delete_source_cascades_its_chunks(db_engine: AsyncEngine) -> None:
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    source = await sources.create_source(_source())
    created = await chunks.insert_chunks(source.id, [_chunk(0), _chunk(1)], scope="global")

    deleted = await sources.delete_source(source.id, scope="global")

    assert sorted(deleted) == sorted(chunk.id for chunk in created)
    with pytest.raises(DocumentationSourceNotFoundError):
        await sources.get_source(source.id, scope="global")
    async with db_engine.connect() as connection:
        remaining = (
            await connection.execute(
                select(DocumentationChunk.id).where(DocumentationChunk.id.in_(deleted))
            )
        ).all()
    assert remaining == []


async def test_delete_source_keeps_other_sources_chunks(db_engine: AsyncEngine) -> None:
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    first = await sources.create_source(_source())
    second = await sources.create_source(_source(title="Second", content="Different content."))
    await chunks.insert_chunks(first.id, [_chunk(0)], scope="global")
    await chunks.insert_chunks(second.id, [_chunk(0)], scope="global")

    await sources.delete_source(first.id, scope="global")

    assert len(await chunks.list_chunks(second.id, scope="global")) == 1


async def test_delete_unknown_source_raises(db_engine: AsyncEngine) -> None:
    sources = _source_service(db_engine)
    with pytest.raises(DocumentationSourceNotFoundError):
        await sources.delete_source(uuid.uuid7(), scope="global")


async def _all_chunks(db_engine: AsyncEngine) -> list[DocumentationChunk]:
    async with db_engine.connect() as connection:
        return list((await connection.execute(select(DocumentationChunk))).scalars())


# ---------------------------------------------------------------------------
# Derived Qdrant write path
# ---------------------------------------------------------------------------


async def test_chunk_point_carries_uuid_and_source_scope(db_engine: AsyncEngine) -> None:
    project, repository = await _register(db_engine, "alpha")
    client = _mock_client()
    sources = _source_service(db_engine, client)
    chunks = _chunk_service(db_engine, client)
    source = await sources.create_source(
        _source(scope="repository", project_id=project.id, repository_id=repository.id)
    )

    created = await chunks.insert_chunks(
        source.id,
        [_chunk(0)],
        scope="repository",
        project_id=project.id,
        repository_id=repository.id,
    )

    client.upsert.assert_awaited_once()
    call = client.upsert.await_args.kwargs
    assert call["collection_name"] == CHUNK_COLLECTION
    points = call["points"]
    assert [point.id for point in points] == [str(created[0].id)]
    payload = points[0].payload
    assert payload["id"] == str(created[0].id)
    assert payload["scope"] == "repository"
    assert payload["source_id"] == str(source.id)
    assert payload["project_id"] == str(project.id)
    assert payload["repository_id"] == str(repository.id)
    assert payload["content_hash"] == created[0].content_hash
    assert payload["embedding_model"] == "fake-model"
    assert payload["embedding_dimensions"] == DIMENSIONS


async def test_global_source_chunk_payload_omits_ownership(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    sources = _source_service(db_engine, client)
    chunks = _chunk_service(db_engine, client)
    source = await sources.create_source(_source())

    await chunks.insert_chunks(source.id, [_chunk(0)], scope="global")

    payload = client.upsert.await_args.kwargs["points"][0].payload
    assert payload["scope"] == "global"
    assert "project_id" not in payload
    assert "repository_id" not in payload


async def test_chunks_are_committed_before_the_point_is_upserted(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    sources = _source_service(db_engine, client)
    chunks = _chunk_service(db_engine, client)
    source = await sources.create_source(_source())

    created = await chunks.insert_chunks(source.id, [_chunk(0)], scope="global")

    async with db_engine.connect() as connection:
        stored = (
            await connection.execute(
                select(DocumentationChunk.id).where(DocumentationChunk.id == created[0].id)
            )
        ).scalar_one()
    assert stored == created[0].id
    assert client.upsert.await_args.kwargs["points"][0].id == str(created[0].id)


async def test_embedding_failure_preserves_chunks_and_records_failure(
    db_engine: AsyncEngine,
) -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider()
    provider.fail = True
    sources = _source_service(db_engine)
    chunks = DocumentationChunkService(
        db_engine, sync=QdrantSyncService(client, provider), collection=CHUNK_COLLECTION
    )
    source = await sources.create_source(_source())

    created = await chunks.insert_chunks(source.id, [_chunk(0)], scope="global")

    assert (await chunks.get_chunk(created[0].id, scope="global")).id == created[0].id
    assert len(_sync(chunks).failures) == 1
    client.upsert.assert_not_awaited()


async def test_upsert_failure_preserves_chunks_and_records_failure(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    client.upsert.side_effect = RuntimeError("qdrant unavailable")
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine, client)
    source = await sources.create_source(_source())

    created = await chunks.insert_chunks(source.id, [_chunk(0)], scope="global")

    assert (await chunks.get_chunk(created[0].id, scope="global")).id == created[0].id
    assert len(_sync(chunks).failures) == 1


async def test_retry_failed_resyncs_preserved_chunks(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider()
    provider.fail = True
    sources = _source_service(db_engine)
    chunks = DocumentationChunkService(
        db_engine, sync=QdrantSyncService(client, provider), collection=CHUNK_COLLECTION
    )
    source = await sources.create_source(_source())
    created = await chunks.insert_chunks(source.id, [_chunk(0)], scope="global")
    assert len(_sync(chunks).failures) == 1

    provider.fail = False
    retry = await _sync(chunks).retry_failed(CHUNK_COLLECTION)

    assert retry.synced == 1
    assert _sync(chunks).failures == ()
    assert client.upsert.await_args.kwargs["points"][0].id == str(created[0].id)


async def test_delete_source_removes_chunk_points(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    sources = _source_service(db_engine, client)
    chunks = _chunk_service(db_engine, client)
    source = await sources.create_source(_source())
    created = await chunks.insert_chunks(source.id, [_chunk(0), _chunk(1)], scope="global")

    await sources.delete_source(source.id, scope="global")

    assert sorted(client.delete.await_args.kwargs["points_selector"].points) == sorted(
        str(chunk.id) for chunk in created
    )


async def test_persistence_without_a_vector_store(db_engine: AsyncEngine) -> None:
    sources = _source_service(db_engine)
    chunks = _chunk_service(db_engine)
    source = await sources.create_source(_source())
    created = await chunks.insert_chunks(source.id, [_chunk(0)], scope="global")
    assert (await chunks.get_chunk(created[0].id, scope="global")).id == created[0].id


async def test_sync_and_collection_must_be_supplied_together(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    sync = QdrantSyncService(client, FakeEmbeddingProvider())
    with pytest.raises(ValueError):
        DocumentationSourceService(db_engine, sync=sync)
    with pytest.raises(ValueError):
        DocumentationSourceService(db_engine, collection=CHUNK_COLLECTION)
    with pytest.raises(ValueError):
        DocumentationChunkService(db_engine, sync=sync)
    with pytest.raises(ValueError):
        DocumentationChunkService(db_engine, collection=CHUNK_COLLECTION)
