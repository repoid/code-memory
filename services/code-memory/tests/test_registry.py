import asyncio
import uuid
from collections.abc import Awaitable, Callable

import pytest
import sqlalchemy as sa
from sqlalchemy.ext.asyncio import AsyncEngine

from code_memory.db_models.registry import Project, Repository
from code_memory.registry import (
    BranchAlreadyExistsError,
    BranchDefaultConflictError,
    BranchNotFoundError,
    BranchRegistryService,
    InvalidCanonicalKeyError,
    InvalidLocalPathError,
    InvalidRegistryInputError,
    LocalOnlyRegistrationError,
    ProjectNotFoundError,
    ProjectRegistryService,
    ProjectSlugConflictError,
    RepositoryIdentityConflict,
    RepositoryNotFoundError,
    RepositoryRegistryService,
    normalize_canonical_key,
    validate_local_path,
)

SHA_A = "a" * 40
SHA_B = "b" * 40

URL_MAIN = "https://github.com/repoid/code-memory.git"
KEY_MAIN = "github.com/repoid/code-memory"

Counter = Callable[[str], Awaitable[int]]


async def _count(engine: AsyncEngine, table: str) -> int:
    async with engine.connect() as conn:
        result = await conn.execute(sa.text(f"SELECT count(*) FROM {table}"))
        return result.scalar_one()


async def _create_project(service: ProjectRegistryService, slug: str) -> Project:
    return await service.create_project(slug=slug, display_name=slug.replace("-", " ").title())


@pytest.fixture
async def project_service(db_engine: AsyncEngine) -> ProjectRegistryService:
    return ProjectRegistryService(db_engine)


@pytest.fixture
async def repo_service(db_engine: AsyncEngine) -> RepositoryRegistryService:
    return RepositoryRegistryService(db_engine)


@pytest.fixture
async def branch_service(db_engine: AsyncEngine) -> BranchRegistryService:
    return BranchRegistryService(db_engine)


@pytest.fixture
def counter(db_engine: AsyncEngine) -> Counter:
    async def _count_table(table: str) -> int:
        return await _count(db_engine, table)

    return _count_table


# ---------------------------------------------------------------------------
# Unit tests: canonical_key normalization (ADR-004)
# ---------------------------------------------------------------------------


@pytest.mark.parametrize(
    ("remote_url", "expected"),
    [
        ("https://github.com/repoid/code-memory.git", KEY_MAIN),
        ("https://github.com/repoid/code-memory", KEY_MAIN),
        ("https://GITHUB.com/repoid/code-memory.git", KEY_MAIN),
        ("http://github.com/repoid/code-memory.git", KEY_MAIN),
        ("git@github.com:repoid/code-memory.git", KEY_MAIN),
        ("ssh://git@github.com/repoid/code-memory.git", KEY_MAIN),
        ("git://github.com/repoid/code-memory.git", KEY_MAIN),
        ("github.com/repoid/code-memory", KEY_MAIN),
        ("https://github.com/repoid/code-memory/", KEY_MAIN),
        ("https://git.example.invalid/org/repo.git", "git.example.invalid/org/repo"),
    ],
)
def test_normalize_canonical_key_accepts(remote_url: str, expected: str) -> None:
    assert normalize_canonical_key(remote_url) == expected


@pytest.mark.parametrize(
    "remote_url",
    [
        "",
        "   ",
        "https://user:token@github.com/repoid/code-memory.git",
        "https://ghp_secret_token@github.com/repoid/code-memory.git",
        "https://github.com/repoid/code-memory?token=secret",
        "https://github.com/repoid/code-memory#frag",
        "https://github.com",
        "https://github.com/",
        "https://github.com/repoid",
        "https://github.com/repoid/sub/code-memory",
        "https://github.com//code-memory",
        "ftp://github.com/repoid/code-memory",
        "https://github.com/rep oid/code-memory",
        "local:abc",
        "https://github.com/" + "o" * 600,
    ],
)
def test_normalize_canonical_key_rejects(remote_url: str) -> None:
    with pytest.raises(InvalidCanonicalKeyError):
        normalize_canonical_key(remote_url)


def test_normalize_canonical_key_error_never_echoes_url() -> None:
    secret_url = "https://user:ghp_secret_token@github.com/repoid/code-memory.git"
    with pytest.raises(InvalidCanonicalKeyError) as excinfo:
        normalize_canonical_key(secret_url)
    message = str(excinfo.value)
    assert "ghp_secret_token" not in message
    assert secret_url not in message


# ---------------------------------------------------------------------------
# Unit tests: local_path validation
# ---------------------------------------------------------------------------


