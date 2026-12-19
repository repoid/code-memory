"""Semantic search tests against a real PostgreSQL and a faked vector index.

Qdrant is faked so tests assert the contract that matters here: ranking comes
from the vector index, scope and snippets come from PostgreSQL, and a point the
database cannot confirm is dropped instead of served.
"""

import uuid
from types import SimpleNamespace
from typing import Any

import pytest
from sqlalchemy.ext.asyncio import AsyncEngine

from code_memory.db_models.registry import Project, Repository
from code_memory.embeddings import EmbeddingProvider, EmbeddingResult
from code_memory.indexing.chunks import ChunkInput, CodeChunkService
from code_memory.indexing.runs import IndexingRunService
from code_memory.registry import (
    BranchRegistryService,
    ProjectNotFoundError,
    ProjectRegistryService,
    RepositoryRegistryService,
)
from code_memory.retrieval import (
    InvalidSearchLimitError,
    InvalidSearchQueryError,
    SearchScopeError,
    SemanticSearchService,
)

SHA = "a" * 40


class FakeEmbeddings(EmbeddingProvider):
    """Returns a fixed vector and records the embedded query."""

    def __init__(self, vector: list[float] | None = None) -> None:
        self._vector = vector if vector is not None else [0.5] * 4
        self.queries: list[str] = []

    @property
    def model(self) -> str:
        return "fake-model"

    @property
    def dimensions(self) -> int:
        return len(self._vector)

    async def embed(self, texts: list[str]) -> EmbeddingResult:
        self.queries.extend(texts)
        return EmbeddingResult(
            vectors=[list(self._vector) for _ in texts],
            model=self.model,
            dimensions=self.dimensions,
            token_usage=len(texts),
        )

    async def check(self) -> dict[str, object]:
        return {"ok": True}

    async def close(self) -> None:
        return None


class FakeQdrantClient:
    """Returns queued scored points and records every query filter."""

    def __init__(self, points: list[Any] | None = None) -> None:
        self.points = points or []
        self.filters: list[Any] = []
        self.queries: list[list[float]] = []

    async def query_points(self, **kwargs: Any) -> SimpleNamespace:
        self.queries.append(list(kwargs["query"]))
        self.filters.append(kwargs.get("query_filter"))
        return SimpleNamespace(points=self.points)


def _point(chunk_id: uuid.UUID, score: float = 0.9) -> SimpleNamespace:
    return SimpleNamespace(id=chunk_id, score=score)


async def _indexed(
    engine: AsyncEngine, slug: str = "slice"
) -> tuple[Project, Repository, list[uuid.UUID]]:
    """Register a project/repository/branch and insert two chunks; returns chunk ids."""
    projects = ProjectRegistryService(engine)
    repositories = RepositoryRegistryService(engine)
    project = await projects.create_project(slug=slug, display_name=slug.title())
    repository = await repositories.register_repository(
        project.id, f"https://github.com/example/{slug}.git", name=slug
    )
    branch = await BranchRegistryService(engine).create_branch(
        repository.project_id, repository.id, branch_name="main", head_commit_sha=SHA
    )
    run = await IndexingRunService(engine).create_run(project.id, repository.id, branch.id, SHA)
    await IndexingRunService(engine).start_run(project.id, repository.id, run.id)

    created = await CodeChunkService(engine).insert_chunks(
        project.id,
        repository.id,
        run.id,
        [
            ChunkInput(
                ordinal=0,
                file_path="src/app.py",
                chunk_kind="file",
                start_line=1,
                end_line=3,
                content="def main():\n    return 0\n",
                language="python",
            ),
            ChunkInput(
                ordinal=1,
                file_path="src/util.py",
                chunk_kind="file",
                start_line=1,
                end_line=2,
                content="def helper():\n    return 1\n",
                language="python",
            ),
        ],
    )
    return project, repository, [chunk.id for chunk in created]


def _service(
    engine: AsyncEngine,
    client: FakeQdrantClient,
    embeddings: FakeEmbeddings | None = None,
) -> SemanticSearchService:
    return SemanticSearchService(
        engine,
        client=client,  # type: ignore[arg-type]
        embeddings=embeddings or FakeEmbeddings(),
        collection="code_chunks",
    )


