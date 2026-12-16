"""Integration tests for the 0001_baseline migration against a scratch database.

Requires CODE_MEMORY_TEST_DATABASE_URL (a PostgreSQL admin/server URL);
the suite is skipped when it is not set. Synthetic identifiers only.
"""

import uuid
from typing import Any

import pytest
import sqlalchemy as sa
from sqlalchemy.exc import IntegrityError
from sqlalchemy.ext.asyncio import AsyncEngine

SHA = "0123456789abcdef0123456789abcdef01234567"
SHA_UPPER = "0123456789ABCDEF0123456789ABCDEF01234567"
SHA_ALT = "abcdef0123456789abcdef0123456789abcdef01"

SQLSTATE_UNIQUE = "23505"
SQLSTATE_FK = "23503"
SQLSTATE_CHECK = "23514"


async def _insert(engine: AsyncEngine, sql: str, **params: object) -> None:
    async with engine.begin() as conn:
        await conn.execute(sa.text(sql), params)


async def _scalar(engine: AsyncEngine, sql: str, **params: object) -> Any:
    async with engine.connect() as conn:
        result = await conn.execute(sa.text(sql), params)
        return result.scalar_one()


async def _count(engine: AsyncEngine, table: str) -> int:
    return int(await _scalar(engine, f"SELECT count(*) FROM {table}"))


async def _assert_rejected(engine: AsyncEngine, sql: str, sqlstate: str, **params: object) -> None:
    with pytest.raises(IntegrityError) as exc_info:
        await _insert(engine, sql, **params)
    assert getattr(exc_info.value.orig, "sqlstate", None) == sqlstate


async def seed_project(engine: AsyncEngine, slug: str = "proj-a") -> uuid.UUID:
    project_id = uuid.uuid4()
    await _insert(
        engine,
        "INSERT INTO projects (id, slug, display_name) VALUES (:id, :slug, :name)",
        id=project_id,
        slug=slug,
        name=f"Project {slug}",
    )
    return project_id


async def seed_repository(
    engine: AsyncEngine,
    project_id: uuid.UUID,
    key: str = "git.example.invalid/org/repo",
    name: str = "repo",
) -> uuid.UUID:
    repository_id = uuid.uuid4()
    await _insert(
        engine,
        "INSERT INTO repositories (id, project_id, canonical_key, remote_url, name)"
        " VALUES (:id, :project_id, :key, :url, :name)",
        id=repository_id,
        project_id=project_id,
        key=key,
        url=f"https://git.example.invalid/org/{name}",
        name=name,
    )
    return repository_id


async def seed_branch(
    engine: AsyncEngine,
    repository_id: uuid.UUID,
    branch_name: str = "main",
    head_commit_sha: str = SHA,
    is_default: bool = False,
) -> uuid.UUID:
    branch_id = uuid.uuid4()
    await _insert(
        engine,
        "INSERT INTO repository_branches (id, repository_id, branch_name, head_commit_sha,"
        " is_default) VALUES (:id, :repository_id, :branch_name, :sha, :is_default)",
        id=branch_id,
        repository_id=repository_id,
        branch_name=branch_name,
        sha=head_commit_sha,
        is_default=is_default,
    )
    return branch_id


async def seed_run(
    engine: AsyncEngine,
    repository_id: uuid.UUID,
    branch_id: uuid.UUID,
    commit_sha: str = SHA,
    status: str = "succeeded",
) -> uuid.UUID:
    run_id = uuid.uuid4()
    await _insert(
        engine,
        "INSERT INTO indexing_runs (id, repository_id, branch_id, commit_sha, status)"
        " VALUES (:id, :repository_id, :branch_id, :sha, :status)",
        id=run_id,
        repository_id=repository_id,
        branch_id=branch_id,
        sha=commit_sha,
        status=status,
    )
    return run_id


async def seed_chunk(
    engine: AsyncEngine,
    repository_id: uuid.UUID,
    branch_id: uuid.UUID,
    run_id: uuid.UUID,
    commit_sha: str = SHA,
    ordinal: int = 0,
    **overrides: object,
) -> uuid.UUID:
    chunk_id = uuid.uuid4()
    fields = {
        "id": chunk_id,
        "repository_id": repository_id,
        "branch_id": branch_id,
        "run_id": run_id,
        "ordinal": ordinal,
        "commit_sha": commit_sha,
        "file_path": "src/example.py",
        "chunk_kind": "symbol",
        "start_line": 1,
        "end_line": 10,
        "content": "def example():\n    pass\n",
        "content_hash": uuid.uuid4().hex + uuid.uuid4().hex,
    }
    fields.update(overrides)
    columns = ", ".join(fields)
    placeholders = ", ".join(f":{name}" for name in fields)
    await _insert(
        engine,
        f"INSERT INTO code_chunks ({columns}) VALUES ({placeholders})",
        **fields,
    )
    return chunk_id


