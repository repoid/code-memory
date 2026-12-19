"""Documentation chunk persistence over ``documentation_chunks`` (data-model.md §8).

Chunks carry the vectors. Scope is inherited from the source through
``source_id`` and is never denormalized onto the chunk row; it *is* denormalized
into the Qdrant payload at write time (uuid-qdrant-contract.md §2). Every chunk
is committed to PostgreSQL before its point is embedded and upserted, and a sync
failure preserves the committed row (uuid-qdrant-contract.md §3, §7).
"""

import uuid
from collections.abc import Sequence
from dataclasses import dataclass
from datetime import UTC, datetime

from sqlalchemy import select
from sqlalchemy.exc import IntegrityError
from sqlalchemy.ext.asyncio import AsyncEngine, async_sessionmaker

from code_memory.db_models.documentation import DocumentationChunk, DocumentationSource
from code_memory.documentation.errors import (
    ChunkConflictError,
    DocumentationChunkNotFoundError,
    DocumentationSourceNotFoundError,
    InvalidChunkInputError,
)
from code_memory.documentation.hashing import content_hash, is_content_hash
from code_memory.sync import QdrantSyncService, SyncSummary, VectorRecord


@dataclass(frozen=True)
class ChunkInput:
    """One documentation chunk of a source.

    ``ordinal`` is 0-based and unique within a source
    (``uq_documentation_chunks_source_ordinal``). ``content_hash`` is optional:
    when omitted the service computes the SHA-256 digest of ``content``, and
    when supplied it must match, so a commit SHA (40 hex) can never be mistaken
    for a content hash (64 hex).
    """

    ordinal: int
    content: str
    content_hash: str | None = None
    token_count: int | None = None
    start_char: int | None = None
    end_char: int | None = None


class DocumentationChunkService:
    """Persist, list, and fetch documentation chunks of a source.

    Provenance is always derived: ``source_id`` comes from the caller and the
    scope comes from that source, so a chunk can never disagree with its source.
    Raw database exceptions never escape this API; a duplicate ordinal resolves
    to a structured :class:`~code_memory.documentation.errors.ChunkConflictError`.
    """

    def __init__(
        self,
        engine: AsyncEngine,
        *,
        sync: QdrantSyncService | None = None,
        collection: str | None = None,
    ) -> None:
        if (sync is None) != (collection is None):
            raise ValueError("sync and collection must be supplied together")
        self._sessions = async_sessionmaker(engine, expire_on_commit=False)
        self._sync = sync
        self._collection = collection if collection is not None else ""

    async def insert_chunks(
        self, source_id: uuid.UUID, chunks: Sequence[ChunkInput]
    ) -> list[DocumentationChunk]:
        """Commit a batch of chunks, then embed and upsert their points."""
        if not chunks:
            return []
        prepared = [self._prepare(chunk) for chunk in chunks]
        seen_ordinals: set[int] = set()
        for item in prepared:
            if item.ordinal in seen_ordinals:
                raise InvalidChunkInputError(f"duplicate ordinal {item.ordinal}")
            seen_ordinals.add(item.ordinal)
        now = datetime.now(UTC)
        async with self._sessions.begin() as session:
            source = await session.get(DocumentationSource, source_id)
            if source is None:
                raise DocumentationSourceNotFoundError(source_id)
            created: list[DocumentationChunk] = []
            for item in prepared:
                chunk = DocumentationChunk(
                    id=uuid.uuid7(),
                    source_id=source_id,
                    ordinal=item.ordinal,
                    content=item.content,
                    content_hash=item.content_hash,
                    token_count=item.token_count,
                    start_char=item.start_char,
                    end_char=item.end_char,
                    created_at=now,
                )
                session.add(chunk)
                created.append(chunk)
            try:
                await session.flush()
            except IntegrityError:
                raise ChunkConflictError("duplicate ordinal for this source") from None
        await self._sync_chunks(source, created)
        return created

    async def list_chunks(self, source_id: uuid.UUID) -> list[DocumentationChunk]:
        """List a source's chunks in ordinal order."""
        async with self._sessions() as session:
            source = await session.get(DocumentationSource, source_id)
            if source is None:
                raise DocumentationSourceNotFoundError(source_id)
            result = await session.execute(
                select(DocumentationChunk)
                .where(DocumentationChunk.source_id == source_id)
                .order_by(DocumentationChunk.ordinal)
            )
            return list(result.scalars())

    async def get_chunk(self, chunk_id: uuid.UUID) -> DocumentationChunk:
        """Fetch one chunk; scope is inherited from its source."""
        async with self._sessions() as session:
            chunk = await session.get(DocumentationChunk, chunk_id)
            if chunk is None:
                raise DocumentationChunkNotFoundError(chunk_id)
            return chunk

    async def _sync_chunks(
        self, source: DocumentationSource, chunks: Sequence[DocumentationChunk]
    ) -> SyncSummary:
        sync = self._sync
        if sync is None or not self._collection:
            return SyncSummary(synced=0, skipped=0, failed=0)
        records = [
            VectorRecord(
                id=chunk.id,
                text=chunk.content,
                payload=_payload(source, chunk),
            )
            for chunk in chunks
        ]
        return await sync.sync_records(self._collection, records)

    @staticmethod
    def _prepare(chunk: ChunkInput) -> ChunkInput:
        if isinstance(chunk.ordinal, bool) or not isinstance(chunk.ordinal, int):
            raise InvalidChunkInputError("ordinal must be an integer")
        if chunk.ordinal < 0:
            raise InvalidChunkInputError("ordinal must be non-negative")
        if not isinstance(chunk.content, str) or not chunk.content:
            raise InvalidChunkInputError("content must be a non-empty string")
        if chunk.token_count is not None and (
            isinstance(chunk.token_count, bool)
            or not isinstance(chunk.token_count, int)
            or chunk.token_count < 0
        ):
            raise InvalidChunkInputError("token_count must be a non-negative integer")
        for name, value in (("start_char", chunk.start_char), ("end_char", chunk.end_char)):
            if value is not None and (
                isinstance(value, bool) or not isinstance(value, int) or value < 0
            ):
                raise InvalidChunkInputError(f"{name} must be a non-negative integer")
        if (
            chunk.start_char is not None
            and chunk.end_char is not None
            and chunk.end_char < chunk.start_char
        ):
            raise InvalidChunkInputError("end_char must be greater than or equal to start_char")
        computed = content_hash(chunk.content)
        if chunk.content_hash is None:
            return ChunkInput(
                ordinal=chunk.ordinal,
                content=chunk.content,
                content_hash=computed,
                token_count=chunk.token_count,
                start_char=chunk.start_char,
                end_char=chunk.end_char,
            )
        if not is_content_hash(chunk.content_hash):
            raise InvalidChunkInputError("content_hash must be a 64-character hex digest")
        if chunk.content_hash != computed:
            raise InvalidChunkInputError("content_hash does not match content")
        return chunk


def _payload(source: DocumentationSource, chunk: DocumentationChunk) -> dict[str, object]:
    """Denormalize the source's scope into the chunk payload (contract §2)."""
    payload: dict[str, object] = {
        "scope": source.scope,
        "source_id": str(source.id),
        "content_hash": chunk.content_hash,
    }
    if source.project_id is not None:
        payload["project_id"] = str(source.project_id)
    if source.repository_id is not None:
        payload["repository_id"] = str(source.repository_id)
    return payload