async def test_search_returns_ranked_hits_with_snippets(db_engine: AsyncEngine) -> None:
    project, repository, chunk_ids = await _indexed(db_engine)
    client = FakeQdrantClient([_point(chunk_ids[1], 0.8), _point(chunk_ids[0], 0.95)])

    outcome = await _service(db_engine, client).search(project.id, "main function")

    assert [hit.chunk_id for hit in outcome.hits] == [
        str(chunk_ids[1]),
        str(chunk_ids[0]),
    ]
    assert [hit.score for hit in outcome.hits] == [0.8, 0.95]
    assert outcome.stale_dropped == 0
    first = outcome.hits[0]
    assert first.file_path == "src/util.py"
    assert first.snippet == "def helper():\n    return 1\n"
    assert first.branch == "main"
    assert first.commit_sha == SHA
    assert first.repository_name == "slice"
    assert first.repository_id == str(repository.id)


async def test_search_query_is_embedded_and_filtered(db_engine: AsyncEngine) -> None:
    project, _repository, chunk_ids = await _indexed(db_engine)
    client = FakeQdrantClient([_point(chunk_ids[0])])
    embeddings = FakeEmbeddings()

    await _service(db_engine, client, embeddings).search(project.id, "  find main  ")

    assert embeddings.queries == ["find main"]
    assert client.queries == [[0.5, 0.5, 0.5, 0.5]]
    conditions = {condition.key: condition.match for condition in client.filters[0].must}
    assert set(conditions) == {"project_id"}
    assert conditions["project_id"].value == str(project.id)


async def test_repository_and_branch_narrow_the_filter(db_engine: AsyncEngine) -> None:
    project, repository, chunk_ids = await _indexed(db_engine)
    branches = BranchRegistryService(db_engine)
    branch = (await branches.list_branches(project.id, repository.id))[0]
    client = FakeQdrantClient([_point(chunk_ids[0])])

    await _service(db_engine, client).search(
        project.id,
        "query",
        repository_id=repository.id,
        branch="main",
    )

    conditions = {condition.key: condition.match for condition in client.filters[0].must}
    assert conditions["repository_id"].value == str(repository.id)
    assert conditions["branch_id"].any == [str(branch.id)]


async def test_unconfirmed_point_is_dropped(db_engine: AsyncEngine) -> None:
    project, _repository, chunk_ids = await _indexed(db_engine)
    client = FakeQdrantClient([_point(chunk_ids[0]), _point(uuid.uuid7(), 0.7)])

    outcome = await _service(db_engine, client).search(project.id, "query")

    assert [hit.chunk_id for hit in outcome.hits] == [str(chunk_ids[0])]
    assert outcome.stale_dropped == 1


async def test_chunk_of_another_project_is_not_served(db_engine: AsyncEngine) -> None:
    _first, _first_repository, first_chunks = await _indexed(db_engine, "alpha")
    second, second_repository, second_chunks = await _indexed(db_engine, "beta")

    client = FakeQdrantClient([_point(second_chunks[0]), _point(first_chunks[0])])
    outcome = await _service(db_engine, client).search(second.id, "query")

    assert [hit.chunk_id for hit in outcome.hits] == [str(second_chunks[0])]
    assert outcome.stale_dropped == 1
    assert all(hit.repository_id == str(second_repository.id) for hit in outcome.hits)


async def _add_repository(
    engine: AsyncEngine, project: Project, slug: str
) -> tuple[Repository, list[uuid.UUID]]:
    """Register a second repository of ``project`` with one chunk; returns ids."""
    repositories = RepositoryRegistryService(engine)
    repository = await repositories.register_repository(
        project.id, f"https://github.com/example/{slug}.git", name=slug
    )
    branch = await BranchRegistryService(engine).create_branch(
        project.id, repository.id, branch_name="main", head_commit_sha=SHA
    )
    runs = IndexingRunService(engine)
    run = await runs.create_run(project.id, repository.id, branch.id, SHA)
    await runs.start_run(project.id, repository.id, run.id)
    created = await CodeChunkService(engine).insert_chunks(
        project.id,
        repository.id,
        run.id,
        [
            ChunkInput(
                ordinal=0,
                file_path="src/other.py",
                chunk_kind="file",
                start_line=1,
                end_line=1,
                content="def other():\n    return 0\n",
                language="python",
            )
        ],
    )
    return repository, [chunk.id for chunk in created]


