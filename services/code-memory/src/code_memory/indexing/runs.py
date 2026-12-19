import re
import uuid
from collections.abc import Callable
from datetime import UTC, datetime
from typing import NoReturn

from sqlalchemy import func, select
from sqlalchemy.exc import IntegrityError
from sqlalchemy.ext.asyncio import AsyncEngine, AsyncSession, async_sessionmaker

from code_memory.db_models.registry import (
    COMMIT_SHA_PATTERN,
    IndexingRun,
    Repository,
    RepositoryBranch,
)
from code_memory.indexing.errors import (
    ActiveRunExistsError,
    IndexingError,
    InvalidRunInputError,
    InvalidRunTransitionError,
    RunNotFoundError,
)
from code_memory.registry.errors import BranchNotFoundError, RepositoryNotFoundError

_SHA_RE = re.compile(COMMIT_SHA_PATTERN)

TERMINAL_RUN_STATUSES = frozenset({"succeeded", "failed", "cancelled"})

_ALLOWED_TRANSITIONS: dict[str, frozenset[str]] = {
    "pending": frozenset({"running", "failed", "cancelled"}),
    "running": frozenset({"succeeded", "failed", "cancelled"}),
    "succeeded": frozenset(),
    "failed": frozenset(),
    "cancelled": frozenset(),
}


class IndexingRunService:
    """Lifecycle service for indexing runs (data-model.md §4).

    Every operation is scoped by ``(project_id, repository_id)``: a run is only
    visible and transitionable through the project that owns its repository.
    Branch ownership is enforced by the composite FK
    ``fk_indexing_runs_repository_branch`` and re-checked here so a raw FK
    violation never escapes as an exception. At most one active run per
    branch is enforced by ``uq_indexing_runs_active``; a violation resolves to
    a structured ``ActiveRunExistsError``.
    """

    def __init__(self, engine: AsyncEngine) -> None:
        self._sessions = async_sessionmaker(engine, expire_on_commit=False)

    async def create_run(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        branch_id: uuid.UUID,
        commit_sha: str,
    ) -> IndexingRun:
        if not isinstance(commit_sha, str) or not _SHA_RE.fullmatch(commit_sha):
            raise InvalidRunInputError("commit_sha must be a 40-character hex digest")
        try:
            async with self._sessions.begin() as session:
                await self._require_repository(session, project_id, repository_id)
                branch = await session.get(RepositoryBranch, branch_id)
                if branch is None or branch.repository_id != repository_id:
                    raise BranchNotFoundError(branch_id)
                run = IndexingRun(
                    id=uuid.uuid7(),
                    repository_id=repository_id,
                    branch_id=branch_id,
                    commit_sha=commit_sha,
                    status="pending",
                )
                session.add(run)
                await session.flush()
                return run
        except IntegrityError:
            await self._resolve_create_conflict(repository_id, branch_id)

    async def start_run(
        self, project_id: uuid.UUID, repository_id: uuid.UUID, run_id: uuid.UUID
    ) -> IndexingRun:
        return await self._transition(project_id, repository_id, run_id, "running")

    async def succeed_run(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        run_id: uuid.UUID,
        *,
        files_total: int | None = None,
        files_indexed: int | None = None,
        chunks_total: int | None = None,
    ) -> IndexingRun:
        return await self._transition(
            project_id,
            repository_id,
            run_id,
            "succeeded",
            apply=lambda run: self._apply_counters(run, files_total, files_indexed, chunks_total),
        )

    async def fail_run(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        run_id: uuid.UUID,
        *,
        error_message: str | None = None,
    ) -> IndexingRun:
        return await self._transition(
            project_id,
            repository_id,
            run_id,
            "failed",
            apply=lambda run: setattr(run, "error_message", error_message),
        )

    async def cancel_run(
        self, project_id: uuid.UUID, repository_id: uuid.UUID, run_id: uuid.UUID
    ) -> IndexingRun:
        return await self._transition(project_id, repository_id, run_id, "cancelled")

    async def get_run(
        self, project_id: uuid.UUID, repository_id: uuid.UUID, run_id: uuid.UUID
    ) -> IndexingRun:
        async with self._sessions() as session:
            return await self._require_run(session, project_id, repository_id, run_id)

    async def list_runs(self, project_id: uuid.UUID, repository_id: uuid.UUID) -> list[IndexingRun]:
        async with self._sessions() as session:
            await self._require_repository(session, project_id, repository_id)
            result = await session.execute(
                select(IndexingRun)
                .where(IndexingRun.repository_id == repository_id)
                .order_by(IndexingRun.created_at.desc(), IndexingRun.id)
            )
            return list(result.scalars())

    async def _transition(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        run_id: uuid.UUID,
        target_status: str,
        *,
        apply: Callable[[IndexingRun], None] | None = None,
    ) -> IndexingRun:
        async with self._sessions.begin() as session:
            run = await self._require_run(session, project_id, repository_id, run_id)
            if target_status not in _ALLOWED_TRANSITIONS[run.status]:
                raise InvalidRunTransitionError(run.status, target_status)
            now = datetime.now(UTC)
            run.status = target_status
            run.updated_at = func.now()
            if target_status == "running":
                run.started_at = now
            if target_status in TERMINAL_RUN_STATUSES:
                run.finished_at = now
            if apply is not None:
                apply(run)
            return run

    async def _resolve_create_conflict(
        self, repository_id: uuid.UUID, branch_id: uuid.UUID
    ) -> NoReturn:
        async with self._sessions() as session:
            active = (
                (
                    await session.execute(
                        select(IndexingRun).where(
                            IndexingRun.repository_id == repository_id,
                            IndexingRun.branch_id == branch_id,
                            IndexingRun.status.in_(("pending", "running")),
                        )
                    )
                )
                .scalars()
                .first()
            )
        if active is not None:
            raise ActiveRunExistsError(repository_id, branch_id) from None
        raise IndexingError("indexing run insert violated a constraint") from None

    @staticmethod
    def _apply_counters(
        run: IndexingRun,
        files_total: int | None,
        files_indexed: int | None,
        chunks_total: int | None,
    ) -> None:
        for name, value in (
            ("files_total", files_total),
            ("files_indexed", files_indexed),
            ("chunks_total", chunks_total),
        ):
            if value is None:
                continue
            if not isinstance(value, int) or value < 0:
                raise InvalidRunInputError(f"{name} must be a non-negative integer")
            setattr(run, name, value)

    async def _require_repository(
        self, session: AsyncSession, project_id: uuid.UUID, repository_id: uuid.UUID
    ) -> Repository:
        repository = await session.get(Repository, repository_id)
        if repository is None or repository.project_id != project_id:
            raise RepositoryNotFoundError(repository_id)
        return repository

    async def _require_run(
        self,
        session: AsyncSession,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        run_id: uuid.UUID,
    ) -> IndexingRun:
        await self._require_repository(session, project_id, repository_id)
        run = await session.get(IndexingRun, run_id)
        if run is None or run.repository_id != repository_id:
            raise RunNotFoundError(run_id)
        return run