async def seed_memory(
    engine: AsyncEngine,
    scope: str,
    project_id: uuid.UUID | None = None,
    repository_id: uuid.UUID | None = None,
    session_id: str | None = None,
    memory_type: str = "fact",
    importance: int = 50,
) -> uuid.UUID:
    memory_id = uuid.uuid4()
    await _insert(
        engine,
        "INSERT INTO agent_memories (id, scope, project_id, repository_id, session_id,"
        " memory_type, title, content, importance) VALUES (:id, :scope, :project_id,"
        " :repository_id, :session_id, :memory_type, :title, :content, :importance)",
        id=memory_id,
        scope=scope,
        project_id=project_id,
        repository_id=repository_id,
        session_id=session_id,
        memory_type=memory_type,
        title="A memory",
        content="Memory content",
        importance=importance,
    )
    return memory_id


async def seed_doc_source(
    engine: AsyncEngine,
    scope: str,
    project_id: uuid.UUID | None = None,
    repository_id: uuid.UUID | None = None,
    source_type: str = "text",
    uri: str | None = None,
    content_hash: str | None = None,
) -> uuid.UUID:
    source_id = uuid.uuid4()
    await _insert(
        engine,
        "INSERT INTO documentation_sources (id, scope, project_id, repository_id,"
        " source_type, uri, title, content_hash) VALUES (:id, :scope, :project_id,"
        " :repository_id, :source_type, :uri, :title, :content_hash)",
        id=source_id,
        scope=scope,
        project_id=project_id,
        repository_id=repository_id,
        source_type=source_type,
        uri=uri,
        title="A document",
        content_hash=content_hash or (uuid.uuid4().hex + uuid.uuid4().hex),
    )
    return source_id


async def seed_doc_chunk(engine: AsyncEngine, source_id: uuid.UUID, ordinal: int = 0) -> uuid.UUID:
    chunk_id = uuid.uuid4()
    await _insert(
        engine,
        "INSERT INTO documentation_chunks (id, source_id, ordinal, content, content_hash)"
        " VALUES (:id, :source_id, :ordinal, :content, :content_hash)",
        id=chunk_id,
        source_id=source_id,
        ordinal=ordinal,
        content="Document chunk content",
        content_hash=uuid.uuid4().hex + uuid.uuid4().hex,
    )
    return chunk_id


async def test_baseline_schema_applied(db_engine: AsyncEngine) -> None:
    async with db_engine.connect() as conn:
        result = await conn.execute(
            sa.text(
                "SELECT table_name FROM information_schema.tables WHERE table_schema = 'public'"
            )
        )
    tables = {row[0] for row in result.all()}
    expected = {
        "projects",
        "repositories",
        "repository_branches",
        "indexing_runs",
        "code_chunks",
        "agent_memories",
        "documentation_sources",
        "documentation_chunks",
        "alembic_version",
    }
    assert expected <= tables
    version = await _scalar(db_engine, "SELECT version_num FROM alembic_version")
    assert version == "0001_baseline"


async def test_projects_slug_unique_and_pattern(db_engine: AsyncEngine) -> None:
    project_id = await seed_project(db_engine, slug="my-proj-1")
    assert project_id is not None

    insert = "INSERT INTO projects (id, slug, display_name) VALUES (:id, :slug, :name)"
    await _assert_rejected(
        db_engine, insert, SQLSTATE_UNIQUE, id=uuid.uuid4(), slug="my-proj-1", name="dup"
    )
    for bad_slug in ("A-proj", "-proj-1", "ab", "proj_1", "pr oj-1"):
        await _assert_rejected(
            db_engine, insert, SQLSTATE_CHECK, id=uuid.uuid4(), slug=bad_slug, name="bad"
        )
    assert await _count(db_engine, "projects") == 1


async def test_repositories_canonical_key_globally_unique(db_engine: AsyncEngine) -> None:
    project_a = await seed_project(db_engine, slug="proj-a")
    project_b = await seed_project(db_engine, slug="proj-b")
    key = "git.example.invalid/org/shared"
    await seed_repository(db_engine, project_a, key=key)
    await _assert_rejected(
        db_engine,
        "INSERT INTO repositories (id, project_id, canonical_key, name)"
        " VALUES (:id, :project_id, :key, :name)",
        SQLSTATE_UNIQUE,
        id=uuid.uuid4(),
        project_id=project_b,
        key=key,
        name="shared",
    )
    assert await _count(db_engine, "repositories") == 1