def test_validate_local_path_allows_workspace_paths() -> None:
    assert validate_local_path("/repos/code-memory", "/repos") == "/repos/code-memory"
    assert validate_local_path("/repos", "/repos") == "/repos"
    assert validate_local_path("/repos/a/../b", "/repos") == "/repos/b"
    assert validate_local_path(None, "/repos") is None


@pytest.mark.parametrize(
    "local_path",
    [
        "",
        "repos/code-memory",
        "/etc/passwd",
        "/repos/../etc/passwd",
        "/reposx/code-memory",
        "/repos-old/code-memory",
    ],
)
def test_validate_local_path_rejects_outside_workspace(local_path: str) -> None:
    with pytest.raises(InvalidLocalPathError):
        validate_local_path(local_path, "/repos")


# ---------------------------------------------------------------------------
# Projects
# ---------------------------------------------------------------------------


async def test_project_create_get_list_roundtrip(project_service: ProjectRegistryService) -> None:
    created = await project_service.create_project(
        slug="platform", display_name="Platform", description="core services"
    )
    assert isinstance(created.id, uuid.UUID)
    fetched = await project_service.get_project(created.id)
    assert fetched.slug == "platform"
    assert fetched.description == "core services"
    listed = await project_service.list_projects()
    assert [project.slug for project in listed] == ["platform"]


async def test_project_duplicate_slug_rejected(
    project_service: ProjectRegistryService, counter: Counter
) -> None:
    await project_service.create_project(slug="platform", display_name="Platform")
    with pytest.raises(ProjectSlugConflictError):
        await project_service.create_project(slug="platform", display_name="Other")
    assert await counter("projects") == 1


async def test_project_invalid_slug_rejected(project_service: ProjectRegistryService) -> None:
    for slug in ("Bad_Slug", "-leading", "trailing-", "a" * 65, ""):
        with pytest.raises(InvalidRegistryInputError):
            await project_service.create_project(slug=slug, display_name="X")


async def test_project_update_keeps_slug_and_id(project_service: ProjectRegistryService) -> None:
    created = await project_service.create_project(slug="platform", display_name="Platform")
    updated = await project_service.update_project(
        created.id, display_name="Platform v2", description="updated"
    )
    assert updated.id == created.id
    assert updated.slug == "platform"
    assert updated.display_name == "Platform v2"
    assert updated.description == "updated"


async def test_get_unknown_project_raises(project_service: ProjectRegistryService) -> None:
    with pytest.raises(ProjectNotFoundError):
        await project_service.get_project(uuid.uuid4())


# ---------------------------------------------------------------------------
# Repositories: duplicate-registration contract (data-model.md §2)
# ---------------------------------------------------------------------------


async def test_register_repository_creates_row(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    counter: Counter,
) -> None:
    project = await _create_project(project_service, "platform")
    repository = await repo_service.register_repository(
        project.id, URL_MAIN, local_path="/repos/code-memory", description="the repo"
    )
    assert isinstance(repository.id, uuid.UUID)
    assert repository.canonical_key == KEY_MAIN
    assert repository.name == "code-memory"
    assert repository.remote_url == URL_MAIN
    assert repository.local_path == "/repos/code-memory"
    assert await counter("repositories") == 1


async def test_same_project_duplicate_returns_existing_unchanged(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    counter: Counter,
) -> None:
    project = await _create_project(project_service, "platform")
    first = await repo_service.register_repository(
        project.id, URL_MAIN, name="original", description="kept", local_path="/repos/first"
    )
    second = await repo_service.register_repository(
        project.id, URL_MAIN, name="changed", description="dropped", local_path="/repos/second"
    )
    assert second.id == first.id
    stored = await repo_service.get_repository(project.id, first.id)
    assert stored.name == "original"
    assert stored.description == "kept"
    assert stored.local_path == "/repos/first"
    assert stored.canonical_key == KEY_MAIN
    assert await counter("repositories") == 1


async def test_different_project_duplicate_returns_structured_conflict(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    counter: Counter,
) -> None:
    owner = await _create_project(project_service, "owner-project")
    attacker = await _create_project(project_service, "attacker-project")
    existing = await repo_service.register_repository(
        owner.id, URL_MAIN, name="secret-repo", description="owner metadata", local_path="/repos/x"
    )
    with pytest.raises(RepositoryIdentityConflict) as excinfo:
        await repo_service.register_repository(attacker.id, URL_MAIN, local_path="/repos/y")

    conflict = excinfo.value
    assert conflict.code == "repository_identity_conflict"
    assert conflict.canonical_key == KEY_MAIN
    message = str(conflict)
    assert owner.slug not in message
    assert str(owner.id) not in message
    assert str(existing.id) not in message
    assert "secret-repo" not in message
    assert "owner metadata" not in message

    stored = await repo_service.get_repository(owner.id, existing.id)
    assert stored.project_id == owner.id
    assert stored.local_path == "/repos/x"
    assert await counter("repositories") == 1


