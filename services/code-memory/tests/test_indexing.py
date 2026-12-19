import asyncio
import hashlib
import uuid

import pytest
import sqlalchemy as sa
from sqlalchemy.exc import IntegrityError
from sqlalchemy.ext.asyncio import AsyncEngine

from code_memory.db_models.registry import CodeChunk, IndexingRun, Project, Repository
from code_memory.indexing import (
    ActiveRunExistsError,
    ChunkConflictError,
    ChunkInput,
    ChunkNotFoundError,
    CodeChunkService,
    IndexingRunService,
    InvalidChunkInputError,
    InvalidRunInputError,
    InvalidRunTransitionError,
    RunNotActiveError,
    RunNotFoundError,
)
from code_memory.registry import (
    BranchNotFoundError,
    BranchRegistryService,
    ProjectRegistryService,
    RepositoryNotFoundError,
    RepositoryRegistryService,
)

SHA_A = "a" * 40
SHA_B = "b" * 40
HASH_A = "d" * 64

Indexed = tuple[Project, Repository, uuid.UUID]


async def _register(engine: AsyncEngine, slug: str) -> tuple[Project, Repository]:
    projects = ProjectRegistryService(engine)
    repositories = RepositoryRegistryService(engine)
    project = await projects.create_project(slug=slug, display_name=slug.title())
    repository = await repositories.register_repository(
        project.id, f"https://github.com/repoid/{slug}.git", name=slug
    )
    return project, repository


async def _branch(
    engine: AsyncEngine, repository: Repository, branch_name: str = "main", sha: str = SHA_A
) -> uuid.UUID:
    branches = BranchRegistryService(engine)
    branch = await branches.create_branch(
        repository.project_id, repository.id, branch_name=branch_name, head_commit_sha=sha
    )
    return branch.id


def _chunk(ordinal: int = 0, **overrides: object) -> ChunkInput:
    defaults: dict[str, object] = {
        "ordinal": ordinal,
        "file_path": "src/app.py",
        "chunk_kind": "file",
        "start_line": 10,
        "end_line": 20,
        "content": "def main():\n    return 0\n",
        "language": "python",
        "token_count": 8,
    }
    defaults.update(overrides)
    return ChunkInput(**defaults)  # type: ignore[arg-type]


@pytest.fixture
async def run_service(db_engine: AsyncEngine) -> IndexingRunService:
    return IndexingRunService(db_engine)


@pytest.fixture
async def chunk_service(db_engine: AsyncEngine) -> CodeChunkService:
    return CodeChunkService(db_engine)


@pytest.fixture
async def indexed(db_engine: AsyncEngine) -> Indexed:
    """A registered project/repository/branch plus a run in each service."""
    project, repository = await _register(db_engine, "alpha")
    branch_id = await _branch(db_engine, repository)
    return project, repository, branch_id


# ---------------------------------------------------------------------------
# Lifecycle transitions
# ---------------------------------------------------------------------------


