"""Persistent agent-memory CRUD over ``agent_memories`` (data-model.md §6).

PostgreSQL is authoritative. Every write commits the row first, then hands the
record to :class:`~code_memory.sync.QdrantSyncService`, which embeds and upserts
the derived point; an embedding or upsert failure preserves the committed row
and is surfaced through the sync service's failure tracking
(uuid-qdrant-contract.md §3, §7).

Scope and ownership follow the lattice the database CHECK constraints enforce
(ownership-and-isolation.md). Caller-supplied project identity is not
authentication or authorization (OQ-1, deferred to CM-03): the service trusts
the scope the caller states and enforces the lattice around it. Every read,
update, archive, and delete states the scope it operates in, so an operation
never silently reaches into another project's context.
"""

import hashlib
import uuid
from collections.abc import Sequence
from dataclasses import dataclass
from datetime import UTC, datetime

from sqlalchemy import delete, or_, select
from sqlalchemy.exc import IntegrityError
from sqlalchemy.ext.asyncio import AsyncEngine, AsyncSession, async_sessionmaker

from code_memory.db_models.agent_memory import AgentMemory
from code_memory.db_models.registry import Project, Repository
from code_memory.memory.errors import (
    InvalidMemoryInputError,
    InvalidMemoryScopeError,
    MemoryNotFoundError,
    MemoryPersistenceError,
)
from code_memory.registry.errors import ProjectNotFoundError, RepositoryNotFoundError
from code_memory.sync import QdrantSyncService, SyncSummary, VectorRecord

VALID_SCOPES = frozenset({"global", "project", "repository", "session"})
VALID_MEMORY_TYPES = frozenset({"decision", "preference", "fact", "convention", "fix"})

MAX_TITLE_LENGTH = 500
MAX_SESSION_ID_LENGTH = 128
MIN_IMPORTANCE = 0
MAX_IMPORTANCE = 100
MIN_PAGE_SIZE = 1
MAX_PAGE_SIZE = 500
DEFAULT_PAGE_SIZE = 100


@dataclass(frozen=True)
class MemoryInput:
    """One agent memory to persist.

    ``scope`` selects the ownership lattice; ``project_id``, ``repository_id``
    and ``session_id`` must agree with it. ``expires_at`` is optional and
    timezone-aware (OQ-10 default: the nullable ``expires_at`` column is kept,
    importance-based eviction stays deferred).
    """

    scope: str
    memory_type: str
    title: str
    content: str
    project_id: uuid.UUID | None = None
    repository_id: uuid.UUID | None = None
    session_id: str | None = None
    importance: int = 0
    expires_at: datetime | None = None


@dataclass(frozen=True)
class MemoryUpdate:
    """Mutable fields of an existing memory.

    Identity (``id``) and ownership (``scope``, ``project_id``,
    ``repository_id``, ``session_id``) are never mutable here. A field left as
    ``None`` keeps its current value, so clearing an expiration requires
    ``clear_expires`` rather than passing ``None`` for ``expires_at``.
    """

    title: str | None = None
    content: str | None = None
    memory_type: str | None = None
    importance: int | None = None
    expires_at: datetime | None = None
    clear_expires: bool = False


@dataclass(frozen=True)
class MemorySweepSummary:
    """Outcome of one TTL sweep (OQ-10 default behaviour).

    ``expired`` counts PostgreSQL rows removed; ``points_deleted`` counts the
    mirrored Qdrant points removed, which may be lower when a delete failed
    (non-fatal, reconciled later).
    """

    expired: int
    points_deleted: int