async def test_register_unknown_project_raises_and_creates_nothing(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    counter: Counter,
) -> None:
    with pytest.raises(ProjectNotFoundError):
        await repo_service.register_repository(uuid.uuid4(), URL_MAIN)
    assert await counter("repositories") == 0


async def test_register_local_only_is_rejected_pending_oq9(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    counter: Counter,
) -> None:
    project = await _create_project(project_service, "platform")
    with pytest.raises(LocalOnlyRegistrationError):
        await repo_service.register_repository(project.id, None)
    assert await counter("repositories") == 0


async def test_register_invalid_url_rejected_without_row(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    counter: Counter,
) -> None:
    project = await _create_project(project_service, "platform")
    with pytest.raises(InvalidCanonicalKeyError):
        await repo_service.register_repository(project.id, "https://u:tok@github.com/o/r")
    assert await counter("repositories") == 0


async def test_register_local_path_outside_workspace_rejected(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    counter: Counter,
) -> None:
    project = await _create_project(project_service, "platform")
    with pytest.raises(InvalidLocalPathError):
        await repo_service.register_repository(project.id, URL_MAIN, local_path="/etc/passwd")
    assert await counter("repositories") == 0


async def test_concurrent_same_project_registration_is_idempotent(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    counter: Counter,
) -> None:
    project = await _create_project(project_service, "platform")
    results = await asyncio.gather(
        repo_service.register_repository(project.id, URL_MAIN),
        repo_service.register_repository(project.id, URL_MAIN),
    )
    assert all(isinstance(result, Repository) for result in results)
    assert results[0].id == results[1].id
    assert await counter("repositories") == 1


async def test_concurrent_cross_project_registration_yields_one_conflict(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    counter: Counter,
) -> None:
    first_project = await _create_project(project_service, "project-one")
    second_project = await _create_project(project_service, "project-two")
    results = await asyncio.gather(
        repo_service.register_repository(first_project.id, URL_MAIN),
        repo_service.register_repository(second_project.id, URL_MAIN),
        return_exceptions=True,
    )
    successes = [result for result in results if isinstance(result, Repository)]
    conflicts = [result for result in results if isinstance(result, RepositoryIdentityConflict)]
    assert len(successes) == 1
    assert len(conflicts) == 1
    assert conflicts[0].canonical_key == KEY_MAIN
    assert await counter("repositories") == 1


async def test_relocation_updates_only_local_path(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    counter: Counter,
) -> None:
    project = await _create_project(project_service, "platform")
    repository = await repo_service.register_repository(project.id, URL_MAIN)
    relocated = await repo_service.relocate_repository(project.id, repository.id, "/repos/moved")
    assert relocated.id == repository.id
    assert relocated.canonical_key == KEY_MAIN
    assert relocated.local_path == "/repos/moved"
    stored = await repo_service.get_repository(project.id, repository.id)
    assert stored.local_path == "/repos/moved"


async def test_relocation_outside_workspace_rejected_and_unchanged(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    counter: Counter,
) -> None:
    project = await _create_project(project_service, "platform")
    repository = await repo_service.register_repository(project.id, URL_MAIN)
    with pytest.raises(InvalidLocalPathError):
        await repo_service.relocate_repository(project.id, repository.id, "/tmp/elsewhere")
    stored = await repo_service.get_repository(project.id, repository.id)
    assert stored.local_path is None


async def test_update_repository_metadata_preserves_identity(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    counter: Counter,
) -> None:
    project = await _create_project(project_service, "platform")
    repository = await repo_service.register_repository(project.id, URL_MAIN)
    updated = await repo_service.update_repository(
        project.id, repository.id, name="renamed", description="new description"
    )
    assert updated.id == repository.id
    assert updated.canonical_key == KEY_MAIN
    assert updated.name == "renamed"
    assert updated.description == "new description"


async def test_cross_project_repository_access_is_rejected(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    counter: Counter,
) -> None:
    owner = await _create_project(project_service, "owner-project")
    other = await _create_project(project_service, "other-project")
    repository = await repo_service.register_repository(owner.id, URL_MAIN)

    with pytest.raises(RepositoryNotFoundError):
        await repo_service.get_repository(other.id, repository.id)
    with pytest.raises(RepositoryNotFoundError):
        await repo_service.update_repository(other.id, repository.id, name="hijack")
    with pytest.raises(RepositoryNotFoundError):
        await repo_service.relocate_repository(other.id, repository.id, "/repos/hijack")
    listed = await repo_service.list_repositories(other.id)
    assert listed == []
    assert await counter("repositories") == 1


# ---------------------------------------------------------------------------
# Branches
# ---------------------------------------------------------------------------