async def test_branch_unique_name_and_single_default(db_engine: AsyncEngine) -> None:
    repository_id = await seed_repository(db_engine, await seed_project(db_engine))
    await seed_branch(db_engine, repository_id, branch_name="main", is_default=True)
    insert = (
        "INSERT INTO repository_branches (id, repository_id, branch_name, head_commit_sha,"
        " is_default) VALUES (:id, :repository_id, :branch_name, :sha, :is_default)"
    )
    await _assert_rejected(
        db_engine,
        insert,
        SQLSTATE_UNIQUE,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_name="main",
        sha=SHA,
        is_default=False,
    )
    await _assert_rejected(
        db_engine,
        insert,
        SQLSTATE_UNIQUE,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_name="release",
        sha=SHA,
        is_default=True,
    )
    other_repo = await seed_repository(
        db_engine, await seed_project(db_engine, slug="proj-b"), key="git.example.invalid/org/b"
    )
    await seed_branch(db_engine, other_repo, branch_name="main", is_default=True)
    assert await _count(db_engine, "repository_branches") == 2


@pytest.mark.parametrize(
    "bad_sha",
    ["a" * 39, "g" + "a" * 39, " " + SHA[:39], "", SHA[:39] + "z"],
)
async def test_head_commit_sha_check(db_engine: AsyncEngine, bad_sha: str) -> None:
    repository_id = await seed_repository(db_engine, await seed_project(db_engine))
    await _assert_rejected(
        db_engine,
        "INSERT INTO repository_branches (id, repository_id, branch_name, head_commit_sha)"
        " VALUES (:id, :repository_id, :branch_name, :sha)",
        SQLSTATE_CHECK,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_name="main",
        sha=bad_sha,
    )
    await seed_branch(db_engine, repository_id, head_commit_sha=SHA_UPPER)
    assert await _count(db_engine, "repository_branches") == 1


@pytest.mark.parametrize(
    "bad_sha",
    ["a" * 39, "g" + "a" * 39, " " + SHA[:39], "", SHA[:39] + "z"],
)
async def test_indexing_runs_commit_sha_check(db_engine: AsyncEngine, bad_sha: str) -> None:
    repository_id = await seed_repository(db_engine, await seed_project(db_engine))
    branch_id = await seed_branch(db_engine, repository_id)
    await _assert_rejected(
        db_engine,
        "INSERT INTO indexing_runs (id, repository_id, branch_id, commit_sha, status)"
        " VALUES (:id, :repository_id, :branch_id, :sha, :status)",
        SQLSTATE_CHECK,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_id=branch_id,
        sha=bad_sha,
        status="pending",
    )
    await seed_run(db_engine, repository_id, branch_id, commit_sha=SHA_UPPER)
    assert await _count(db_engine, "indexing_runs") == 1


async def test_code_chunks_commit_sha_constraint(db_engine: AsyncEngine) -> None:
    exists = await _scalar(
        db_engine,
        "SELECT count(*) FROM pg_constraint WHERE conname = 'ck_code_chunks_commit_sha'",
    )
    assert exists == 1

    repository_id = await seed_repository(db_engine, await seed_project(db_engine))
    branch_id = await seed_branch(db_engine, repository_id)
    run_id = await seed_run(db_engine, repository_id, branch_id)

    malformed = (
        "INSERT INTO code_chunks (id, repository_id, branch_id, run_id, ordinal,"
        " commit_sha, file_path, chunk_kind, start_line, end_line, content, content_hash)"
        " VALUES (:id, :repository_id, :branch_id, :run_id, 0, :sha, 'f.py', 'file',"
        " 1, 1, 'x', :hash)"
    )
    for bad_sha in ("a" * 39, "g" + "a" * 39, SHA[:39] + "z"):
        with pytest.raises(IntegrityError):
            await _insert(
                db_engine,
                malformed,
                id=uuid.uuid4(),
                repository_id=repository_id,
                branch_id=branch_id,
                run_id=run_id,
                sha=bad_sha,
                hash=uuid.uuid4().hex + uuid.uuid4().hex,
            )
    assert await _count(db_engine, "code_chunks") == 0


