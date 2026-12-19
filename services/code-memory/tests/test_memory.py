"""Tests for persistent agent-memory CRUD (CM-02-M2 Step 7).

PostgreSQL integration tests run against the migrated scratch database. The
derived Qdrant write path is exercised against a mocked client and a fake
embedding provider so failure modes can be injected without a live vector
store; live-collection behaviour is covered in test_qdrant_sync_integration.py.
"""

import uuid
from datetime import UTC, datetime, timedelta
from types import SimpleNamespace
from unittest.mock import AsyncMock

import pytest
from sqlalchemy import select
from sqlalchemy.ext.asyncio import AsyncEngine

from code_memory.db_models.agent_memory import AgentMemory
from code_memory.db_models.registry import Project, Repository
from code_memory.embeddings import EmbeddingError, EmbeddingProvider, EmbeddingResult
from code_memory.memory import (
    AgentMemoryService,
    InvalidMemoryInputError,
    InvalidMemoryScopeError,
    MemoryInput,
    MemoryNotFoundError,
    MemoryUpdate,
)
from code_memory.registry import (
    ProjectRegistryService,
    RepositoryNotFoundError,
    RepositoryRegistryService,
)
from code_memory.sync import QdrantSyncService

DIMENSIONS = 4
COLLECTION = "agent_memories"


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


def _memory(**overrides: object) -> MemoryInput:
    defaults: dict[str, object] = {
        "scope": "global",
        "memory_type": "decision",
        "title": "Adopt uuid7 keys",
        "content": "All embeddable rows use application-generated UUIDv7 keys.",
    }
    defaults.update(overrides)
    return MemoryInput(**defaults)  # type: ignore[arg-type]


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


def _service(engine: AsyncEngine, client: AsyncMock | None = None) -> AgentMemoryService:
    if client is None:
        return AgentMemoryService(engine)
    return AgentMemoryService(
        engine, sync=QdrantSyncService(client, FakeEmbeddingProvider()), collection=COLLECTION
    )


def _sync(service: AgentMemoryService) -> QdrantSyncService:
    """The service's write path, narrowed so the type checker accepts it."""
    sync = service._sync
    assert sync is not None
    return sync


# ---------------------------------------------------------------------------
# Scope and ownership lattice
# ---------------------------------------------------------------------------


async def test_create_global_memory_carries_no_ownership(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    memory = await service.create_memory(_memory())
    assert memory.scope == "global"
    assert memory.project_id is None
    assert memory.repository_id is None
    assert memory.session_id is None


async def test_global_scope_rejects_ownership_columns(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryScopeError):
        await service.create_memory(_memory(project_id=project.id))


async def test_project_scope_requires_project_id(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryScopeError):
        await service.create_memory(_memory(scope="project"))


async def test_project_scope_rejects_repository_and_session(db_engine: AsyncEngine) -> None:
    project, repository = await _register(db_engine, "alpha")
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryScopeError):
        await service.create_memory(
            _memory(scope="project", project_id=project.id, repository_id=repository.id)
        )
    with pytest.raises(InvalidMemoryScopeError):
        await service.create_memory(
            _memory(scope="project", project_id=project.id, session_id="s1")
        )


async def test_repository_scope_requires_project_and_repository(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryScopeError):
        await service.create_memory(_memory(scope="repository"))


async def test_repository_scope_rejects_session(db_engine: AsyncEngine) -> None:
    project, repository = await _register(db_engine, "alpha")
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryScopeError):
        await service.create_memory(
            _memory(
                scope="repository",
                project_id=project.id,
                repository_id=repository.id,
                session_id="s1",
            )
        )


async def test_session_scope_requires_session_id(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryScopeError):
        await service.create_memory(_memory(scope="session"))


async def test_session_scope_rejects_repository_without_project(db_engine: AsyncEngine) -> None:
    _project, repository = await _register(db_engine, "alpha")
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryScopeError):
        await service.create_memory(
            _memory(scope="session", repository_id=repository.id, session_id="s1")
        )


async def test_unknown_scope_is_rejected(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryScopeError):
        await service.create_memory(_memory(scope="workspace"))


async def test_repository_of_another_project_is_rejected(db_engine: AsyncEngine) -> None:
    alpha, _alpha_repo = await _register(db_engine, "alpha")
    _beta, beta_repo = await _register(db_engine, "beta")
    service = _service(db_engine)
    with pytest.raises(RepositoryNotFoundError):
        await service.create_memory(
            _memory(scope="repository", project_id=alpha.id, repository_id=beta_repo.id)
        )