async def test_branch_create_list_get(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    branch_service: BranchRegistryService,
) -> None:
    project = await _create_project(project_service, "platform")
    repository = await repo_service.register_repository(project.id, URL_MAIN)
    branch = await branch_service.create_branch(
        project.id, repository.id, branch_name="main", head_commit_sha=SHA_A
    )
    assert isinstance(branch.id, uuid.UUID)
    assert branch.is_default is False

    fetched = await branch_service.get_branch(project.id, repository.id, branch.id)
    assert fetched.branch_name == "main"
    listed = await branch_service.list_branches(project.id, repository.id)
    assert [item.branch_name for item in listed] == ["main"]


async def test_branch_duplicate_name_rejected(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    branch_service: BranchRegistryService,
    counter: Counter,
) -> None:
    project = await _create_project(project_service, "platform")
    repository = await repo_service.register_repository(project.id, URL_MAIN)
    await branch_service.create_branch(
        project.id, repository.id, branch_name="main", head_commit_sha=SHA_A
    )
    with pytest.raises(BranchAlreadyExistsError):
        await branch_service.create_branch(
            project.id, repository.id, branch_name="main", head_commit_sha=SHA_B
        )
    assert await counter("repository_branches") == 1


async def test_branch_invalid_commit_sha_rejected(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    branch_service: BranchRegistryService,
) -> None:
    project = await _create_project(project_service, "platform")
    repository = await repo_service.register_repository(project.id, URL_MAIN)
    with pytest.raises(InvalidRegistryInputError):
        await branch_service.create_branch(
            project.id, repository.id, branch_name="main", head_commit_sha="not-a-sha"
        )


async def test_branch_default_guard_and_reassignment(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    branch_service: BranchRegistryService,
) -> None:
    project = await _create_project(project_service, "platform")
    repository = await repo_service.register_repository(project.id, URL_MAIN)
    first = await branch_service.create_branch(
        project.id, repository.id, branch_name="main", head_commit_sha=SHA_A, is_default=True
    )
    with pytest.raises(BranchDefaultConflictError):
        await branch_service.create_branch(
            project.id, repository.id, branch_name="dev", head_commit_sha=SHA_B, is_default=True
        )
    second = await branch_service.create_branch(
        project.id, repository.id, branch_name="dev", head_commit_sha=SHA_B
    )
    reassigned = await branch_service.set_default_branch(project.id, repository.id, second.id)
    assert reassigned.is_default is True

    listed = await branch_service.list_branches(project.id, repository.id)
    defaults = [branch for branch in listed if branch.is_default]
    assert [branch.id for branch in defaults] == [second.id]
    assert first.id != second.id


async def test_branch_cross_project_access_rejected(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    branch_service: BranchRegistryService,
) -> None:
    owner = await _create_project(project_service, "owner-project")
    other = await _create_project(project_service, "other-project")
    repository = await repo_service.register_repository(owner.id, URL_MAIN)
    branch = await branch_service.create_branch(
        owner.id, repository.id, branch_name="main", head_commit_sha=SHA_A
    )
    with pytest.raises(RepositoryNotFoundError):
        await branch_service.create_branch(
            other.id, repository.id, branch_name="dev", head_commit_sha=SHA_B
        )
    with pytest.raises(BranchNotFoundError):
        await branch_service.get_branch(other.id, repository.id, branch.id)
    with pytest.raises(RepositoryNotFoundError):
        await branch_service.list_branches(other.id, repository.id)


async def test_branch_update_head_commit_ownership_and_validation(
    project_service: ProjectRegistryService,
    repo_service: RepositoryRegistryService,
    branch_service: BranchRegistryService,
) -> None:
    owner = await _create_project(project_service, "owner-project")
    other = await _create_project(project_service, "other-project")
    repository = await repo_service.register_repository(owner.id, URL_MAIN)
    branch = await branch_service.create_branch(
        owner.id, repository.id, branch_name="main", head_commit_sha=SHA_A
    )

    with pytest.raises(BranchNotFoundError):
        await branch_service.update_head_commit(
            other.id, repository.id, branch.id, head_commit_sha=SHA_B
        )
    with pytest.raises(BranchNotFoundError):
        await branch_service.update_head_commit(
            owner.id, repository.id, uuid.uuid4(), head_commit_sha=SHA_B
        )
    with pytest.raises(InvalidRegistryInputError):
        await branch_service.update_head_commit(
            owner.id, repository.id, branch.id, head_commit_sha="not-a-sha"
        )

    updated = await branch_service.update_head_commit(
        owner.id, repository.id, branch.id, head_commit_sha=SHA_B
    )
    assert updated.id == branch.id
    assert updated.head_commit_sha == SHA_B

    unchanged = await branch_service.update_head_commit(
        owner.id, repository.id, branch.id, head_commit_sha=SHA_B
    )
    assert unchanged.head_commit_sha == SHA_B