async def test_cross_repository_branch_reference_rejected(db_engine: AsyncEngine) -> None:
    project_a = await seed_project(db_engine, slug="proj-a")
    project_b = await seed_project(db_engine, slug="proj-b")
    repo_a = await seed_repository(db_engine, project_a, key="git.example.invalid/org/a")
    repo_b = await seed_repository(db_engine, project_b, key="git.example.invalid/org/b")
    branch_a = await seed_branch(db_engine, repo_a)
    branch_b = await seed_branch(db_engine, repo_b)

    run_insert = (
        "INSERT INTO indexing_runs (id, repository_id, branch_id, commit_sha, status)"
        " VALUES (:id, :repository_id, :branch_id, :sha, 'succeeded')"
    )
    await _assert_rejected(
        db_engine,
        run_insert,
        SQLSTATE_FK,
        id=uuid.uuid4(),
        repository_id=repo_a,
        branch_id=branch_b,
        sha=SHA,
    )

    run_id = await seed_run(db_engine, repo_a, branch_a)
    chunk_insert = (
        "INSERT INTO code_chunks (id, repository_id, branch_id, run_id, ordinal,"
        " commit_sha, file_path, chunk_kind, start_line, end_line, content, content_hash)"
        " VALUES (:id, :repository_id, :branch_id, :run_id, 0, :sha, 'f.py', 'file',"
        " 1, 1, 'x', :hash)"
    )
    await _assert_rejected(
        db_engine,
        chunk_insert,
        SQLSTATE_FK,
        id=uuid.uuid4(),
        repository_id=repo_a,
        branch_id=branch_b,
        run_id=run_id,
        sha=SHA,
        hash=uuid.uuid4().hex + uuid.uuid4().hex,
    )
    assert await _count(db_engine, "indexing_runs") == 1
    assert await _count(db_engine, "code_chunks") == 0


async def test_chunk_run_composite_fk_rejections(db_engine: AsyncEngine) -> None:
    repository_id = await seed_repository(db_engine, await seed_project(db_engine))
    branch_main = await seed_branch(db_engine, repository_id, branch_name="main")
    branch_release = await seed_branch(db_engine, repository_id, branch_name="release")
    run_main = await seed_run(db_engine, repository_id, branch_main, commit_sha=SHA)
    run_release = await seed_run(db_engine, repository_id, branch_release, commit_sha=SHA_ALT)

    chunk_insert = (
        "INSERT INTO code_chunks (id, repository_id, branch_id, run_id, ordinal,"
        " commit_sha, file_path, chunk_kind, start_line, end_line, content, content_hash)"
        " VALUES (:id, :repository_id, :branch_id, :run_id, 0, :sha, 'f.py', 'file',"
        " 1, 1, 'x', :hash)"
    )
    content_hash = uuid.uuid4().hex + uuid.uuid4().hex

    await _assert_rejected(
        db_engine,
        chunk_insert,
        SQLSTATE_FK,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_id=branch_main,
        run_id=run_release,
        sha=SHA,
        hash=content_hash,
    )
    await _assert_rejected(
        db_engine,
        chunk_insert,
        SQLSTATE_FK,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_id=branch_main,
        run_id=run_main,
        sha=SHA_ALT,
        hash=content_hash,
    )
    await _assert_rejected(
        db_engine,
        chunk_insert,
        SQLSTATE_FK,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_id=branch_main,
        run_id=uuid.uuid4(),
        sha=SHA,
        hash=content_hash,
    )
    assert await _count(db_engine, "code_chunks") == 0


async def test_chunk_run_composite_fk_accepts_matching_provenance(
    db_engine: AsyncEngine,
) -> None:
    repository_id = await seed_repository(db_engine, await seed_project(db_engine))
    branch_id = await seed_branch(db_engine, repository_id)
    run_id = await seed_run(db_engine, repository_id, branch_id, commit_sha=SHA_UPPER)
    await seed_chunk(db_engine, repository_id, branch_id, run_id, commit_sha=SHA_UPPER)
    assert await _count(db_engine, "code_chunks") == 1