class AgentMemoryService:
    """Create, read, update, archive, delete, and sweep agent memories.

    Every operation except ``create_memory`` and ``sweep_expired`` requires the
    caller to assert the context the memory must sit in: ``scope`` is mandatory
    and ``project_id``/``repository_id``/``session_id`` narrow it. A memory whose
    scope or ownership disagrees with that context is indistinguishable from an
    unknown id — both raise
    :class:`~code_memory.memory.errors.MemoryNotFoundError` — so a memory cannot
    be read, updated, or deleted across projects by guessing ids. An inconsistent
    context (for example ``global`` with a ``project_id``) is a caller mistake and
    raises :class:`~code_memory.memory.errors.InvalidMemoryScopeError`.

    Retrieval (``get_memory`` and ``list_memories``) never returns an expired
    memory, so an archived memory — one whose ``expires_at`` has passed —
    disappears from retrieval immediately and is removed by ``sweep_expired``.

    Passing ``sync`` and ``collection`` enables the derived Qdrant index; both
    are optional so persistence can be exercised without a vector store.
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

    async def create_memory(self, memory: MemoryInput) -> AgentMemory:
        _validate_scope(memory.scope, memory.project_id, memory.repository_id, memory.session_id)
        _validate_memory(memory)
        now = datetime.now(UTC)
        async with self._sessions.begin() as session:
            await _require_ownership(session, memory.project_id, memory.repository_id)
            row = AgentMemory(
                id=uuid.uuid7(),
                scope=memory.scope,
                project_id=memory.project_id,
                repository_id=memory.repository_id,
                session_id=memory.session_id,
                memory_type=memory.memory_type,
                title=memory.title,
                content=memory.content,
                importance=memory.importance,
                created_at=now,
                updated_at=now,
                expires_at=memory.expires_at,
            )
            session.add(row)
            try:
                await session.flush()
            except IntegrityError:
                raise MemoryPersistenceError() from None
        await self._sync_memory(row)
        return row

    async def get_memory(
        self,
        memory_id: uuid.UUID,
        *,
        scope: str,
        project_id: uuid.UUID | None = None,
        repository_id: uuid.UUID | None = None,
        session_id: str | None = None,
    ) -> AgentMemory:
        """Fetch one memory inside the caller's asserted context.

        The row must match ``scope`` and every supplied ownership column; a
        mismatch raises :class:`~code_memory.memory.errors.MemoryNotFoundError`,
        exactly as an unknown id does.
        """
        _validate_scope(scope, project_id, repository_id, session_id)
        now = datetime.now(UTC)
        async with self._sessions.begin() as session:
            row = await session.get(AgentMemory, memory_id)
            if (
                row is None
                or _expired(row, now)
                or not _context_matches(
                    row,
                    scope=scope,
                    project_id=project_id,
                    repository_id=repository_id,
                    session_id=session_id,
                )
            ):
                raise MemoryNotFoundError(memory_id)
            row.last_accessed_at = now
            return row

    async def list_memories(
        self,
        *,
        scope: str,
        project_id: uuid.UUID | None = None,
        repository_id: uuid.UUID | None = None,
        session_id: str | None = None,
        memory_type: str | None = None,
        limit: int = DEFAULT_PAGE_SIZE,
        offset: int = 0,
    ) -> list[AgentMemory]:
        """List memories inside one explicit scope, newest first, paginated."""
        _validate_scope(scope, project_id, repository_id, session_id)
        if memory_type is not None:
            _validate_memory_type(memory_type)
        _validate_pagination(limit, offset)
        now = datetime.now(UTC)
        statement = (
            select(AgentMemory)
            .where(AgentMemory.scope == scope)
            .where(or_(AgentMemory.expires_at.is_(None), AgentMemory.expires_at > now))
            .order_by(AgentMemory.created_at.desc(), AgentMemory.id)
        )
        if project_id is not None:
            statement = statement.where(AgentMemory.project_id == project_id)
        if repository_id is not None:
            statement = statement.where(AgentMemory.repository_id == repository_id)
        if session_id is not None:
            statement = statement.where(AgentMemory.session_id == session_id)
        if memory_type is not None:
            statement = statement.where(AgentMemory.memory_type == memory_type)
        async with self._sessions() as session:
            result = await session.execute(statement.limit(limit).offset(offset))
            return list(result.scalars())

    async def update_memory(
        self,
        memory_id: uuid.UUID,
        update: MemoryUpdate,
        *,
        scope: str,
        project_id: uuid.UUID | None = None,
        repository_id: uuid.UUID | None = None,
        session_id: str | None = None,
    ) -> AgentMemory:
        """Update mutable fields; identity and ownership never change.

        The memory must sit in the asserted context, so another project cannot
        rewrite it by id. Re-embedding happens only when ``content`` changed: the
        point embeds the memory content, so metadata edits do not invalidate the
        vector.
        """
        _validate_scope(scope, project_id, repository_id, session_id)
        if update.title is not None:
            _validate_title(update.title)
        if update.content is not None:
            _validate_content(update.content)
        if update.memory_type is not None:
            _validate_memory_type(update.memory_type)
        if update.importance is not None:
            _validate_importance(update.importance)
        if update.expires_at is not None:
            _validate_expires_at(update.expires_at)
        now = datetime.now(UTC)
        async with self._sessions.begin() as session:
            row = await _require_memory(
                session,
                memory_id,
                scope=scope,
                project_id=project_id,
                repository_id=repository_id,
                session_id=session_id,
            )
            content_changed = update.content is not None and update.content != row.content
            if update.title is not None:
                row.title = update.title
            if update.content is not None:
                row.content = update.content
            if update.memory_type is not None:
                row.memory_type = update.memory_type
            if update.importance is not None:
                row.importance = update.importance
            if update.clear_expires:
                row.expires_at = None
            elif update.expires_at is not None:
                row.expires_at = update.expires_at
            row.updated_at = now
            try:
                await session.flush()
            except IntegrityError:
                raise MemoryPersistenceError() from None
        if content_changed:
            await self._sync_memory(row)
        return row

    async def archive_memory(
        self,
        memory_id: uuid.UUID,
        *,
        scope: str,
        project_id: uuid.UUID | None = None,
        repository_id: uuid.UUID | None = None,
        session_id: str | None = None,
    ) -> AgentMemory:
        """Expire a memory now: it leaves retrieval and the vector index.

        The PostgreSQL row is kept so its history survives until the TTL sweep
        removes it; the derived Qdrant point is deleted immediately so semantic
        retrieval stops returning it (uuid-qdrant-contract.md §3 delete path).
        """
        _validate_scope(scope, project_id, repository_id, session_id)
        now = datetime.now(UTC)
        async with self._sessions.begin() as session:
            row = await _require_memory(
                session,
                memory_id,
                scope=scope,
                project_id=project_id,
                repository_id=repository_id,
                session_id=session_id,
            )
            row.expires_at = now
            row.updated_at = now
        await self._delete_points([memory_id])
        return row

    async def delete_memory(
        self,
        memory_id: uuid.UUID,
        *,
        scope: str,
        project_id: uuid.UUID | None = None,
        repository_id: uuid.UUID | None = None,
        session_id: str | None = None,
    ) -> None:
        """Remove the PostgreSQL row, then mirror the delete in Qdrant."""
        _validate_scope(scope, project_id, repository_id, session_id)
        async with self._sessions.begin() as session:
            row = await _require_memory(
                session,
                memory_id,
                scope=scope,
                project_id=project_id,
                repository_id=repository_id,
                session_id=session_id,
            )
            await session.delete(row)
        await self._delete_points([memory_id])

    async def sweep_expired(self, *, now: datetime | None = None) -> MemorySweepSummary:
        """Delete every memory whose ``expires_at`` has passed (TTL sweep)."""
        moment = now if now is not None else datetime.now(UTC)
        async with self._sessions.begin() as session:
            result = await session.execute(
                select(AgentMemory.id).where(
                    AgentMemory.expires_at.is_not(None),
                    AgentMemory.expires_at <= moment,
                )
            )
            ids = [row[0] for row in result.all()]
            if ids:
                await session.execute(delete(AgentMemory).where(AgentMemory.id.in_(ids)))
        points = await self._delete_points(ids)
        return MemorySweepSummary(expired=len(ids), points_deleted=points)

    async def _sync_memory(self, memory: AgentMemory) -> SyncSummary:
        sync = self._sync
        if sync is None or not self._collection:
            return SyncSummary(synced=0, skipped=0, failed=0)
        payload: dict[str, object] = {
            "scope": memory.scope,
            "content_hash": _content_hash(memory.content),
        }
        if memory.project_id is not None:
            payload["project_id"] = str(memory.project_id)
        if memory.repository_id is not None:
            payload["repository_id"] = str(memory.repository_id)
        record = VectorRecord(id=memory.id, text=memory.content, payload=payload)
        return await sync.sync_records(self._collection, [record])

    async def _delete_points(self, ids: Sequence[uuid.UUID]) -> int:
        sync = self._sync
        if sync is None or not self._collection or not ids:
            return 0
        summary = await sync.delete_records(self._collection, list(ids))
        return summary.deleted


def _expired(row: AgentMemory, now: datetime) -> bool:
    return row.expires_at is not None and row.expires_at <= now


def _context_matches(
    row: AgentMemory,
    *,
    scope: str,
    project_id: uuid.UUID | None,
    repository_id: uuid.UUID | None,
    session_id: str | None,
) -> bool:
    """Whether the row sits inside the caller's asserted context.

    The scope must match exactly, and every ownership column the caller supplied
    must match the row's. This is exact for all four scopes because
    ``ck_agent_memories_scope_ownership`` fixes which ownership columns a scope
    carries and :func:`_validate_scope` has already required the mandatory ones,
    so a ``global`` row can never answer a scoped context and a scoped row can
    never answer another project's. Session scope keeps project and repository
    optional, which is how a session memory narrows to one project.
    """
    if row.scope != scope:
        return False
    if project_id is not None and row.project_id != project_id:
        return False
    if repository_id is not None and row.repository_id != repository_id:
        return False
    return session_id is None or row.session_id == session_id


def _validate_scope(
    scope: str,
    project_id: uuid.UUID | None,
    repository_id: uuid.UUID | None,
    session_id: str | None,
) -> None:
    if scope not in VALID_SCOPES:
        raise InvalidMemoryScopeError(f"unknown scope: {scope}")
    if scope == "global":
        if project_id is not None or repository_id is not None or session_id is not None:
            raise InvalidMemoryScopeError("global scope carries no ownership columns")
    elif scope == "project":
        if project_id is None:
            raise InvalidMemoryScopeError("project scope requires project_id")
        if repository_id is not None or session_id is not None:
            raise InvalidMemoryScopeError("project scope carries no repository or session")
    elif scope == "repository":
        if project_id is None or repository_id is None:
            raise InvalidMemoryScopeError("repository scope requires project and repository")
        if session_id is not None:
            raise InvalidMemoryScopeError("repository scope carries no session")
    elif session_id is None:
        raise InvalidMemoryScopeError("session scope requires session_id")
    elif repository_id is not None and project_id is None:
        raise InvalidMemoryScopeError("repository_id requires project_id")


def _validate_memory(memory: MemoryInput) -> None:
    _validate_memory_type(memory.memory_type)
    _validate_title(memory.title)
    _validate_content(memory.content)
    _validate_importance(memory.importance)
    _validate_session_id(memory.session_id)
    _validate_expires_at(memory.expires_at)


def _validate_memory_type(memory_type: str) -> None:
    if memory_type not in VALID_MEMORY_TYPES:
        raise InvalidMemoryInputError(f"unknown memory_type: {memory_type}")


def _validate_title(title: str) -> None:
    if not isinstance(title, str) or not title.strip():
        raise InvalidMemoryInputError("title must be a non-empty string")
    if len(title) > MAX_TITLE_LENGTH:
        raise InvalidMemoryInputError("title has an invalid length")


def _validate_content(content: str) -> None:
    if not isinstance(content, str) or not content.strip():
        raise InvalidMemoryInputError("content must be a non-empty string")


def _validate_importance(importance: int) -> None:
    if isinstance(importance, bool) or not isinstance(importance, int):
        raise InvalidMemoryInputError("importance must be an integer")
    if not MIN_IMPORTANCE <= importance <= MAX_IMPORTANCE:
        raise InvalidMemoryInputError("importance must be between 0 and 100")


def _validate_session_id(session_id: str | None) -> None:
    if session_id is None:
        return
    if not isinstance(session_id, str) or not session_id:
        raise InvalidMemoryInputError("session_id must be a non-empty string")
    if len(session_id) > MAX_SESSION_ID_LENGTH:
        raise InvalidMemoryInputError("session_id has an invalid length")


def _validate_expires_at(expires_at: datetime | None) -> None:
    if expires_at is None:
        return
    if not isinstance(expires_at, datetime) or expires_at.tzinfo is None:
        raise InvalidMemoryInputError("expires_at must be a timezone-aware datetime")


def _validate_pagination(limit: int, offset: int) -> None:
    if isinstance(limit, bool) or not isinstance(limit, int):
        raise InvalidMemoryInputError("limit must be an integer")
    if not MIN_PAGE_SIZE <= limit <= MAX_PAGE_SIZE:
        raise InvalidMemoryInputError("limit is out of range")
    if isinstance(offset, bool) or not isinstance(offset, int):
        raise InvalidMemoryInputError("offset must be an integer")
    if offset < 0:
        raise InvalidMemoryInputError("offset must be non-negative")


async def _require_memory(
    session: AsyncSession,
    memory_id: uuid.UUID,
    *,
    scope: str,
    project_id: uuid.UUID | None,
    repository_id: uuid.UUID | None,
    session_id: str | None,
) -> AgentMemory:
    """Load one memory, or report it unknown outside the asserted context."""
    row = await session.get(AgentMemory, memory_id)
    if row is None or not _context_matches(
        row,
        scope=scope,
        project_id=project_id,
        repository_id=repository_id,
        session_id=session_id,
    ):
        raise MemoryNotFoundError(memory_id)
    return row


async def _require_ownership(
    session: AsyncSession,
    project_id: uuid.UUID | None,
    repository_id: uuid.UUID | None,
) -> None:
    """Resolve the stated ownership against the registry.

    Mirrors ``fk_agent_memories_repository_in_project`` so a repository that
    belongs to another project raises a structured error instead of an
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


def _content_hash(content: str) -> str:
    return hashlib.sha256(content.encode("utf-8")).hexdigest()