async def test_project_scope_accepts_registered_project(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    service = _service(db_engine)
    memory = await service.create_memory(_memory(scope="project", project_id=project.id))
    assert memory.project_id == project.id


async def test_repository_scope_accepts_owning_repository(db_engine: AsyncEngine) -> None:
    project, repository = await _register(db_engine, "alpha")
    service = _service(db_engine)
    memory = await service.create_memory(
        _memory(scope="repository", project_id=project.id, repository_id=repository.id)
    )
    assert memory.repository_id == repository.id


async def test_session_scope_may_narrow_to_a_project(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    service = _service(db_engine)
    memory = await service.create_memory(
        _memory(scope="session", project_id=project.id, session_id="session-1")
    )
    assert memory.session_id == "session-1"
    assert memory.project_id == project.id


# ---------------------------------------------------------------------------
# Field validation
# ---------------------------------------------------------------------------


async def test_blank_title_is_rejected(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryInputError):
        await service.create_memory(_memory(title="   "))


async def test_blank_content_is_rejected(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryInputError):
        await service.create_memory(_memory(content=""))


async def test_out_of_range_importance_is_rejected(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryInputError):
        await service.create_memory(_memory(importance=101))


async def test_unknown_memory_type_is_rejected(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryInputError):
        await service.create_memory(_memory(memory_type="rumour"))


async def test_overlong_session_id_is_rejected(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryInputError):
        await service.create_memory(_memory(scope="session", session_id="s" * 129))


async def test_naive_expires_at_is_rejected(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryInputError):
        await service.create_memory(_memory(expires_at=datetime(2030, 1, 1)))


async def test_pagination_limits_are_validated(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    with pytest.raises(InvalidMemoryInputError):
        await service.list_memories(scope="global", limit=0)
    with pytest.raises(InvalidMemoryInputError):
        await service.list_memories(scope="global", offset=-1)


# ---------------------------------------------------------------------------
# Lifecycle
# ---------------------------------------------------------------------------


async def test_crud_lifecycle_preserves_identity(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    created = await service.create_memory(_memory())
    assert created.created_at is not None
    assert created.updated_at is not None
    assert created.last_accessed_at is None

    fetched = await service.get_memory(created.id, scope="global")
    assert fetched.id == created.id
    assert fetched.last_accessed_at is not None

    updated = await service.update_memory(
        created.id, MemoryUpdate(title="Renamed", importance=42), scope="global"
    )
    assert updated.id == created.id
    assert updated.title == "Renamed"
    assert updated.importance == 42
    assert updated.content == created.content

    archived = await service.archive_memory(created.id, scope="global")
    assert archived.expires_at is not None

    await service.delete_memory(created.id, scope="global")
    with pytest.raises(MemoryNotFoundError):
        await service.get_memory(created.id, scope="global")


async def test_update_does_not_change_identity_or_ownership(db_engine: AsyncEngine) -> None:
    project, repository = await _register(db_engine, "alpha")
    service = _service(db_engine)
    created = await service.create_memory(
        _memory(scope="repository", project_id=project.id, repository_id=repository.id)
    )
    updated = await service.update_memory(
        created.id,
        MemoryUpdate(content="Rewritten content", memory_type="convention", expires_at=None),
        scope="repository",
        project_id=project.id,
        repository_id=repository.id,
    )
    assert updated.id == created.id
    assert updated.scope == created.scope
    assert updated.project_id == project.id
    assert updated.repository_id == repository.id
    assert updated.session_id is None
    assert updated.content == "Rewritten content"
    assert updated.memory_type == "convention"


async def test_update_clears_expiration(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    created = await service.create_memory(_memory(expires_at=datetime.now(UTC) + timedelta(days=1)))
    assert created.expires_at is not None
    updated = await service.update_memory(
        created.id, MemoryUpdate(clear_expires=True), scope="global"
    )
    assert updated.expires_at is None


async def test_get_in_another_project_is_not_found(db_engine: AsyncEngine) -> None:
    alpha, _alpha_repo = await _register(db_engine, "alpha")
    beta, _beta_repo = await _register(db_engine, "beta")
    service = _service(db_engine)
    memory = await service.create_memory(_memory(scope="project", project_id=alpha.id))
    with pytest.raises(MemoryNotFoundError):
        await service.get_memory(memory.id, scope="project", project_id=beta.id)
    fetched = await service.get_memory(memory.id, scope="project", project_id=alpha.id)
    assert fetched.id == memory.id


async def test_get_by_id_with_matching_scope_succeeds(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    service = _service(db_engine)
    memory = await service.create_memory(_memory(scope="project", project_id=project.id))
    fetched = await service.get_memory(memory.id, scope="project", project_id=project.id)
    assert fetched.id == memory.id
    with pytest.raises(MemoryNotFoundError):
        await service.get_memory(memory.id, scope="global")


async def test_get_global_memory_in_a_scoped_context_is_not_found(db_engine: AsyncEngine) -> None:
    project, _repository = await _register(db_engine, "alpha")
    service = _service(db_engine)
    memory = await service.create_memory(_memory())
    assert (await service.get_memory(memory.id, scope="global")).id == memory.id
    with pytest.raises(MemoryNotFoundError):
        await service.get_memory(memory.id, scope="project", project_id=project.id)


async def test_update_and_archive_and_delete_respect_the_context(db_engine: AsyncEngine) -> None:
    alpha, _alpha_repo = await _register(db_engine, "alpha")
    beta, _beta_repo = await _register(db_engine, "beta")
    service = _service(db_engine)
    memory = await service.create_memory(_memory(scope="project", project_id=alpha.id))

    with pytest.raises(MemoryNotFoundError):
        await service.update_memory(
            memory.id, MemoryUpdate(title="Renamed"), scope="project", project_id=beta.id
        )
    with pytest.raises(MemoryNotFoundError):
        await service.archive_memory(memory.id, scope="project", project_id=beta.id)
    with pytest.raises(MemoryNotFoundError):
        await service.delete_memory(memory.id, scope="project", project_id=beta.id)

    async with db_engine.connect() as connection:
        row = (
            await connection.execute(select(AgentMemory).where(AgentMemory.id == memory.id))
        ).one_or_none()
    assert row is not None
    assert row.title == memory.title
    assert row.expires_at is None


async def test_session_memory_can_narrow_to_its_project(db_engine: AsyncEngine) -> None:
    alpha, _alpha_repo = await _register(db_engine, "alpha")
    beta, _beta_repo = await _register(db_engine, "beta")
    service = _service(db_engine)
    memory = await service.create_memory(
        _memory(scope="session", project_id=alpha.id, session_id="s1")
    )
    assert (
        await service.get_memory(memory.id, scope="session", session_id="s1", project_id=alpha.id)
    ).id == memory.id
    assert (await service.get_memory(memory.id, scope="session", session_id="s1")).id == memory.id
    with pytest.raises(MemoryNotFoundError):
        await service.get_memory(memory.id, scope="session", session_id="s1", project_id=beta.id)
    with pytest.raises(MemoryNotFoundError):
        await service.get_memory(memory.id, scope="session", session_id="s2")


async def test_inconsistent_context_is_rejected(db_engine: AsyncEngine) -> None:
    project, repository = await _register(db_engine, "alpha")
    service = _service(db_engine)
    memory = await service.create_memory(
        _memory(scope="repository", project_id=project.id, repository_id=repository.id)
    )

    with pytest.raises(InvalidMemoryScopeError):
        await service.get_memory(memory.id, scope="global", project_id=project.id)
    with pytest.raises(InvalidMemoryScopeError):
        await service.get_memory(memory.id, scope="project")
    with pytest.raises(InvalidMemoryScopeError):
        await service.get_memory(
            memory.id, scope="repository", project_id=project.id, session_id="s1"
        )
    with pytest.raises(InvalidMemoryScopeError):
        await service.update_memory(memory.id, MemoryUpdate(title="Renamed"), scope="repository")


async def test_delete_unknown_memory_raises(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    with pytest.raises(MemoryNotFoundError):
        await service.delete_memory(uuid.uuid7(), scope="global")


async def test_list_filters_by_explicit_scope(db_engine: AsyncEngine) -> None:
    alpha, alpha_repo = await _register(db_engine, "alpha")
    beta, _beta_repo = await _register(db_engine, "beta")
    service = _service(db_engine)
    global_memory = await service.create_memory(_memory())
    project_memory = await service.create_memory(
        _memory(scope="project", project_id=alpha.id, title="P")
    )
    repository_memory = await service.create_memory(
        _memory(scope="repository", project_id=alpha.id, repository_id=alpha_repo.id, title="R")
    )
    session_memory = await service.create_memory(
        _memory(scope="session", project_id=beta.id, session_id="s1", title="S")
    )

    assert [row.id for row in await service.list_memories(scope="global")] == [global_memory.id]
    assert [
        row.id for row in await service.list_memories(scope="project", project_id=alpha.id)
    ] == [project_memory.id]
    assert [
        row.id
        for row in await service.list_memories(
            scope="repository", project_id=alpha.id, repository_id=alpha_repo.id
        )
    ] == [repository_memory.id]
    assert [row.id for row in await service.list_memories(scope="session", session_id="s1")] == [
        session_memory.id
    ]
    assert await service.list_memories(scope="project", project_id=beta.id) == []


async def test_list_filters_by_memory_type(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    await service.create_memory(_memory(memory_type="decision"))
    await service.create_memory(_memory(memory_type="fact", title="A fact"))
    listed = await service.list_memories(scope="global", memory_type="fact")
    assert [row.memory_type for row in listed] == ["fact"]


async def test_list_paginates_newest_first(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    created = [await service.create_memory(_memory(title=f"m{i}")) for i in range(3)]
    page = await service.list_memories(scope="global", limit=2, offset=0)
    assert [row.id for row in page] == [row.id for row in reversed(created)][:2]
    second = await service.list_memories(scope="global", limit=2, offset=2)
    assert [row.id for row in second] == [created[0].id]


# ---------------------------------------------------------------------------
# Expiration and TTL sweep
# ---------------------------------------------------------------------------


async def test_expired_memory_is_excluded_from_retrieval(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    memory = await service.create_memory(
        _memory(expires_at=datetime.now(UTC) - timedelta(minutes=1))
    )
    with pytest.raises(MemoryNotFoundError):
        await service.get_memory(memory.id, scope="global")
    assert await service.list_memories(scope="global") == []


async def test_sweep_expired_removes_rows_and_points(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    service = _service(db_engine, client)
    expired = await service.create_memory(
        _memory(title="expired", expires_at=datetime.now(UTC) - timedelta(minutes=1))
    )
    fresh = await service.create_memory(_memory(title="fresh"))

    summary = await service.sweep_expired()

    assert summary.expired == 1
    assert summary.points_deleted == 1
    with pytest.raises(MemoryNotFoundError):
        await service.get_memory(expired.id, scope="global")
    assert (await service.get_memory(fresh.id, scope="global")).id == fresh.id
    deleted = client.delete.await_args.kwargs["points_selector"].points
    assert deleted == [str(expired.id)]


async def test_sweep_expired_keeps_unexpired_rows(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    await service.create_memory(_memory(expires_at=datetime.now(UTC) + timedelta(hours=1)))
    summary = await service.sweep_expired()
    assert summary.expired == 0
    assert summary.points_deleted == 0


async def test_archive_then_sweep_removes_the_row(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    service = _service(db_engine, client)
    memory = await service.create_memory(_memory())
    await service.archive_memory(memory.id, scope="global")
    assert client.delete.await_args.kwargs["points_selector"].points == [str(memory.id)]
    summary = await service.sweep_expired()
    assert summary.expired == 1
    with pytest.raises(MemoryNotFoundError):
        await service.get_memory(memory.id, scope="global")


# ---------------------------------------------------------------------------
# Derived Qdrant write path
# ---------------------------------------------------------------------------


async def test_create_upserts_point_with_uuid_and_scope_payload(db_engine: AsyncEngine) -> None:
    project, repository = await _register(db_engine, "alpha")
    client = _mock_client()
    service = _service(db_engine, client)

    memory = await service.create_memory(
        _memory(scope="repository", project_id=project.id, repository_id=repository.id)
    )

    client.upsert.assert_awaited_once()
    points = client.upsert.await_args.kwargs["points"]
    assert [point.id for point in points] == [str(memory.id)]
    payload = points[0].payload
    assert payload["id"] == str(memory.id)
    assert payload["scope"] == "repository"
    assert payload["project_id"] == str(project.id)
    assert payload["repository_id"] == str(repository.id)
    assert payload["embedding_model"] == "fake-model"
    assert payload["embedding_dimensions"] == DIMENSIONS


async def test_global_memory_payload_omits_absent_ownership(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    service = _service(db_engine, client)
    await service.create_memory(_memory())
    payload = client.upsert.await_args.kwargs["points"][0].payload
    assert payload["scope"] == "global"
    assert "project_id" not in payload
    assert "repository_id" not in payload


async def test_embedding_failure_preserves_row_and_records_failure(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider()
    provider.fail = True
    service = AgentMemoryService(
        db_engine, sync=QdrantSyncService(client, provider), collection=COLLECTION
    )

    memory = await service.create_memory(_memory())

    assert (await service.get_memory(memory.id, scope="global")).id == memory.id
    assert len(_sync(service).failures) == 1
    client.upsert.assert_not_awaited()


async def test_upsert_failure_preserves_row_and_records_failure(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    client.upsert.side_effect = RuntimeError("qdrant unavailable")
    service = _service(db_engine, client)

    memory = await service.create_memory(_memory())

    assert (await service.get_memory(memory.id, scope="global")).id == memory.id
    assert len(_sync(service).failures) == 1


async def test_failed_mirror_delete_is_recorded_and_retried(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    client.delete.side_effect = RuntimeError("qdrant unavailable")
    service = _service(db_engine, client)

    memory = await service.create_memory(_memory())
    await service.delete_memory(memory.id, scope="global")

    with pytest.raises(MemoryNotFoundError):
        await service.get_memory(memory.id, scope="global")
    assert [failure.record_id for failure in _sync(service).failures] == [memory.id]
    assert [failure.stage for failure in _sync(service).failures] == ["delete_failed"]

    client.delete.side_effect = None
    retry = await _sync(service).retry_failed(COLLECTION)

    assert retry.synced == 1
    assert _sync(service).failures == ()
    assert client.delete.await_count == 2


async def test_retry_failed_resyncs_a_preserved_row(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    provider = FakeEmbeddingProvider()
    provider.fail = True
    service = AgentMemoryService(
        db_engine, sync=QdrantSyncService(client, provider), collection=COLLECTION
    )
    await service.create_memory(_memory())
    assert len(_sync(service).failures) == 1

    provider.fail = False
    retry = await _sync(service).retry_failed(COLLECTION)

    assert retry.synced == 1
    assert _sync(service).failures == ()
    # The original attempt failed before upsert, so the retry is the first one.
    assert client.upsert.await_count == 1


async def test_update_with_new_content_re_embeds(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    service = _service(db_engine, client)
    memory = await service.create_memory(_memory(content="original"))
    assert client.upsert.await_count == 1

    await service.update_memory(memory.id, MemoryUpdate(content="rewritten"), scope="global")

    assert client.upsert.await_count == 2
    first_hash = client.upsert.await_args_list[0].kwargs["points"][0].payload["content_hash"]
    second_hash = client.upsert.await_args_list[1].kwargs["points"][0].payload["content_hash"]
    assert first_hash != second_hash


async def test_update_of_metadata_does_not_re_embed(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    service = _service(db_engine, client)
    memory = await service.create_memory(_memory())
    assert client.upsert.await_count == 1

    await service.update_memory(
        memory.id, MemoryUpdate(title="Renamed", importance=10), scope="global"
    )

    assert client.upsert.await_count == 1


async def test_delete_removes_the_point(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    service = _service(db_engine, client)
    memory = await service.create_memory(_memory())

    await service.delete_memory(memory.id, scope="global")

    assert client.delete.await_args.kwargs["points_selector"].points == [str(memory.id)]


async def test_archive_removes_the_point_but_keeps_the_row(db_engine: AsyncEngine) -> None:
    client = _mock_client()
    service = _service(db_engine, client)
    memory = await service.create_memory(_memory())

    await service.archive_memory(memory.id, scope="global")

    assert client.delete.await_args.kwargs["points_selector"].points == [str(memory.id)]
    # get_memory hides archived rows, so the surviving row is checked directly.
    with pytest.raises(MemoryNotFoundError):
        await service.get_memory(memory.id, scope="global")
    async with db_engine.connect() as connection:
        row = (
            await connection.execute(select(AgentMemory).where(AgentMemory.id == memory.id))
        ).one_or_none()
    assert row is not None
    assert row.expires_at is not None
    assert row.expires_at <= datetime.now(UTC)


async def test_persistence_without_a_vector_store(db_engine: AsyncEngine) -> None:
    service = _service(db_engine)
    memory = await service.create_memory(_memory())
    assert (await service.get_memory(memory.id, scope="global")).id == memory.id