async def test_cross_project_repository_reference_rejected(db_engine: AsyncEngine) -> None:
    project_a = await seed_project(db_engine, slug="proj-a")
    project_b = await seed_project(db_engine, slug="proj-b")
    repo_b = await seed_repository(db_engine, project_b, key="git.example.invalid/org/b")

    await _assert_rejected(
        db_engine,
        "INSERT INTO agent_memories (id, scope, project_id, repository_id, memory_type,"
        " title, content, importance) VALUES (:id, 'repository', :project_id,"
        " :repository_id, 'fact', 't', 'c', 50)",
        SQLSTATE_FK,
        id=uuid.uuid4(),
        project_id=project_a,
        repository_id=repo_b,
    )
    await _assert_rejected(
        db_engine,
        "INSERT INTO documentation_sources (id, scope, project_id, repository_id,"
        " source_type, title, content_hash) VALUES (:id, 'repository', :project_id,"
        " :repository_id, 'text', 't', :hash)",
        SQLSTATE_FK,
        id=uuid.uuid4(),
        project_id=project_a,
        repository_id=repo_b,
        hash=uuid.uuid4().hex + uuid.uuid4().hex,
    )
    assert await _count(db_engine, "agent_memories") == 0
    assert await _count(db_engine, "documentation_sources") == 0


async def test_agent_memories_scope_ownership_checks(db_engine: AsyncEngine) -> None:
    project_id = await seed_project(db_engine)
    repository_id = await seed_repository(db_engine, project_id)

    invalid_rows: list[dict[str, object]] = [
        {"scope": "global", "project_id": project_id},
        {"scope": "global", "session_id": "s1"},
        {"scope": "project"},
        {"scope": "repository", "project_id": project_id},
        {"scope": "session"},
        {"scope": "session", "repository_id": repository_id},
        {"scope": "session", "session_id": "s1", "repository_id": repository_id},
        {"scope": "unknown", "project_id": project_id},
    ]
    for row in invalid_rows:
        await _assert_rejected(
            db_engine,
            "INSERT INTO agent_memories (id, scope, project_id, repository_id, session_id,"
            " memory_type, title, content, importance) VALUES (:id, :scope, :project_id,"
            " :repository_id, :session_id, 'fact', 't', 'c', 50)",
            SQLSTATE_CHECK,
            id=uuid.uuid4(),
            project_id=row.get("project_id"),
            repository_id=row.get("repository_id"),
            session_id=row.get("session_id"),
            scope=row["scope"],
        )

    await seed_memory(db_engine, "global")
    await seed_memory(db_engine, "project", project_id=project_id)
    await seed_memory(db_engine, "repository", project_id=project_id, repository_id=repository_id)
    await seed_memory(db_engine, "session", session_id="s1")
    await seed_memory(
        db_engine,
        "session",
        project_id=project_id,
        repository_id=repository_id,
        session_id="s2",
    )
    assert await _count(db_engine, "agent_memories") == 5


async def test_documentation_sources_scope_checks(db_engine: AsyncEngine) -> None:
    project_id = await seed_project(db_engine)
    repository_id = await seed_repository(db_engine, project_id)

    invalid_rows: list[dict[str, object]] = [
        {"scope": "global", "project_id": project_id},
        {"scope": "project"},
        {"scope": "repository", "project_id": project_id},
        {"scope": "session", "project_id": project_id},
        {"scope": "session", "session_id": None, "project_id": project_id},
    ]
    for row in invalid_rows:
        scope = row["scope"]
        params = {
            "id": uuid.uuid4(),
            "project_id": row.get("project_id"),
            "repository_id": row.get("repository_id"),
            "hash": uuid.uuid4().hex + uuid.uuid4().hex,
        }
        await _assert_rejected(
            db_engine,
            "INSERT INTO documentation_sources (id, scope, project_id, repository_id,"
            " source_type, title, content_hash) VALUES (:id, :scope, :project_id,"
            " :repository_id, 'text', 't', :hash)",
            SQLSTATE_CHECK,
            scope=scope,
            **params,
        )

    await seed_doc_source(db_engine, "global")
    await seed_doc_source(db_engine, "project", project_id=project_id)
    await seed_doc_source(
        db_engine, "repository", project_id=project_id, repository_id=repository_id
    )
    assert await _count(db_engine, "documentation_sources") == 3


async def test_memory_type_and_importance_checks(db_engine: AsyncEngine) -> None:
    project_id = await seed_project(db_engine)
    await _assert_rejected(
        db_engine,
        "INSERT INTO agent_memories (id, scope, project_id, memory_type, title, content,"
        " importance) VALUES (:id, 'project', :project_id, :memory_type, 't', 'c', 50)",
        SQLSTATE_CHECK,
        id=uuid.uuid4(),
        project_id=project_id,
        memory_type="rumor",
    )
    for bad_importance in (-1, 101):
        await _assert_rejected(
            db_engine,
            "INSERT INTO agent_memories (id, scope, project_id, memory_type, title, content,"
            " importance) VALUES (:id, 'project', :project_id, 'fact', 't', 'c', :importance)",
            SQLSTATE_CHECK,
            id=uuid.uuid4(),
            project_id=project_id,
            importance=bad_importance,
        )
    await seed_memory(db_engine, "project", project_id=project_id, memory_type="decision")
    await seed_memory(db_engine, "project", project_id=project_id, importance=0)
    await seed_memory(db_engine, "project", project_id=project_id, importance=100)
    assert await _count(db_engine, "agent_memories") == 3


