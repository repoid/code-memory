import re
import uuid

from sqlalchemy import func, select
from sqlalchemy.exc import IntegrityError
from sqlalchemy.ext.asyncio import AsyncEngine, AsyncSession, async_sessionmaker

from code_memory.db_models.registry import SLUG_PATTERN, Project
from code_memory.registry.errors import (
    InvalidRegistryInputError,
    ProjectNotFoundError,
    ProjectSlugConflictError,
)

_SLUG_RE = re.compile(SLUG_PATTERN)
MAX_SLUG_LENGTH = 64
MAX_DISPLAY_NAME_LENGTH = 200


class ProjectRegistryService:
    def __init__(self, engine: AsyncEngine) -> None:
        self._sessions = async_sessionmaker(engine, expire_on_commit=False)

    async def create_project(
        self,
        *,
        slug: str,
        display_name: str,
        description: str | None = None,
    ) -> Project:
        self._validate_project_fields(slug, display_name)
        try:
            async with self._sessions.begin() as session:
                project = Project(
                    id=uuid.uuid7(),
                    slug=slug,
                    display_name=display_name,
                    description=description,
                )
                session.add(project)
                await session.flush()
                return project
        except IntegrityError:
            raise ProjectSlugConflictError(slug) from None

    async def list_projects(self) -> list[Project]:
        async with self._sessions() as session:
            result = await session.execute(select(Project).order_by(Project.slug))
            return list(result.scalars())

    async def get_project(self, project_id: uuid.UUID) -> Project:
        async with self._sessions() as session:
            return await self._require_project(session, project_id)

    async def update_project(
        self,
        project_id: uuid.UUID,
        *,
        display_name: str,
        description: str | None = None,
    ) -> Project:
        if not display_name or len(display_name) > MAX_DISPLAY_NAME_LENGTH:
            raise InvalidRegistryInputError("display_name has an invalid length")
        async with self._sessions.begin() as session:
            project = await self._require_project(session, project_id)
            project.display_name = display_name
            project.description = description
            project.updated_at = func.now()
            return project

    async def _require_project(self, session: AsyncSession, project_id: uuid.UUID) -> Project:
        project = await session.get(Project, project_id)
        if project is None:
            raise ProjectNotFoundError(project_id)
        return project

    @staticmethod
    def _validate_project_fields(slug: str, display_name: str) -> None:
        if not isinstance(slug, str) or not _SLUG_RE.match(slug) or len(slug) > MAX_SLUG_LENGTH:
            raise InvalidRegistryInputError("slug does not match the required pattern")
        if not display_name or len(display_name) > MAX_DISPLAY_NAME_LENGTH:
            raise InvalidRegistryInputError("display_name has an invalid length")
