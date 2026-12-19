"""Caller-asserted scope and ownership context for documentation records.

Sources carry their scope and ownership directly; chunks inherit them through
``source_id``. Both services resolve the same lattice (ownership-and-isolation.md),
so the rules live here once and cannot drift apart between them.

The caller's context is an assertion, not authentication (OQ-1): the service
trusts the scope the caller states and enforces the lattice around it.
"""

import uuid

from sqlalchemy.ext.asyncio import AsyncSession

from code_memory.db_models.documentation import DocumentationSource
from code_memory.documentation.errors import (
    DocumentationSourceNotFoundError,
    InvalidSourceInputError,
)

VALID_SCOPES = frozenset({"global", "project", "repository"})


def validate_scope(
    scope: str, project_id: uuid.UUID | None, repository_id: uuid.UUID | None
) -> None:
    """Reject a context whose ownership columns disagree with its scope.

    Mirrors ``ck_documentation_sources_scope_ownership`` and
    ``ck_documentation_sources_repo_implies_project`` so a caller mistake
    surfaces as a structured error instead of a raw database exception.
    """
    if scope not in VALID_SCOPES:
        raise InvalidSourceInputError(f"unknown scope: {scope}")
    if scope == "global":
        if project_id is not None or repository_id is not None:
            raise InvalidSourceInputError("global scope carries no ownership columns")
    elif scope == "project":
        if project_id is None:
            raise InvalidSourceInputError("project scope requires project_id")
        if repository_id is not None:
            raise InvalidSourceInputError("project scope carries no repository")
    elif project_id is None or repository_id is None:
        raise InvalidSourceInputError("repository scope requires project and repository")


def context_matches(
    row: DocumentationSource,
    *,
    scope: str,
    project_id: uuid.UUID | None,
    repository_id: uuid.UUID | None,
) -> bool:
    """Whether the source sits inside the caller's asserted context.

    The scope must match exactly and every supplied ownership column must match
    the row's. Because ``validate_scope`` has already required the mandatory
    columns for the scope, a global source can never answer a scoped context and
    a project source can never answer another project's.
    """
    if row.scope != scope:
        return False
    if project_id is not None and row.project_id != project_id:
        return False
    return repository_id is None or row.repository_id == repository_id


async def require_source(
    session: AsyncSession,
    source_id: uuid.UUID,
    *,
    scope: str,
    project_id: uuid.UUID | None,
    repository_id: uuid.UUID | None,
) -> DocumentationSource:
    """Load one source, or report it unknown outside the asserted context."""
    row = await session.get(DocumentationSource, source_id)
    if row is None or not context_matches(
        row, scope=scope, project_id=project_id, repository_id=repository_id
    ):
        raise DocumentationSourceNotFoundError(source_id)
    return row