async def test_code_chunks_field_checks(db_engine: AsyncEngine) -> None:
    repository_id = await seed_repository(db_engine, await seed_project(db_engine))
    branch_id = await seed_branch(db_engine, repository_id)
    run_id = await seed_run(db_engine, repository_id, branch_id)

    await _assert_rejected(
        db_engine,
        "INSERT INTO code_chunks (id, repository_id, branch_id, run_id, ordinal,"
        " commit_sha, file_path, chunk_kind, start_line, end_line, content, content_hash)"
        " VALUES (:id, :repository_id, :branch_id, :run_id, -1, :sha, 'f.py', 'file',"
        " 1, 1, 'x', :hash)",
        SQLSTATE_CHECK,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_id=branch_id,
        run_id=run_id,
        sha=SHA,
        hash=uuid.uuid4().hex + uuid.uuid4().hex,
    )
    await _assert_rejected(
        db_engine,
        "INSERT INTO code_chunks (id, repository_id, branch_id, run_id, ordinal,"
        " commit_sha, file_path, chunk_kind, start_line, end_line, content, content_hash)"
        " VALUES (:id, :repository_id, :branch_id, :run_id, 0, :sha, 'f.py', 'snippet',"
        " 1, 1, 'x', :hash)",
        SQLSTATE_CHECK,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_id=branch_id,
        run_id=run_id,
        sha=SHA,
        hash=uuid.uuid4().hex + uuid.uuid4().hex,
    )
    await _assert_rejected(
        db_engine,
        "INSERT INTO code_chunks (id, repository_id, branch_id, run_id, ordinal,"
        " commit_sha, file_path, chunk_kind, start_line, end_line, content, content_hash)"
        " VALUES (:id, :repository_id, :branch_id, :run_id, 0, :sha, 'f.py', 'file',"
        " 0, 1, 'x', :hash)",
        SQLSTATE_CHECK,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_id=branch_id,
        run_id=run_id,
        sha=SHA,
        hash=uuid.uuid4().hex + uuid.uuid4().hex,
    )
    await _assert_rejected(
        db_engine,
        "INSERT INTO code_chunks (id, repository_id, branch_id, run_id, ordinal,"
        " commit_sha, file_path, chunk_kind, start_line, end_line, content, content_hash)"
        " VALUES (:id, :repository_id, :branch_id, :run_id, 0, :sha, 'f.py', 'file',"
        " 10, 5, 'x', :hash)",
        SQLSTATE_CHECK,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_id=branch_id,
        run_id=run_id,
        sha=SHA,
        hash=uuid.uuid4().hex + uuid.uuid4().hex,
    )
    await _assert_rejected(
        db_engine,
        "INSERT INTO code_chunks (id, repository_id, branch_id, run_id, ordinal,"
        " commit_sha, file_path, chunk_kind, start_line, end_line, content, content_hash,"
        " token_count) VALUES (:id, :repository_id, :branch_id, :run_id, 0, :sha, 'f.py',"
        " 'file', 1, 1, 'x', :hash, -5)",
        SQLSTATE_CHECK,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_id=branch_id,
        run_id=run_id,
        sha=SHA,
        hash=uuid.uuid4().hex + uuid.uuid4().hex,
    )
    assert await _count(db_engine, "code_chunks") == 0


async def test_doc_source_type_check(db_engine: AsyncEngine) -> None:
    await _assert_rejected(
        db_engine,
        "INSERT INTO documentation_sources (id, scope, source_type, title, content_hash)"
        " VALUES (:id, 'global', :source_type, 't', :hash)",
        SQLSTATE_CHECK,
        id=uuid.uuid4(),
        source_type="binary",
        hash=uuid.uuid4().hex + uuid.uuid4().hex,
    )
    for source_type in ("file", "url", "text"):
        await seed_doc_source(db_engine, "global", source_type=source_type)
    assert await _count(db_engine, "documentation_sources") == 3


