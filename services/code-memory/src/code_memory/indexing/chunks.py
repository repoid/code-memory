import hashlib
import re
import uuid
from collections.abc import Sequence
from dataclasses import dataclass

from sqlalchemy import select
from sqlalchemy.exc import IntegrityError
from sqlalchemy.ext.asyncio import AsyncEngine, async_sessionmaker

from code_memory.db_models.registry import CodeChunk, IndexingRun, Repository
from code_memory.indexing.errors import (
    ChunkConflictError,
    ChunkNotFoundError,
    InvalidChunkInputError,
    RunNotActiveError,
    RunNotFoundError,
)
from code_memory.registry.errors import RepositoryNotFoundError

CONTENT_HASH_PATTERN = r"^[0-9a-fA-F]{64}$"
HASH_RE = re.compile(CONTENT_HASH_PATTERN)

VALID_CHUNK_KINDS = frozenset({"symbol", "file", "block"})
ACTIVE_RUN_STATUSES = ("pending", "running")

MAX_FILE_PATH_LENGTH = 4096
MAX_LANGUAGE_LENGTH = 64
MAX_SYMBOL_LENGTH = 512


@dataclass(frozen=True)
class ChunkInput:
    """One indexed code unit; provenance is always derived from the run.

    ``content_hash`` is optional: when omitted the service computes the
    SHA-256 hex digest of ``content`` (data-model.md §5). When supplied it
    must be a 64-character hex digest that matches the computed value, so a
    commit SHA (40 hex) can never be mistaken for a content hash (64 hex).
    """

    ordinal: int
    file_path: str
    chunk_kind: str
    start_line: int
    end_line: int
    content: str
    content_hash: str | None = None
    language: str | None = None
    symbol: str | None = None
    token_count: int | None = None


