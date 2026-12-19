import uuid

from sqlalchemy import func, select
from sqlalchemy.exc import IntegrityError
from sqlalchemy.ext.asyncio import AsyncEngine, AsyncSession, async_sessionmaker

from code_memory.db_models.registry import Project, Repository
from code_memory.registry.errors import (
    InvalidRegistryInputError,
    LocalOnlyRegistrationError,
    ProjectNotFoundError,
    RegistryError,
    RepositoryIdentityConflict,
    RepositoryNotFoundError,
)
from code_memory.registry.identity import (
    MAX_REMOTE_URL_LENGTH,
    normalize_canonical_key,
    validate_local_path,
)

MAX_NAME_LENGTH = 200
DEFAULT_WORKSPACE_ROOT = "/repos"


class RepositoryRegistryService:
    """Registry services for repositories, implementing the remote-backed
    duplicate-registration contract of data-model.md §2.

    The database unique constraint ``uq_repositories_canonical_key`` is the
    authoritative guard; on a uniqueness violation the transaction is rolled
    back, the existing canonical identity is re-resolved internally, and the
    same-project (idempotent) or different-project (structured conflict)
    outcome is applied. Raw database exceptions never escape this API.
    """

    def __init__(
        self, engine: AsyncEngine, *, workspace_root: str = DEFAULT_WORKSPACE_ROOT
    ) -> None:
        self._sessions = async_sessionmaker(engine, expire_on_commit=False)
        self._workspace_root = workspace_root

    async def register_repository(
        self,
        project_id: uuid.UUID,
        remote_url: str | None,
        *,
        name: str | None = None,
        description: str | None = None,
        local_path: str | None = None,
    ) -> Repository:
        if remote_url is None:
            raise LocalOnlyRegistrationError(
                "local-only repository registration is not approved (OQ-9 pending); "
                "a remote_url is required"
            )
        if not isinstance(remote_url, str) or len(remote_url) > MAX_REMOTE_URL_LENGTH:
            raise InvalidRegistryInputError("remote_url has an invalid length")
        canonical_key = normalize_canonical_key(remote_url)
        checked_local_path = validate_local_path(local_path, self._workspace_root)
        resolved_name = name if name is not None else canonical_key.rsplit("/", 1)[-1]
        if not resolved_name or len(resolved_name) > MAX_NAME_LENGTH:
            raise InvalidRegistryInputError("name has an invalid length")

        try:
            async with self._sessions.begin() as session:
                await self._require_project(session, project_id)
                repository = Repository(
                    id=uuid.uuid7(),
                    project_id=project_id,
                    canonical_key=canonical_key,
                    remote_url=remote_url,
                    name=resolved_name,
                    description=description,
                    local_path=checked_local_path,
                )
                session.add(repository)
                await session.flush()
                return repository
        except IntegrityError:
            return await self._resolve_duplicate(project_id, canonical_key)

    async def relocate_repository(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        local_path: str,
    ) -> Repository:
        checked_local_path = validate_local_path(local_path, self._workspace_root)
        if checked_local_path is None:
            raise InvalidRegistryInputError("relocation requires an explicit local_path")
        async with self._sessions.begin() as session:
            repository = await self._require_repository(session, project_id, repository_id)
            repository.local_path = checked_local_path
            repository.updated_at = func.now()
            return repository

    async def update_repository(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        *,
        name: str,
        description: str | None = None,
    ) -> Repository:
        if not name or len(name) > MAX_NAME_LENGTH:
            raise InvalidRegistryInputError("name has an invalid length")
        async with self._sessions.begin() as session:
            repository = await self._require_repository(session, project_id, repository_id)
            repository.name = name
            repository.description = description
            repository.updated_at = func.now()
            return repository

    async def list_repositories(self, project_id: uuid.UUID) -> list[Repository]:
        async with self._sessions() as session:
            await self._require_project(session, project_id)
            result = await session.execute(
                select(Repository)
                .where(Repository.project_id == project_id)
                .order_by(Repository.name)
            )
            return list(result.scalars())

    async def get_repository(self, project_id: uuid.UUID, repository_id: uuid.UUID) -> Repository:
        async with self._sessions() as session:
            return await self._require_repository(session, project_id, repository_id)

    async def _resolve_duplicate(self, project_id: uuid.UUID, canonical_key: str) -> Repository:
        async with self._sessions() as session:
            existing = (
                await session.execute(
                    select(Repository).where(Repository.canonical_key == canonical_key)
                )
            ).scalar_one_or_none()
        if existing is None:
            raise RegistryError("repository registration failed")
        if existing.project_id == project_id:
            return existing
        raise RepositoryIdentityConflict(canonical_key)

    async def _require_project(self, session: AsyncSession, project_id: uuid.UUID) -> Project:
        project = await session.get(Project, project_id)
        if project is None:
            raise ProjectNotFoundError(project_id)
        return project

    async def _require_repository(
        self, session: AsyncSession, project_id: uuid.UUID, repository_id: uuid.UUID
    ) -> Repository:
        repository = await session.get(Repository, repository_id)
        if repository is None or repository.project_id != project_id:
            raise RepositoryNotFoundError(repository_id)
        return repository
