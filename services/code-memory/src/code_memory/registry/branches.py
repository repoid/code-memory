import re
import uuid

from sqlalchemy import func, select, update
from sqlalchemy.exc import IntegrityError
from sqlalchemy.ext.asyncio import AsyncEngine, AsyncSession, async_sessionmaker

from code_memory.db_models.registry import COMMIT_SHA_PATTERN, Repository, RepositoryBranch
from code_memory.registry.errors import (
    BranchAlreadyExistsError,
    BranchDefaultConflictError,
    BranchNotFoundError,
    InvalidRegistryInputError,
    RegistryError,
    RepositoryNotFoundError,
)

_SHA_RE = re.compile(COMMIT_SHA_PATTERN)
MAX_BRANCH_NAME_LENGTH = 255


class BranchRegistryService:
    def __init__(self, engine: AsyncEngine) -> None:
        self._sessions = async_sessionmaker(engine, expire_on_commit=False)

    async def create_branch(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        *,
        branch_name: str,
        head_commit_sha: str,
        is_default: bool = False,
    ) -> RepositoryBranch:
        if not isinstance(branch_name, str) or not branch_name.strip():
            raise InvalidRegistryInputError("branch_name must be a non-empty string")
        if len(branch_name) > MAX_BRANCH_NAME_LENGTH:
            raise InvalidRegistryInputError("branch_name has an invalid length")
        if not isinstance(head_commit_sha, str) or not _SHA_RE.match(head_commit_sha):
            raise InvalidRegistryInputError("head_commit_sha must be a 40-character hex digest")
        try:
            async with self._sessions.begin() as session:
                await self._require_repository(session, project_id, repository_id)
                branch = RepositoryBranch(
                    id=uuid.uuid7(),
                    repository_id=repository_id,
                    branch_name=branch_name,
                    head_commit_sha=head_commit_sha,
                    is_default=is_default,
                )
                session.add(branch)
                await session.flush()
                return branch
        except IntegrityError:
            return await self._resolve_branch_conflict(repository_id, branch_name, is_default)

    async def update_head_commit(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        branch_id: uuid.UUID,
        *,
        head_commit_sha: str,
    ) -> RepositoryBranch:
        if not isinstance(head_commit_sha, str) or not _SHA_RE.match(head_commit_sha):
            raise InvalidRegistryInputError("head_commit_sha must be a 40-character hex digest")
        async with self._sessions.begin() as session:
            branch = await self._require_branch(session, project_id, repository_id, branch_id)
            if branch.head_commit_sha != head_commit_sha:
                branch.head_commit_sha = head_commit_sha
                branch.updated_at = func.now()
            return branch

    async def set_default_branch(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        branch_id: uuid.UUID,
    ) -> RepositoryBranch:
        async with self._sessions.begin() as session:
            branch = await self._require_branch(session, project_id, repository_id, branch_id)
            await session.execute(
                update(RepositoryBranch)
                .where(
                    RepositoryBranch.repository_id == repository_id,
                    RepositoryBranch.is_default.is_(True),
                )
                .values(is_default=False, updated_at=func.now())
            )
            branch.is_default = True
            branch.updated_at = func.now()
            return branch

    async def list_branches(
        self, project_id: uuid.UUID, repository_id: uuid.UUID
    ) -> list[RepositoryBranch]:
        async with self._sessions() as session:
            await self._require_repository(session, project_id, repository_id)
            result = await session.execute(
                select(RepositoryBranch)
                .where(RepositoryBranch.repository_id == repository_id)
                .order_by(RepositoryBranch.branch_name)
            )
            return list(result.scalars())

    async def get_branch(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        branch_id: uuid.UUID,
    ) -> RepositoryBranch:
        async with self._sessions() as session:
            return await self._require_branch(session, project_id, repository_id, branch_id)

    async def _resolve_branch_conflict(
        self, repository_id: uuid.UUID, branch_name: str, is_default: bool
    ) -> RepositoryBranch:
        async with self._sessions() as session:
            existing = (
                await session.execute(
                    select(RepositoryBranch).where(
                        RepositoryBranch.repository_id == repository_id,
                        RepositoryBranch.branch_name == branch_name,
                    )
                )
            ).scalar_one_or_none()
            if existing is not None:
                raise BranchAlreadyExistsError(branch_name)
            if is_default:
                current_default = (
                    await session.execute(
                        select(RepositoryBranch).where(
                            RepositoryBranch.repository_id == repository_id,
                            RepositoryBranch.is_default.is_(True),
                        )
                    )
                ).scalar_one_or_none()
                if current_default is not None:
                    raise BranchDefaultConflictError()
        raise RegistryError("branch registration failed")

    async def _require_repository(
        self, session: AsyncSession, project_id: uuid.UUID, repository_id: uuid.UUID
    ) -> None:
        repository = await session.get(Repository, repository_id)
        if repository is None or repository.project_id != project_id:
            raise RepositoryNotFoundError(repository_id)

    async def _require_branch(
        self,
        session: AsyncSession,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        branch_id: uuid.UUID,
    ) -> RepositoryBranch:
        result = await session.execute(
            select(RepositoryBranch)
            .join(Repository, RepositoryBranch.repository_id == Repository.id)
            .where(
                RepositoryBranch.id == branch_id,
                RepositoryBranch.repository_id == repository_id,
                Repository.project_id == project_id,
            )
        )
        branch = result.scalar_one_or_none()
        if branch is None:
            raise BranchNotFoundError(branch_id)
        return branch