async def test_doc_source_duplicate_content_rejected_per_scope(
    db_engine: AsyncEngine,
) -> None:
    project_a = await seed_project(db_engine, slug="proj-a")
    project_b = await seed_project(db_engine, slug="proj-b")
    repo_a = await seed_repository(db_engine, project_a, key="git.example.invalid/org/a")
    repo_b = await seed_repository(db_engine, project_b, key="git.example.invalid/org/b")
    shared_hash = uuid.uuid4().hex + uuid.uuid4().hex

    await seed_doc_source(db_engine, "global", content_hash=shared_hash)
    await _assert_rejected(
        db_engine,
        "INSERT INTO documentation_sources (id, scope, source_type, title, content_hash)"
        " VALUES (:id, 'global', 'text', 't2', :hash)",
        SQLSTATE_UNIQUE,
        id=uuid.uuid4(),
        hash=shared_hash,
    )

    await seed_doc_source(db_engine, "project", project_id=project_a, content_hash=shared_hash)
    await _assert_rejected(
        db_engine,
        "INSERT INTO documentation_sources (id, scope, project_id, source_type, title,"
        " content_hash) VALUES (:id, 'project', :project_id, 'text', 't2', :hash)",
        SQLSTATE_UNIQUE,
        id=uuid.uuid4(),
        project_id=project_a,
        hash=shared_hash,
    )
    await seed_doc_source(db_engine, "project", project_id=project_b, content_hash=shared_hash)

    await seed_doc_source(
        db_engine,
        "repository",
        project_id=project_a,
        repository_id=repo_a,
        content_hash=shared_hash,
    )
    await _assert_rejected(
        db_engine,
        "INSERT INTO documentation_sources (id, scope, project_id, repository_id,"
        " source_type, title, content_hash) VALUES (:id, 'repository', :project_id,"
        " :repository_id, 'text', 't2', :hash)",
        SQLSTATE_UNIQUE,
        id=uuid.uuid4(),
        project_id=project_a,
        repository_id=repo_a,
        hash=shared_hash,
    )
    await seed_doc_source(
        db_engine,
        "repository",
        project_id=project_b,
        repository_id=repo_b,
        content_hash=shared_hash,
    )
    assert await _count(db_engine, "documentation_sources") == 5


async def test_run_status_check(db_engine: AsyncEngine) -> None:
    repository_id = await seed_repository(db_engine, await seed_project(db_engine))
    branch_id = await seed_branch(db_engine, repository_id)
    await _assert_rejected(
        db_engine,
        "INSERT INTO indexing_runs (id, repository_id, branch_id, commit_sha, status)"
        " VALUES (:id, :repository_id, :branch_id, :sha, 'exploded')",
        SQLSTATE_CHECK,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_id=branch_id,
        sha=SHA,
    )
    for status in ("pending", "running", "succeeded", "failed", "cancelled"):
        run_id = uuid.uuid4()
        await _insert(
            db_engine,
            "INSERT INTO indexing_runs (id, repository_id, branch_id, commit_sha, status)"
            " VALUES (:id, :repository_id, :branch_id, :sha, :status)",
            id=run_id,
            repository_id=repository_id,
            branch_id=branch_id,
            sha=SHA,
            status=status,
        )
        if status in ("pending", "running"):
            await _insert(
                db_engine,
                "UPDATE indexing_runs SET status = 'cancelled' WHERE id = :id",
                id=run_id,
            )
    assert await _count(db_engine, "indexing_runs") == 5


async def test_active_run_guard(db_engine: AsyncEngine) -> None:
    repository_id = await seed_repository(db_engine, await seed_project(db_engine))
    branch_id = await seed_branch(db_engine, repository_id)
    await seed_run(db_engine, repository_id, branch_id, status="pending")
    await _assert_rejected(
        db_engine,
        "INSERT INTO indexing_runs (id, repository_id, branch_id, commit_sha, status)"
        " VALUES (:id, :repository_id, :branch_id, :sha, 'running')",
        SQLSTATE_UNIQUE,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_id=branch_id,
        sha=SHA,
    )
    await _insert(
        db_engine,
        "UPDATE indexing_runs SET status = 'succeeded' WHERE repository_id ="
        " :repository_id AND branch_id = :branch_id",
        repository_id=repository_id,
        branch_id=branch_id,
    )
    await seed_run(db_engine, repository_id, branch_id, status="pending")
    assert await _count(db_engine, "indexing_runs") == 2


