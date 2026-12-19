"""Documentation source registration over ``documentation_sources`` (data-model.md §7).

A source is metadata: it holds no vectors of its own. Its ``content_hash``
identifies the ingested text, and the three partial unique indexes reject the
same content twice inside one scope (OQ-5 default). Chunks carry the vectors and
inherit scope through ``source_id`` (see chunks.py).

Every operation except ``create_source`` and ``list_sources`` requires the caller
to assert the scope the source must sit in, so an operation never silently
reaches into another project's context. ``source_type`` and ``uri`` must agree:
``url`` sources carry a uri, ``text`` sources carry none, and ``file`` sources
may carry either.

Deleting a source cascades its chunks in PostgreSQL; the derived Qdrant points
are removed here because the cascade is invisible to the vector index.
"""

import uuid
from dataclasses import dataclass
from datetime import UTC, datetime

from sqlalchemy import select
from sqlalchemy.exc import IntegrityError
from sqlalchemy.ext.asyncio import AsyncEngine, AsyncSession, async_sessionmaker

from code_memory.db_models.documentation import DocumentationChunk, DocumentationSource
from code_memory.db_models.registry import Project, Repository
from code_memory.documentation.errors import (
    DocumentationSourceNotFoundError,
    InvalidSourceInputError,
    SourceConflictError,
)
from code_memory.documentation.hashing import content_hash, is_content_hash
from code_memory.documentation.ownership import (
    context_matches,
    require_source,
    validate_scope,
)
from code_memory.registry.errors import ProjectNotFoundError, RepositoryNotFoundError
from code_memory.sync import QdrantSyncService

VALID_SOURCE_TYPES = frozenset({"file", "url", "text"})

MAX_TITLE_LENGTH = 500
MAX_URI_LENGTH = 2048
MIN_PAGE_SIZE = 1
MAX_PAGE_SIZE = 500
DEFAULT_PAGE_SIZE = 100


@dataclass(frozen=True)
class SourceInput:
    """One documentation source to register.

    ``content`` is required because the source table stores no content: it is
    hashed into ``content_hash``, the identity the partial unique indexes use.
    ``content_hash`` may be supplied and must then match the computed digest, so
    a commit SHA (40 hex) can never be mistaken for a content hash (64 hex).

    ``source_type`` and ``uri`` must agree: ``url`` requires a ``uri``, ``text``
    carries none, and ``file`` may carry either.
    """

    scope: str
    source_type: str
    title: str
    content: str
    project_id: uuid.UUID | None = None
    repository_id: uuid.UUID | None = None
    uri: str | None = None
    content_hash: str | None = None


@dataclass(frozen=True)
class SourceUpdate:
    """Mutable metadata of an existing source.

    ``content_hash`` is not mutable: it identifies the ingested content, so
    re-ingesting different content registers a new source. A field left as
    ``None`` keeps its current value, so clearing ``uri`` requires ``clear_uri``.

    The resulting ``source_type``/``uri`` pair must agree, so a source cannot be
    changed into a ``text`` source while keeping its uri.
    """

    title: str | None = None
    uri: str | None = None
    source_type: str | None = None
    clear_uri: bool = False


