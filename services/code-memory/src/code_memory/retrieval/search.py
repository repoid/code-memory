"""Semantic search over indexed code (uuid-qdrant-contract.md §4).

Search runs against the shared ``code_chunks`` collection with mandatory scope
payload filters, then resolves every returned UUID through PostgreSQL, which is
the tie-breaker: a point whose row is missing or belongs to another project is
dropped rather than served. Qdrant supplies ranking and scoping; PostgreSQL
supplies the authoritative snippet.
"""

import uuid
from dataclasses import dataclass

from qdrant_client import AsyncQdrantClient
from qdrant_client.http import models as qm
from sqlalchemy import select
from sqlalchemy.ext.asyncio import AsyncEngine, async_sessionmaker

from code_memory.db_models.registry import CodeChunk, Repository, RepositoryBranch
from code_memory.embeddings import EmbeddingError, EmbeddingProvider
from code_memory.registry.branches import BranchRegistryService
from code_memory.registry.projects import ProjectRegistryService
from code_memory.registry.repositories import RepositoryRegistryService
from code_memory.retrieval.errors import (
    InvalidSearchLimitError,
    InvalidSearchQueryError,
    SearchScopeError,
    VectorQueryError,
)

DEFAULT_SEARCH_LIMIT = 10
MAX_SEARCH_LIMIT = 50
MAX_QUERY_LENGTH = 2000
MAX_SNIPPET_CHARS = 2000

TRUNCATED_SUFFIX = "\n... [truncated]"


@dataclass(frozen=True, slots=True)
class SearchHit:
    """One authoritative result, resolved through PostgreSQL."""

    chunk_id: str
    repository_id: str
    repository_name: str
    branch: str
    commit_sha: str
    file_path: str
    start_line: int
    end_line: int
    language: str | None
    score: float
    snippet: str

    def as_dict(self) -> dict[str, object]:
        return {
            "chunk_id": self.chunk_id,
            "repository_id": self.repository_id,
            "repository_name": self.repository_name,
            "branch": self.branch,
            "commit_sha": self.commit_sha,
            "file_path": self.file_path,
            "start_line": self.start_line,
            "end_line": self.end_line,
            "language": self.language,
            "score": self.score,
            "snippet": self.snippet,
        }


@dataclass(frozen=True, slots=True)
class SearchOutcome:
    """Search result plus the count of points PostgreSQL did not confirm."""

    hits: tuple[SearchHit, ...]
    stale_dropped: int

    def as_dict(self) -> dict[str, object]:
        return {
            "hits": [hit.as_dict() for hit in self.hits],
            "stale_dropped": self.stale_dropped,
        }