class CodeChunkService:
    """Batch persistence for code chunks (data-model.md §5).

    ``repository_id``, ``branch_id``, ``run_id`` and ``commit_sha`` are always
    derived from the producing run, so the 4-column composite FK
    ``fk_code_chunks_run_provenance`` can never disagree: the run exists,
    belongs to the chunk's repository, belongs to the chunk's branch, and
    indexed the chunk's exact commit. Chunk insertion is only allowed while
    the run is pending or running. Raw database exceptions never escape this
    API; uniqueness violations resolve to a structured ``ChunkConflictError``.
    """

    def __init__(self, engine: AsyncEngine) -> None:
        self._sessions = async_sessionmaker(engine, expire_on_commit=False)

    async def insert_chunks(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        run_id: uuid.UUID,
        chunks: Sequence[ChunkInput],
    ) -> list[CodeChunk]:
        if not chunks:
            return []
        prepared = [self._prepare(chunk) for chunk in chunks]
        seen_ordinals: set[int] = set()
        for item in prepared:
            if item.ordinal in seen_ordinals:
                raise InvalidChunkInputError(f"duplicate ordinal {item.ordinal}")
            seen_ordinals.add(item.ordinal)
        async with self._sessions.begin() as session:
            repository = await session.get(Repository, repository_id)
            if repository is None or repository.project_id != project_id:
                raise RepositoryNotFoundError(repository_id)
            run = await session.get(IndexingRun, run_id)
            if run is None or run.repository_id != repository_id:
                raise RunNotFoundError(run_id)
            if run.status not in ACTIVE_RUN_STATUSES:
                raise RunNotActiveError(run_id, run.status)
            created: list[CodeChunk] = []
            for item in prepared:
                chunk = CodeChunk(
                    id=uuid.uuid7(),
                    repository_id=run.repository_id,
                    branch_id=run.branch_id,
                    run_id=run.id,
                    commit_sha=run.commit_sha,
                    ordinal=item.ordinal,
                    file_path=item.file_path,
                    language=item.language,
                    symbol=item.symbol,
                    chunk_kind=item.chunk_kind,
                    start_line=item.start_line,
                    end_line=item.end_line,
                    content=item.content,
                    content_hash=item.content_hash,
                    token_count=item.token_count,
                )
                session.add(chunk)
                created.append(chunk)
            try:
                await session.flush()
            except IntegrityError:
                raise ChunkConflictError(
                    "duplicate ordinal or provenance constraint violation"
                ) from None
            return created

    async def list_chunks(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        *,
        branch_id: uuid.UUID | None = None,
        commit_sha: str | None = None,
    ) -> list[CodeChunk]:
        async with self._sessions() as session:
            repository = await session.get(Repository, repository_id)
            if repository is None or repository.project_id != project_id:
                raise RepositoryNotFoundError(repository_id)
            statement = select(CodeChunk).where(CodeChunk.repository_id == repository_id)
            if branch_id is not None:
                statement = statement.where(CodeChunk.branch_id == branch_id)
            if commit_sha is not None:
                statement = statement.where(CodeChunk.commit_sha == commit_sha)
            result = await session.execute(statement.order_by(CodeChunk.run_id, CodeChunk.ordinal))
            return list(result.scalars())

    async def get_chunk(
        self, project_id: uuid.UUID, repository_id: uuid.UUID, chunk_id: uuid.UUID
    ) -> CodeChunk:
        async with self._sessions() as session:
            repository = await session.get(Repository, repository_id)
            if repository is None or repository.project_id != project_id:
                raise RepositoryNotFoundError(repository_id)
            chunk = await session.get(CodeChunk, chunk_id)
            if chunk is None or chunk.repository_id != repository_id:
                raise ChunkNotFoundError(chunk_id)
            return chunk

    @staticmethod
    def _prepare(chunk: ChunkInput) -> ChunkInput:
        if isinstance(chunk.ordinal, bool) or not isinstance(chunk.ordinal, int):
            raise InvalidChunkInputError("ordinal must be an integer")
        if chunk.ordinal < 0:
            raise InvalidChunkInputError("ordinal must be non-negative")
        if not isinstance(chunk.file_path, str) or not chunk.file_path:
            raise InvalidChunkInputError("file_path must be a non-empty string")
        if len(chunk.file_path) > MAX_FILE_PATH_LENGTH:
            raise InvalidChunkInputError("file_path has an invalid length")
        if chunk.language is not None and (
            not isinstance(chunk.language, str) or len(chunk.language) > MAX_LANGUAGE_LENGTH
        ):
            raise InvalidChunkInputError("language has an invalid length")
        if chunk.symbol is not None and (
            not isinstance(chunk.symbol, str) or len(chunk.symbol) > MAX_SYMBOL_LENGTH
        ):
            raise InvalidChunkInputError("symbol has an invalid length")
        if chunk.chunk_kind not in VALID_CHUNK_KINDS:
            raise InvalidChunkInputError(f"unknown chunk_kind: {chunk.chunk_kind}")
        for name, value in (("start_line", chunk.start_line), ("end_line", chunk.end_line)):
            if isinstance(value, bool) or not isinstance(value, int) or value < 1:
                raise InvalidChunkInputError(f"{name} must be a positive integer")
        if chunk.end_line < chunk.start_line:
            raise InvalidChunkInputError("end_line must be greater than or equal to start_line")
        if not isinstance(chunk.content, str) or not chunk.content:
            raise InvalidChunkInputError("content must be a non-empty string")
        if chunk.token_count is not None and (
            isinstance(chunk.token_count, bool)
            or not isinstance(chunk.token_count, int)
            or chunk.token_count < 0
        ):
            raise InvalidChunkInputError("token_count must be a non-negative integer")
        computed_hash = hashlib.sha256(chunk.content.encode("utf-8")).hexdigest()
        if chunk.content_hash is None:
            return ChunkInput(
                ordinal=chunk.ordinal,
                file_path=chunk.file_path,
                chunk_kind=chunk.chunk_kind,
                start_line=chunk.start_line,
                end_line=chunk.end_line,
                content=chunk.content,
                content_hash=computed_hash,
                language=chunk.language,
                symbol=chunk.symbol,
                token_count=chunk.token_count,
            )
        if not isinstance(chunk.content_hash, str) or not HASH_RE.fullmatch(chunk.content_hash):
            raise InvalidChunkInputError("content_hash must be a 64-character hex digest")
        if chunk.content_hash != computed_hash:
            raise InvalidChunkInputError("content_hash does not match content")
        return chunk