async def test_unique_ordinals(db_engine: AsyncEngine) -> None:
    repository_id = await seed_repository(db_engine, await seed_project(db_engine))
    branch_id = await seed_branch(db_engine, repository_id)
    run_id = await seed_run(db_engine, repository_id, branch_id)
    await seed_chunk(db_engine, repository_id, branch_id, run_id, ordinal=0)
    await _assert_rejected(
        db_engine,
        "INSERT INTO code_chunks (id, repository_id, branch_id, run_id, ordinal,"
        " commit_sha, file_path, chunk_kind, start_line, end_line, content, content_hash)"
        " VALUES (:id, :repository_id, :branch_id, :run_id, 0, :sha, 'f.py', 'file',"
        " 1, 1, 'x', :hash)",
        SQLSTATE_UNIQUE,
        id=uuid.uuid4(),
        repository_id=repository_id,
        branch_id=branch_id,
        run_id=run_id,
        sha=SHA,
        hash=uuid.uuid4().hex + uuid.uuid4().hex,
    )

    source_id = await seed_doc_source(db_engine, "global")
    await seed_doc_chunk(db_engine, source_id, ordinal=0)
    await _assert_rejected(
        db_engine,
        "INSERT INTO documentation_chunks (id, source_id, ordinal, content, content_hash)"
        " VALUES (:id, :source_id, 0, 'c', :hash)",
        SQLSTATE_UNIQUE,
        id=uuid.uuid4(),
        source_id=source_id,
        hash=uuid.uuid4().hex + uuid.uuid4().hex,
    )


async def test_deletion_lifecycle_rejects_until_drained(db_engine: AsyncEngine) -> None:
    project_id = await seed_project(db_engine)
    repository_id = await seed_repository(db_engine, project_id)
    branch_id = await seed_branch(db_engine, repository_id)
    run_id = await seed_run(db_engine, repository_id, branch_id)
    await seed_chunk(db_engine, repository_id, branch_id, run_id)

    with pytest.raises(IntegrityError):
        await _insert(db_engine, "DELETE FROM repository_branches WHERE id = :id", id=branch_id)
    with pytest.raises(IntegrityError):
        await _insert(db_engine, "DELETE FROM indexing_runs WHERE id = :id", id=run_id)
    with pytest.raises(IntegrityError):
        await _insert(db_engine, "DELETE FROM repositories WHERE id = :id", id=repository_id)
    with pytest.raises(IntegrityError):
        await _insert(db_engine, "DELETE FROM projects WHERE id = :id", id=project_id)

    await _insert(db_engine, "DELETE FROM code_chunks WHERE run_id = :id", id=run_id)
    await _insert(db_engine, "DELETE FROM indexing_runs WHERE id = :id", id=run_id)
    await _insert(db_engine, "DELETE FROM repository_branches WHERE id = :id", id=branch_id)
    await _insert(db_engine, "DELETE FROM repositories WHERE id = :id", id=repository_id)
    await _insert(db_engine, "DELETE FROM projects WHERE id = :id", id=project_id)
    assert await _count(db_engine, "projects") == 0


async def test_deletion_rejected_with_memories_and_doc_sources(db_engine: AsyncEngine) -> None:
    project_id = await seed_project(db_engine)
    repository_id = await seed_repository(db_engine, project_id)
    await seed_memory(db_engine, "repository", project_id=project_id, repository_id=repository_id)
    await seed_doc_source(
        db_engine, "repository", project_id=project_id, repository_id=repository_id
    )
    with pytest.raises(IntegrityError):
        await _insert(db_engine, "DELETE FROM repositories WHERE id = :id", id=repository_id)
    with pytest.raises(IntegrityError):
        await _insert(db_engine, "DELETE FROM projects WHERE id = :id", id=project_id)
    await _insert(db_engine, "DELETE FROM agent_memories WHERE project_id = :id", id=project_id)
    await _insert(
        db_engine, "DELETE FROM documentation_sources WHERE project_id = :id", id=project_id
    )
    await _insert(db_engine, "DELETE FROM repositories WHERE id = :id", id=repository_id)
    await _insert(db_engine, "DELETE FROM projects WHERE id = :id", id=project_id)
    assert await _count(db_engine, "projects") == 0


async def test_doc_chunk_cascade_on_source_delete(db_engine: AsyncEngine) -> None:
    source_id = await seed_doc_source(db_engine, "global")
    await seed_doc_chunk(db_engine, source_id, ordinal=0)
    await seed_doc_chunk(db_engine, source_id, ordinal=1)
    assert await _count(db_engine, "documentation_chunks") == 2
    await _insert(db_engine, "DELETE FROM documentation_sources WHERE id = :id", id=source_id)
    assert await _count(db_engine, "documentation_chunks") == 0