class DocumentationSourceService:
    """Register, read, update, and delete documentation sources.

    Scope and ownership follow the lattice the database CHECK constraints
    enforce (ownership-and-isolation.md): global sources carry no ownership
    columns, a project source carries only its project, and a repository source
    always carries its project. Retrieval never crosses the requested scope, so
    an unknown id and an out-of-scope id raise the same
    :class:`~code_memory.documentation.errors.DocumentationSourceNotFoundError`.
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

    async def create_source(self, source: SourceInput) -> DocumentationSource:
        validate_scope(source.scope, source.project_id, source.repository_id)
        _validate_source(source)
        _validate_type_uri(source.source_type, source.uri)
        now = datetime.now(UTC)
        async with self._sessions.begin() as session:
            await _require_ownership(session, source.project_id, source.repository_id)
            row = DocumentationSource(
                id=uuid.uuid7(),
                scope=source.scope,
                project_id=source.project_id,
                repository_id=source.repository_id,
                source_type=source.source_type,
                uri=source.uri,
                title=source.title,
                content_hash=source.content_hash or content_hash(source.content),
                created_at=now,
                updated_at=now,
            )
            session.add(row)
            try:
                await session.flush()
            except IntegrityError:
                raise SourceConflictError(source.scope) from None
        return row

    async def get_source(
        self,
        source_id: uuid.UUID,
        *,
        scope: str,
        project_id: uuid.UUID | None = None,
        repository_id: uuid.UUID | None = None,
    ) -> DocumentationSource:
        """Fetch one source inside the caller's asserted context."""
        validate_scope(scope, project_id, repository_id)
        async with self._sessions() as session:
            row = await session.get(DocumentationSource, source_id)
            if row is None or not context_matches(
                row, scope=scope, project_id=project_id, repository_id=repository_id
            ):
                raise DocumentationSourceNotFoundError(source_id)
            return row

    async def list_sources(
        self,
        *,
        scope: str,
        project_id: uuid.UUID | None = None,
        repository_id: uuid.UUID | None = None,
        limit: int = DEFAULT_PAGE_SIZE,
        offset: int = 0,
    ) -> list[DocumentationSource]:
        """List sources inside one explicit scope, newest first, paginated."""
        validate_scope(scope, project_id, repository_id)
        _validate_pagination(limit, offset)
        statement = (
            select(DocumentationSource)
            .where(DocumentationSource.scope == scope)
            .order_by(DocumentationSource.created_at.desc(), DocumentationSource.id)
        )
        if project_id is not None:
            statement = statement.where(DocumentationSource.project_id == project_id)
        if repository_id is not None:
            statement = statement.where(DocumentationSource.repository_id == repository_id)
        async with self._sessions() as session:
            result = await session.execute(statement.limit(limit).offset(offset))
            return list(result.scalars())

    async def update_source(
        self,
        source_id: uuid.UUID,
        update: SourceUpdate,
        *,
        scope: str,
        project_id: uuid.UUID | None = None,
        repository_id: uuid.UUID | None = None,
    ) -> DocumentationSource:
        """Update supported metadata; ownership and ``content_hash`` never change.

        The source must sit in the asserted context, and the resulting
        ``source_type``/``uri`` pair must agree, so a source cannot be turned into
        a ``text`` source while keeping its uri.
        """
        validate_scope(scope, project_id, repository_id)
        if update.title is not None:
            _validate_title(update.title)
        if update.uri is not None:
            _validate_uri(update.uri)
        if update.source_type is not None and update.source_type not in VALID_SOURCE_TYPES:
            raise InvalidSourceInputError(f"unknown source_type: {update.source_type}")
        now = datetime.now(UTC)
        async with self._sessions.begin() as session:
            row = await require_source(
                session, source_id, scope=scope, project_id=project_id, repository_id=repository_id
            )
            if update.title is not None:
                row.title = update.title
            if update.clear_uri:
                row.uri = None
            elif update.uri is not None:
                row.uri = update.uri
            if update.source_type is not None:
                row.source_type = update.source_type
            _validate_type_uri(row.source_type, row.uri)
            row.updated_at = now
            return row

    async def delete_source(
        self,
        source_id: uuid.UUID,
        *,
        scope: str,
        project_id: uuid.UUID | None = None,
        repository_id: uuid.UUID | None = None,
    ) -> list[uuid.UUID]:
        """Delete the source; its chunks cascade in PostgreSQL (data-model.md §8).

        Returns the ids of the cascaded chunks so their Qdrant points can be
        removed. A failed point delete is non-fatal: the point lingers, the sync
        service records it, and reconciliation or a retry removes it
        (uuid-qdrant-contract.md §7).
        """
        validate_scope(scope, project_id, repository_id)
        async with self._sessions.begin() as session:
            row = await require_source(
                session, source_id, scope=scope, project_id=project_id, repository_id=repository_id
            )
            result = await session.execute(
                select(DocumentationChunk.id).where(DocumentationChunk.source_id == source_id)
            )
            chunk_ids = [found[0] for found in result.all()]
            await session.delete(row)
        sync = self._sync
        if sync is not None and self._collection and chunk_ids:
            await sync.delete_records(self._collection, chunk_ids)
        return chunk_ids


def _validate_source(source: SourceInput) -> None:
    if source.source_type not in VALID_SOURCE_TYPES:
        raise InvalidSourceInputError(f"unknown source_type: {source.source_type}")
    _validate_title(source.title)
    _validate_uri(source.uri)
    _validate_content(source.content)
    if source.content_hash is None:
        return
    if not is_content_hash(source.content_hash):
        raise InvalidSourceInputError("content_hash must be a 64-character hex digest")
    if source.content_hash != content_hash(source.content):
        raise InvalidSourceInputError("content_hash does not match content")


def _validate_title(title: str) -> None:
    if not isinstance(title, str) or not title.strip():
        raise InvalidSourceInputError("title must be a non-empty string")
    if len(title) > MAX_TITLE_LENGTH:
        raise InvalidSourceInputError("title has an invalid length")


def _validate_uri(uri: str | None) -> None:
    if uri is None:
        return
    if not isinstance(uri, str) or not uri.strip():
        raise InvalidSourceInputError("uri must be a non-empty string")
    if len(uri) > MAX_URI_LENGTH:
        raise InvalidSourceInputError("uri has an invalid length")


def _validate_type_uri(source_type: str, uri: str | None) -> None:
    """Enforce that ``source_type`` and ``uri`` describe the same kind of source.

    A ``url`` source is a remote document and must say where it came from; a
    ``text`` source is pasted content and must not claim a location. ``file``
    sources are unconstrained: their uri is optional provenance.
    """
    if source_type == "url" and uri is None:
        raise InvalidSourceInputError("url source requires a uri")
    if source_type == "text" and uri is not None:
        raise InvalidSourceInputError("text source carries no uri")


def _validate_content(content: str) -> None:
    if not isinstance(content, str) or not content.strip():
        raise InvalidSourceInputError("content must be a non-empty string")


def _validate_pagination(limit: int, offset: int) -> None:
    if isinstance(limit, bool) or not isinstance(limit, int):
        raise InvalidSourceInputError("limit must be an integer")
    if not MIN_PAGE_SIZE <= limit <= MAX_PAGE_SIZE:
        raise InvalidSourceInputError("limit is out of range")
    if isinstance(offset, bool) or not isinstance(offset, int):
        raise InvalidSourceInputError("offset must be an integer")
    if offset < 0:
        raise InvalidSourceInputError("offset must be non-negative")


async def _require_ownership(
    session: AsyncSession,
    project_id: uuid.UUID | None,
    repository_id: uuid.UUID | None,
) -> None:
    """Resolve the stated ownership against the registry.

    Mirrors ``fk_documentation_sources_repository_in_project`` so a repository
    belonging to another project raises a structured error instead of an
    integrity violation (ownership-and-isolation.md).
    """
    if project_id is None:
        return
    project = await session.get(Project, project_id)
    if project is None:
        raise ProjectNotFoundError(project_id)
    if repository_id is None:
        return
    repository = await session.get(Repository, repository_id)
    if repository is None:
        raise RepositoryNotFoundError(repository_id)
    if repository.project_id != project_id:
        raise RepositoryNotFoundError(repository_id)