async def test_chunk_of_another_repository_is_not_served(db_engine: AsyncEngine) -> None:
    project, repository, first_chunks = await _indexed(db_engine, "alpha")
    _other_repository, other_chunks = await _add_repository(db_engine, project, "beta")

    client = FakeQdrantClient([_point(other_chunks[0]), _point(first_chunks[0])])
    outcome = await _service(db_engine, client).search(
        project.id, "query", repository_id=repository.id
    )

    assert [hit.chunk_id for hit in outcome.hits] == [str(first_chunks[0])]
    assert outcome.stale_dropped == 1
    assert outcome.hits[0].repository_id == str(repository.id)


async def test_chunk_of_another_branch_is_not_served(db_engine: AsyncEngine) -> None:
    project, repository, first_chunks = await _indexed(db_engine, "alpha")
    dev = await BranchRegistryService(db_engine).create_branch(
        project.id, repository.id, branch_name="dev", head_commit_sha=SHA
    )
    runs = IndexingRunService(db_engine)
    run = await runs.create_run(project.id, repository.id, dev.id, SHA)
    await runs.start_run(project.id, repository.id, run.id)
    created = await CodeChunkService(db_engine).insert_chunks(
        project.id,
        repository.id,
        run.id,
        [
            ChunkInput(
                ordinal=0,
                file_path="src/dev.py",
                chunk_kind="file",
                start_line=1,
                end_line=1,
                content="def dev_only():\n    return 0\n",
                language="python",
            )
        ],
    )

    client = FakeQdrantClient([_point(created[0].id), _point(first_chunks[0])])
    outcome = await _service(db_engine, client).search(
        project.id, "query", repository_id=repository.id, branch="main"
    )

    assert [hit.chunk_id for hit in outcome.hits] == [str(first_chunks[0])]
    assert outcome.stale_dropped == 1
    assert outcome.hits[0].branch == "main"


async def test_unknown_project_is_structured(db_engine: AsyncEngine) -> None:
    with pytest.raises(ProjectNotFoundError):
        await _service(db_engine, FakeQdrantClient()).search(uuid.uuid7(), "query")


async def test_unknown_branch_is_structured(db_engine: AsyncEngine) -> None:
    project, repository, _chunks = await _indexed(db_engine)

    with pytest.raises(SearchScopeError):
        await _service(db_engine, FakeQdrantClient()).search(project.id, "query", branch="nope")

    with pytest.raises(SearchScopeError):
        await _service(db_engine, FakeQdrantClient()).search(
            project.id, "query", repository_id=repository.id, branch="nope"
        )


@pytest.mark.parametrize("query", ["", "   ", 7])
async def test_invalid_query_is_structured(db_engine: AsyncEngine, query: object) -> None:
    project, _repository, _chunks = await _indexed(db_engine)

    with pytest.raises(InvalidSearchQueryError):
        await _service(db_engine, FakeQdrantClient()).search(project.id, query)  # type: ignore[arg-type]


@pytest.mark.parametrize("limit", [0, -1, 51])
async def test_invalid_limit_is_structured(db_engine: AsyncEngine, limit: int) -> None:
    project, _repository, _chunks = await _indexed(db_engine)

    with pytest.raises(InvalidSearchLimitError):
        await _service(db_engine, FakeQdrantClient()).search(project.id, "query", limit=limit)


async def test_snippet_is_truncated(db_engine: AsyncEngine) -> None:
    project, repository, _chunks = await _indexed(db_engine)
    run = (await IndexingRunService(db_engine).list_runs(project.id, repository.id))[0]
    created = await CodeChunkService(db_engine).insert_chunks(
        project.id,
        repository.id,
        run.id,
        [
            ChunkInput(
                ordinal=5,
                file_path="src/long.py",
                chunk_kind="file",
                start_line=1,
                end_line=1,
                content="x" * 5000,
                language="python",
            )
        ],
    )
    client = FakeQdrantClient([_point(created[0].id)])

    outcome = await _service(db_engine, client).search(project.id, "query")

    assert outcome.stale_dropped == 0
    assert outcome.hits[0].snippet.endswith("\n... [truncated]")
    assert len(outcome.hits[0].snippet) == 2000 + len("\n... [truncated]")