class SemanticSearchService:
    """Embed a query, filter the shared collection, resolve through PostgreSQL.

    ``project_id`` is mandatory and never inferred: every Qdrant filter carries it,
    and the PostgreSQL resolution repeats the project check, so a point that leaked
    across projects is indistinguishable from a missing row. Optional ``repository_id``
    and ``branch`` narrow the scope; an unresolvable branch is a structured error
    rather than an empty result set.
    """

    def __init__(
        self,
        engine: AsyncEngine,
        *,
        client: AsyncQdrantClient,
        embeddings: EmbeddingProvider,
        collection: str,
    ) -> None:
        self._engine = engine
        self._client = client
        self._embeddings = embeddings
        self._collection = collection
        self._sessions = async_sessionmaker(engine, expire_on_commit=False)

    async def search(
        self,
        project_id: uuid.UUID,
        query: str,
        *,
        repository_id: uuid.UUID | None = None,
        branch: str | None = None,
        limit: int = DEFAULT_SEARCH_LIMIT,
    ) -> SearchOutcome:
        _validate_query(query)
        _validate_limit(limit)
        await ProjectRegistryService(self._engine).get_project(project_id)
        if repository_id is not None:
            await RepositoryRegistryService(self._engine).get_repository(project_id, repository_id)
        branch_ids = await _resolve_branch_ids(self._engine, project_id, repository_id, branch)

        vector = await self._query_vector(query)
        points = await self._query_points(vector, project_id, repository_id, branch_ids, limit)
        hits, stale_dropped = await self._resolve(points, project_id, repository_id, branch_ids)
        return SearchOutcome(hits=hits, stale_dropped=stale_dropped)

    async def _query_vector(self, query: str) -> list[float]:
        result = await self._embeddings.embed([query.strip()])
        if not result.vectors:
            raise EmbeddingError("embedding returned no vector for the query")
        return result.vectors[0]

    async def _query_points(
        self,
        vector: list[float],
        project_id: uuid.UUID,
        repository_id: uuid.UUID | None,
        branch_ids: list[uuid.UUID],
        limit: int,
    ) -> list[qm.ScoredPoint]:
        conditions: list[qm.FieldCondition] = [
            qm.FieldCondition(key="project_id", match=qm.MatchValue(value=str(project_id)))
        ]
        if repository_id is not None:
            conditions.append(
                qm.FieldCondition(
                    key="repository_id", match=qm.MatchValue(value=str(repository_id))
                )
            )
        if branch_ids:
            conditions.append(
                qm.FieldCondition(
                    key="branch_id",
                    match=qm.MatchAny(any=[str(branch_id) for branch_id in branch_ids]),
                )
            )
        try:
            response = await self._client.query_points(
                collection_name=self._collection,
                query=vector,
                limit=limit,
                with_payload=False,
                query_filter=qm.Filter(must=conditions),
            )
        except Exception as exc:  # noqa: BLE001 - report the category, never the driver message
            raise VectorQueryError("query rejected", type(exc).__name__) from None
        return list(response.points)

    async def _resolve(
        self,
        points: list[qm.ScoredPoint],
        project_id: uuid.UUID,
        repository_id: uuid.UUID | None,
        branch_ids: list[uuid.UUID],
    ) -> tuple[tuple[SearchHit, ...], int]:
        """Resolve every point through PostgreSQL, rechecking the full scope.

        PostgreSQL is the tie-breaker: a point whose row is missing, belongs to
        another project, to another repository, or to a branch outside the
        requested scope is dropped rather than served, so a stale or out-of-scope
        vector can never become a hit. Ranking order is preserved.
        """
        if not points:
            return (), 0
        ordered = [uuid.UUID(str(point.id)) for point in points]
        scores = {uuid.UUID(str(point.id)): float(point.score or 0.0) for point in points}
        conditions = [CodeChunk.id.in_(ordered), Repository.project_id == project_id]
        if repository_id is not None:
            conditions.append(CodeChunk.repository_id == repository_id)
        if branch_ids:
            conditions.append(CodeChunk.branch_id.in_(branch_ids))
        async with self._sessions() as session:
            result = await session.execute(
                select(CodeChunk, Repository.name, RepositoryBranch.branch_name)
                .join(Repository, Repository.id == CodeChunk.repository_id)
                .join(
                    RepositoryBranch,
                    (RepositoryBranch.repository_id == CodeChunk.repository_id)
                    & (RepositoryBranch.id == CodeChunk.branch_id),
                )
                .where(*conditions)
            )
            rows = list(result.all())

        by_id = {
            chunk.id: (chunk, repository_name, branch_name)
            for chunk, repository_name, branch_name in rows
        }
        hits: list[SearchHit] = []
        for chunk_id in ordered:
            resolved = by_id.get(chunk_id)
            if resolved is None:
                continue
            chunk, repository_name, branch_name = resolved
            hits.append(
                SearchHit(
                    chunk_id=str(chunk.id),
                    repository_id=str(chunk.repository_id),
                    repository_name=repository_name,
                    branch=branch_name,
                    commit_sha=chunk.commit_sha,
                    file_path=chunk.file_path,
                    start_line=chunk.start_line,
                    end_line=chunk.end_line,
                    language=chunk.language,
                    score=scores.get(chunk_id, 0.0),
                    snippet=_snippet(chunk.content),
                )
            )
        return tuple(hits), len(ordered) - len(hits)


async def _resolve_branch_ids(
    engine: AsyncEngine,
    project_id: uuid.UUID,
    repository_id: uuid.UUID | None,
    branch: str | None,
) -> list[uuid.UUID]:
    """Resolve a branch name to the branch ids that may satisfy the query.

    Without a repository the same branch name may exist on several repositories of
    the project, so every match is returned; with one, the branch must exist there.
    """
    if branch is None:
        return []
    if repository_id is not None:
        branches = BranchRegistryService(engine)
        for existing in await branches.list_branches(project_id, repository_id):
            if existing.branch_name == branch:
                return [existing.id]
        raise SearchScopeError(f"unknown branch in repository: {branch}")

    async with engine.connect() as connection:
        result = await connection.execute(
            select(RepositoryBranch.id)
            .join(Repository, Repository.id == RepositoryBranch.repository_id)
            .where(Repository.project_id == project_id, RepositoryBranch.branch_name == branch)
            .order_by(RepositoryBranch.id)
        )
        ids = list(result.scalars())
    if not ids:
        raise SearchScopeError(f"unknown branch in project: {branch}")
    return ids


def _validate_query(query: str) -> None:
    if not isinstance(query, str) or not query.strip():
        raise InvalidSearchQueryError("query must be a non-empty string")
    if len(query) > MAX_QUERY_LENGTH:
        raise InvalidSearchQueryError("query is too long")


def _validate_limit(limit: int) -> None:
    if isinstance(limit, bool) or not isinstance(limit, int):
        raise InvalidSearchLimitError("limit must be an integer")
    if limit < 1 or limit > MAX_SEARCH_LIMIT:
        raise InvalidSearchLimitError(f"limit must be between 1 and {MAX_SEARCH_LIMIT}")


def _snippet(content: str) -> str:
    if len(content) <= MAX_SNIPPET_CHARS:
        return content
    return content[:MAX_SNIPPET_CHARS] + TRUNCATED_SUFFIX