async def test_create_run_starts_pending(
    db_engine: AsyncEngine, run_service: IndexingRunService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    assert run.status == "pending"
    assert run.started_at is None
    assert run.finished_at is None


async def test_start_then_succeed_sets_timestamps_and_counters(
    db_engine: AsyncEngine, run_service: IndexingRunService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    started = await run_service.start_run(project.id, repository.id, run.id)
    assert started.status == "running"
    assert started.started_at is not None
    assert started.finished_at is None

    finished = await run_service.succeed_run(
        project.id,
        repository.id,
        run.id,
        files_total=3,
        files_indexed=3,
        chunks_total=7,
    )
    assert finished.status == "succeeded"
    assert finished.finished_at is not None
    assert finished.files_total == 3
    assert finished.files_indexed == 3
    assert finished.chunks_total == 7


async def test_fail_and_cancel_from_pending(
    db_engine: AsyncEngine, run_service: IndexingRunService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    failed = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    failed = await run_service.fail_run(project.id, repository.id, failed.id, error_message="boom")
    assert failed.status == "failed"
    assert failed.error_message == "boom"
    assert failed.finished_at is not None

    cancelled = await run_service.create_run(project.id, repository.id, branch_id, SHA_B)
    cancelled = await run_service.cancel_run(project.id, repository.id, cancelled.id)
    assert cancelled.status == "cancelled"
    assert cancelled.finished_at is not None


async def test_terminal_runs_reject_transitions(
    db_engine: AsyncEngine, run_service: IndexingRunService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    run = await run_service.start_run(project.id, repository.id, run.id)
    run = await run_service.succeed_run(project.id, repository.id, run.id)
    with pytest.raises(InvalidRunTransitionError):
        await run_service.start_run(project.id, repository.id, run.id)
    with pytest.raises(InvalidRunTransitionError):
        await run_service.fail_run(project.id, repository.id, run.id)


async def test_pending_run_cannot_succeed_directly(
    db_engine: AsyncEngine, run_service: IndexingRunService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    with pytest.raises(InvalidRunTransitionError) as excinfo:
        await run_service.succeed_run(project.id, repository.id, run.id)
    assert excinfo.value.current_status == "pending"
    assert excinfo.value.target_status == "succeeded"


async def test_double_start_rejected(
    db_engine: AsyncEngine, run_service: IndexingRunService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    await run_service.start_run(project.id, repository.id, run.id)
    with pytest.raises(InvalidRunTransitionError):
        await run_service.start_run(project.id, repository.id, run.id)


# ---------------------------------------------------------------------------
# Partial-unique active-run guard (uq_indexing_runs_active)
# ---------------------------------------------------------------------------


async def test_second_active_run_rejected_until_previous_terminal(
    db_engine: AsyncEngine, run_service: IndexingRunService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    first = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    with pytest.raises(ActiveRunExistsError):
        await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    await run_service.start_run(project.id, repository.id, first.id)
    with pytest.raises(ActiveRunExistsError):
        await run_service.create_run(project.id, repository.id, branch_id, SHA_B)
    await run_service.succeed_run(project.id, repository.id, first.id)
    second = await run_service.create_run(project.id, repository.id, branch_id, SHA_B)
    assert second.status == "pending"


async def test_concurrent_creates_resolve_to_one_active_run(
    db_engine: AsyncEngine, run_service: IndexingRunService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed

    async def create() -> IndexingRun:
        return await run_service.create_run(project.id, repository.id, branch_id, SHA_A)

    results = await asyncio.gather(create(), create(), return_exceptions=True)
    created = [result for result in results if isinstance(result, IndexingRun)]
    rejected = [result for result in results if isinstance(result, BaseException)]
    assert len(created) == 1
    assert len(rejected) == 1
    assert isinstance(rejected[0], ActiveRunExistsError)


# ---------------------------------------------------------------------------
# Run input and ownership validation
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("commit_sha", ["", "a" * 39, "a" * 41, "z" * 40, "a" * 40 + "\n"])
async def test_invalid_commit_sha_rejected(
    db_engine: AsyncEngine, run_service: IndexingRunService, indexed: Indexed, commit_sha: str
) -> None:
    project, repository, branch_id = indexed
    with pytest.raises(InvalidRunInputError):
        await run_service.create_run(project.id, repository.id, branch_id, commit_sha)


async def test_branch_of_another_repository_rejected(
    db_engine: AsyncEngine, run_service: IndexingRunService, indexed: Indexed
) -> None:
    project, repository, _ = indexed
    _, other_repository = await _register(db_engine, "beta")
    other_branch = await _branch(db_engine, other_repository)
    with pytest.raises(BranchNotFoundError):
        await run_service.create_run(project.id, repository.id, other_branch, SHA_A)


async def test_repository_of_another_project_is_not_found(
    db_engine: AsyncEngine, run_service: IndexingRunService, indexed: Indexed
) -> None:
    _project, repository, branch_id = indexed
    other_project, _ = await _register(db_engine, "beta")
    with pytest.raises(RepositoryNotFoundError):
        await run_service.create_run(other_project.id, repository.id, branch_id, SHA_A)


async def test_run_visibility_is_repository_scoped(
    db_engine: AsyncEngine, run_service: IndexingRunService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)

    other_project, other_repository = await _register(db_engine, "beta")
    other_branch = await _branch(db_engine, other_repository)
    await run_service.create_run(other_project.id, other_repository.id, other_branch, SHA_B)

    assert [r.id for r in await run_service.list_runs(project.id, repository.id)] == [run.id]
    assert await run_service.list_runs(other_project.id, other_repository.id) != []
    with pytest.raises(RepositoryNotFoundError):
        await run_service.get_run(other_project.id, repository.id, run.id)
    with pytest.raises(RepositoryNotFoundError):
        await run_service.get_run(project.id, other_repository.id, run.id)
    with pytest.raises(RunNotFoundError):
        await run_service.get_run(project.id, repository.id, other_project.id)


# ---------------------------------------------------------------------------
# Chunk batch insertion and provenance
# ---------------------------------------------------------------------------


async def test_chunk_batch_derives_provenance_from_run(
    db_engine: AsyncEngine, chunk_service: CodeChunkService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run_service = IndexingRunService(db_engine)
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    await run_service.start_run(project.id, repository.id, run.id)

    created = await chunk_service.insert_chunks(
        project.id, repository.id, run.id, [_chunk(0), _chunk(1, file_path="src/util.py")]
    )
    assert [chunk.ordinal for chunk in created] == [0, 1]
    for chunk in created:
        assert chunk.repository_id == repository.id
        assert chunk.branch_id == branch_id
        assert chunk.run_id == run.id
        assert chunk.commit_sha == SHA_A
        assert len(chunk.content_hash) == 64


async def test_content_hash_computed_when_omitted_and_validated_when_given(
    db_engine: AsyncEngine, chunk_service: CodeChunkService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run_service = IndexingRunService(db_engine)
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    await run_service.start_run(project.id, repository.id, run.id)

    content = "hello"
    expected = hashlib.sha256(content.encode()).hexdigest()
    created = await chunk_service.insert_chunks(
        project.id, repository.id, run.id, [_chunk(content=content, content_hash=expected)]
    )
    assert created[0].content_hash == expected

    with pytest.raises(InvalidChunkInputError):
        await chunk_service.insert_chunks(
            project.id,
            repository.id,
            run.id,
            [_chunk(ordinal=5, content=content, content_hash="e" * 64)],
        )
    with pytest.raises(InvalidChunkInputError):
        await chunk_service.insert_chunks(
            project.id,
            repository.id,
            run.id,
            [_chunk(ordinal=6, content=content, content_hash=SHA_A)],
        )


@pytest.mark.parametrize(
    ("field", "value"),
    [
        ("ordinal", -1),
        ("ordinal", True),
        ("chunk_kind", "function"),
        ("start_line", 0),
        ("end_line", 5),
        ("file_path", ""),
        ("file_path", "f" * 4097),
        ("content", ""),
        ("language", "l" * 65),
        ("symbol", "s" * 513),
        ("token_count", -1),
    ],
)
async def test_invalid_chunk_inputs_rejected(
    db_engine: AsyncEngine,
    chunk_service: CodeChunkService,
    indexed: Indexed,
    field: str,
    value: object,
) -> None:
    project, repository, branch_id = indexed
    run_service = IndexingRunService(db_engine)
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    await run_service.start_run(project.id, repository.id, run.id)
    with pytest.raises(InvalidChunkInputError):
        await chunk_service.insert_chunks(
            project.id,
            repository.id,
            run.id,
            [_chunk(**{field: value})],  # type: ignore[arg-type]
        )


async def test_duplicate_ordinals_in_one_batch_rejected(
    db_engine: AsyncEngine, chunk_service: CodeChunkService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run_service = IndexingRunService(db_engine)
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    await run_service.start_run(project.id, repository.id, run.id)
    with pytest.raises(InvalidChunkInputError):
        await chunk_service.insert_chunks(
            project.id, repository.id, run.id, [_chunk(0), _chunk(0, file_path="other.py")]
        )


async def test_duplicate_ordinal_across_batches_conflicts(
    db_engine: AsyncEngine, chunk_service: CodeChunkService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run_service = IndexingRunService(db_engine)
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    await run_service.start_run(project.id, repository.id, run.id)
    await chunk_service.insert_chunks(project.id, repository.id, run.id, [_chunk(0)])
    with pytest.raises(ChunkConflictError):
        await chunk_service.insert_chunks(project.id, repository.id, run.id, [_chunk(0)])


async def test_insertion_on_terminal_run_rejected(
    db_engine: AsyncEngine, chunk_service: CodeChunkService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run_service = IndexingRunService(db_engine)
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    await run_service.cancel_run(project.id, repository.id, run.id)
    with pytest.raises(RunNotActiveError):
        await chunk_service.insert_chunks(project.id, repository.id, run.id, [_chunk()])


async def test_empty_batch_inserts_nothing(
    db_engine: AsyncEngine, chunk_service: CodeChunkService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run_service = IndexingRunService(db_engine)
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    assert await chunk_service.insert_chunks(project.id, repository.id, run.id, []) == []


async def test_run_of_another_repository_is_not_found(
    db_engine: AsyncEngine, chunk_service: CodeChunkService, indexed: Indexed
) -> None:
    project, repository, _ = indexed
    other_project, other_repository = await _register(db_engine, "beta")
    other_branch = await _branch(db_engine, other_repository)
    run_service = IndexingRunService(db_engine)
    other_run = await run_service.create_run(
        other_project.id, other_repository.id, other_branch, SHA_B
    )
    with pytest.raises(RunNotFoundError):
        await chunk_service.insert_chunks(project.id, repository.id, other_run.id, [_chunk()])


# ---------------------------------------------------------------------------
# Repository-scope isolation for chunk queries
# ---------------------------------------------------------------------------


async def test_chunks_of_one_repository_are_never_returned_for_another(
    db_engine: AsyncEngine, chunk_service: CodeChunkService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    other_project, other_repository = await _register(db_engine, "beta")
    other_branch = await _branch(db_engine, other_repository)

    run_service = IndexingRunService(db_engine)
    run_a = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    await run_service.start_run(project.id, repository.id, run_a.id)
    await chunk_service.insert_chunks(project.id, repository.id, run_a.id, [_chunk(0), _chunk(1)])
    run_b = await run_service.create_run(other_project.id, other_repository.id, other_branch, SHA_B)
    await run_service.start_run(other_project.id, other_repository.id, run_b.id)
    await chunk_service.insert_chunks(
        other_project.id, other_repository.id, run_b.id, [_chunk(0, file_path="lib/x.py")]
    )

    chunks_a = await chunk_service.list_chunks(project.id, repository.id)
    assert [chunk.file_path for chunk in chunks_a] == ["src/app.py", "src/app.py"]
    chunks_b = await chunk_service.list_chunks(other_project.id, other_repository.id)
    assert [chunk.file_path for chunk in chunks_b] == ["lib/x.py"]

    filtered = await chunk_service.list_chunks(project.id, repository.id, commit_sha=SHA_A)
    assert len(filtered) == 2
    filtered = await chunk_service.list_chunks(project.id, repository.id, commit_sha=SHA_B)
    assert filtered == []
    filtered = await chunk_service.list_chunks(project.id, repository.id, branch_id=other_branch)
    assert filtered == []

    with pytest.raises(RepositoryNotFoundError):
        await chunk_service.list_chunks(
            (
                await ProjectRegistryService(db_engine).create_project(
                    slug="gamma", display_name="Gamma"
                )
            ).id,
            repository.id,
        )
        with pytest.raises(ChunkNotFoundError):
            await chunk_service.get_chunk(project.id, repository.id, chunks_b[0].id)


# ---------------------------------------------------------------------------
# Database-level composite FK enforcement (raw inserts bypass the service)
# ---------------------------------------------------------------------------


async def test_composite_fk_rejects_mismatched_commit_leg(
    db_engine: AsyncEngine, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run_service = IndexingRunService(db_engine)
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    with pytest.raises(IntegrityError):
        async with db_engine.begin() as conn:
            await conn.execute(
                sa.insert(CodeChunk).values(
                    id=uuid.uuid7(),
                    repository_id=repository.id,
                    branch_id=branch_id,
                    run_id=run.id,
                    ordinal=0,
                    commit_sha=SHA_B,
                    file_path="src/app.py",
                    chunk_kind="file",
                    start_line=1,
                    end_line=1,
                    content="x",
                    content_hash=HASH_A,
                )
            )


async def test_composite_fk_rejects_mismatched_branch_leg(
    db_engine: AsyncEngine, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    other_branch = await _branch(db_engine, repository, branch_name="dev")
    run_service = IndexingRunService(db_engine)
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    with pytest.raises(IntegrityError):
        async with db_engine.begin() as conn:
            await conn.execute(
                sa.insert(CodeChunk).values(
                    id=uuid.uuid7(),
                    repository_id=repository.id,
                    branch_id=other_branch,
                    run_id=run.id,
                    ordinal=0,
                    commit_sha=SHA_A,
                    file_path="src/app.py",
                    chunk_kind="file",
                    start_line=1,
                    end_line=1,
                    content="x",
                    content_hash=HASH_A,
                )
            )


async def test_composite_fk_rejects_mismatched_repository_leg(
    db_engine: AsyncEngine, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    _, other_repository = await _register(db_engine, "beta")
    other_branch = await _branch(db_engine, other_repository)
    run_service = IndexingRunService(db_engine)
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    with pytest.raises(IntegrityError):
        async with db_engine.begin() as conn:
            await conn.execute(
                sa.insert(CodeChunk).values(
                    id=uuid.uuid7(),
                    repository_id=other_repository.id,
                    branch_id=other_branch,
                    run_id=run.id,
                    ordinal=0,
                    commit_sha=SHA_A,
                    file_path="src/app.py",
                    chunk_kind="file",
                    start_line=1,
                    end_line=1,
                    content="x",
                    content_hash=HASH_A,
                )
            )


async def test_composite_fk_rejects_unknown_run(db_engine: AsyncEngine, indexed: Indexed) -> None:
    _project, repository, branch_id = indexed
    with pytest.raises(IntegrityError):
        async with db_engine.begin() as conn:
            await conn.execute(
                sa.insert(CodeChunk).values(
                    id=uuid.uuid7(),
                    repository_id=repository.id,
                    branch_id=branch_id,
                    run_id=uuid.uuid7(),
                    ordinal=0,
                    commit_sha=SHA_A,
                    file_path="src/app.py",
                    chunk_kind="file",
                    start_line=1,
                    end_line=1,
                    content="x",
                    content_hash=HASH_A,
                )
            )


async def test_service_insert_is_visible_to_raw_select(
    db_engine: AsyncEngine, chunk_service: CodeChunkService, indexed: Indexed
) -> None:
    project, repository, branch_id = indexed
    run_service = IndexingRunService(db_engine)
    run = await run_service.create_run(project.id, repository.id, branch_id, SHA_A)
    await chunk_service.insert_chunks(project.id, repository.id, run.id, [_chunk()])
    async with db_engine.connect() as conn:
        result = await conn.execute(
            sa.text("SELECT count(*) FROM code_chunks WHERE repository_id = :repo"),
            {"repo": repository.id},
        )
        assert result.scalar_one() == 1
