"""Vertical-slice indexing tests: discovery, chunking, and repository indexing.

Filesystem and git fixtures replace the container workspace; the write path is
faked so PostgreSQL assertions stay focused on the indexer's own contract:
committed chunks, run lifecycle, and accounted failures (contract §3, §5).
"""

import asyncio
import uuid
from collections.abc import Sequence
from pathlib import Path
from typing import Any, cast

import pytest
from sqlalchemy import select
from sqlalchemy.ext.asyncio import AsyncEngine, async_sessionmaker

from code_memory.db_models.registry import (
    CodeChunk,
    IndexingRun,
    Project,
    Repository,
    RepositoryBranch,
)
from code_memory.indexing import (
    BranchMismatchError,
    LocalPathUnavailableError,
    UnsupportedBranchError,
)
from code_memory.indexing.chunker import DEFAULT_CHUNK_LINES, chunk_file, embed_text
from code_memory.indexing.discovery import discover_files
from code_memory.indexing.repository_indexer import (
    REASON_SYNC_FAILED,
    RepositoryIndexer,
)
from code_memory.registry import (
    BranchRegistryService,
    ProjectRegistryService,
    RepositoryRegistryService,
)
from code_memory.sync.writepath import (
    UPSERT_FAILED,
    QdrantSyncService,
    SyncFailure,
    SyncSummary,
    VectorRecord,
)


class FakeSync:
    """Records synced records; optionally fails every upsert."""

    def __init__(self, fail: bool = False) -> None:
        self.records: list[VectorRecord] = []
        self.calls: list[str] = []
        self.record_counts: list[int] = []
        self._fail = fail

    async def sync_records(
        self,
        collection: str,
        records: Sequence[VectorRecord],
        *,
        skip_existing: bool = False,
    ) -> SyncSummary:
        self.calls.append(collection)
        self.record_counts.append(len(records))
        self.records.extend(records)
        if self._fail:
            return SyncSummary(
                synced=0,
                skipped=0,
                failed=len(records),
                failures=tuple(
                    SyncFailure(
                        collection=collection,
                        record_id=record.id,
                        stage=UPSERT_FAILED,
                        error_type="FakeSync",
                    )
                    for record in records
                ),
            )
        return SyncSummary(synced=len(records), skipped=0, failed=0)


async def _git_async(root: Path, *arguments: str) -> str:
    process = await asyncio.create_subprocess_exec(
        "git",
        "-C",
        str(root),
        *arguments,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE,
    )
    stdout, stderr = await process.communicate()
    if process.returncode != 0:
        raise AssertionError(stderr.decode("utf-8", errors="replace").strip())
    return stdout.decode("utf-8").strip()


async def _make_repo(root: Path, files: dict[str, str], branch: str = "main") -> str:
    """Initialise a repository and commit ``files``; returns the head SHA."""
    await _git_async(root, "init", "-q", "-b", branch)
    await _git_async(root, "config", "user.email", "test@example.com")
    await _git_async(root, "config", "user.name", "Test")
    for name, content in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
    await _git_async(root, "add", "-A")
    await _git_async(root, "commit", "-q", "-m", "initial")
    return await _git_async(root, "rev-parse", "HEAD")


@pytest.fixture
async def indexed(db_engine: AsyncEngine) -> tuple[Project, Repository]:
    projects = ProjectRegistryService(db_engine)
    repositories = RepositoryRegistryService(db_engine)
    project = await projects.create_project(slug="slice", display_name="Slice")
    repository = await repositories.register_repository(
        project.id, "https://github.com/example/slice.git", name="slice"
    )
    return project, repository


def _sessions(engine: AsyncEngine) -> async_sessionmaker:
    return async_sessionmaker(engine, expire_on_commit=False)


def _indexer(
    engine: AsyncEngine,
    sync: FakeSync,
    workspace_root: str,
    *,
    batch_size: int = 8,
    chunk_lines: int = DEFAULT_CHUNK_LINES,
) -> RepositoryIndexer:
    return RepositoryIndexer(
        engine,
        sync=cast(QdrantSyncService, sync),
        collection="code_chunks",
        workspace_root=workspace_root,
        batch_size=batch_size,
        chunk_lines=chunk_lines,
    )


async def _register_with_local_path(engine: AsyncEngine, root: Path) -> tuple[Project, Repository]:
    projects = ProjectRegistryService(engine)
    repositories = RepositoryRegistryService(engine, workspace_root=str(root))
    project = await projects.create_project(slug="slice", display_name="Slice")
    repository = await repositories.register_repository(
        project.id,
        "https://github.com/example/slice.git",
        name="slice",
        local_path=str(root),
    )
    return project, repository


# ---------------------------------------------------------------------------
# Discovery and chunking
# ---------------------------------------------------------------------------


def test_discovery_is_deterministic_and_skips_unsupported(tmp_path: Path) -> None:
    (tmp_path / "b.py").write_text("print(1)\n", encoding="utf-8")
    (tmp_path / "a.py").write_text("print(2)\n", encoding="utf-8")
    (tmp_path / "notes.txt").write_text("docs only\n", encoding="utf-8")
    (tmp_path / "empty.py").write_text("", encoding="utf-8")
    (tmp_path / ".git").mkdir()
    (tmp_path / ".git" / "config").write_text("[core]\n", encoding="utf-8")
    nested = tmp_path / "pkg"
    nested.mkdir()
    (nested / "mod.py").write_text("x = 1\n", encoding="utf-8")

    result = discover_files(tmp_path)

    assert [item.path for item in result.files] == ["a.py", "b.py", "pkg/mod.py"]
    assert result.truncated is False
    assert {item.reason for item in result.skipped} == {"unsupported_extension", "empty"}


def test_discovery_reports_truncation(tmp_path: Path) -> None:
    for index in range(4):
        (tmp_path / f"m{index}.py").write_text("x = 1\n", encoding="utf-8")

    result = discover_files(tmp_path, max_files=2)

    assert result.truncated is True
    assert len(result.files) == 2


def test_discovery_rejects_symlinked_files(tmp_path: Path) -> None:
    (tmp_path / "real.py").write_text("x = 1\n", encoding="utf-8")
    outside = tmp_path.parent / "outside.py"
    outside.write_text("y = 2\n", encoding="utf-8")
    (tmp_path / "link.py").symlink_to(outside)

    result = discover_files(tmp_path)

    assert [item.path for item in result.files] == ["real.py"]
    assert [(item.path, item.reason) for item in result.skipped] == [("link.py", "symlink")]


def test_discovery_rejects_broken_symlinks(tmp_path: Path) -> None:
    (tmp_path / "broken.py").symlink_to(tmp_path / "missing.py")

    result = discover_files(tmp_path)

    assert result.files == ()
    assert [(item.path, item.reason) for item in result.skipped] == [("broken.py", "symlink")]


def test_discovery_does_not_descend_into_symlinked_directories(tmp_path: Path) -> None:
    outside = tmp_path.parent / "outside-dir"
    outside.mkdir()
    (outside / "mod.py").write_text("x = 1\n", encoding="utf-8")
    (tmp_path / "link").symlink_to(outside, target_is_directory=True)

    result = discover_files(tmp_path)

    assert result.files == ()


def test_chunker_produces_non_overlapping_windows() -> None:
    content = "\n".join(f"line {index}" for index in range(1, DEFAULT_CHUNK_LINES * 2 + 1))

    result = chunk_file(content, file_path="src/app.py", language="python", chunk_lines=80)

    assert result.truncated is False
    assert [draft.start_line for draft in result.drafts] == [1, 81]
    assert [draft.end_line for draft in result.drafts] == [80, 160]
    assert result.drafts[0].content.startswith("line 1")
    assert embed_text(result.drafts[0]).startswith("src/app.py:1-80\n")


def test_chunker_skips_whitespace_only_and_caps_output() -> None:
    content = "\n" * 20 + "real\n" + "\n" * 400

    result = chunk_file(content, file_path="src/app.py", language="python", chunk_lines=80)

    assert result.truncated is False
    assert len(result.drafts) == 1
    assert result.drafts[0].content.strip() == "real"


def test_chunker_reports_truncation_when_capped() -> None:
    content = "\n".join(f"line {index}" for index in range(1, 11))

    result = chunk_file(
        content, file_path="src/app.py", language="python", chunk_lines=2, max_chunks=4
    )

    assert result.truncated is True
    assert len(result.drafts) == 4
    assert result.drafts[-1].end_line == 8


def test_chunker_is_not_truncated_when_cap_matches_content() -> None:
    content = "\n".join(f"line {index}" for index in range(1, 5))

    result = chunk_file(
        content, file_path="src/app.py", language="python", chunk_lines=2, max_chunks=2
    )

    assert result.truncated is False
    assert len(result.drafts) == 2


# ---------------------------------------------------------------------------
# Indexing
# ---------------------------------------------------------------------------


async def test_index_persists_chunks_and_marks_run_succeeded(
    db_engine: AsyncEngine, tmp_path: Path
) -> None:
    checkout = tmp_path / "repo"
    checkout.mkdir()
    head = await _make_repo(
        checkout,
        {
            "src/app.py": "def main():\n    return 0\n",
            "notes.txt": "scratch\n",
        },
    )
    project, repository = await _register_with_local_path(db_engine, checkout)
    sync = FakeSync()

    result = await _indexer(db_engine, sync, str(tmp_path)).index(project.id, repository.id)

    assert result.run_status == "succeeded"
    assert result.commit_sha == head
    assert result.branch == "main"
    assert result.files_indexed == 1
    assert result.chunks_persisted == result.vectors_synced == 1
    assert result.failures == ()
    assert result.skipped_reasons == {"unsupported_extension": 1}

    async with _sessions(db_engine)() as session:
        chunks = list((await session.execute(select(CodeChunk))).scalars())
        run = list((await session.execute(select(IndexingRun))).scalars())

    assert len(chunks) == 1
    assert chunks[0].file_path == "src/app.py"
    assert chunks[0].commit_sha == head
    assert chunks[0].language == "python"
    assert run[0].status == "succeeded"
    assert run[0].files_indexed == 1
    assert run[0].chunks_total == 1
    assert len(sync.records) == 1
    assert sync.records[0].payload["project_id"] == str(project.id)
    assert sync.records[0].payload["repository_id"] == str(repository.id)
    assert sync.records[0].payload["commit_sha"] == head


async def test_explicit_branch_is_recorded_with_current_head(
    db_engine: AsyncEngine, tmp_path: Path
) -> None:
    checkout = tmp_path / "repo"
    checkout.mkdir()
    head = await _make_repo(checkout, {"src/app.py": "x = 1\n"})
    project, repository = await _register_with_local_path(db_engine, checkout)

    result = await _indexer(db_engine, FakeSync(), str(tmp_path)).index(
        project.id, repository.id, branch="main"
    )

    assert result.branch == "main"
    assert result.commit_sha == head

    branches = BranchRegistryService(db_engine)
    listed = await branches.list_branches(project.id, repository.id)
    assert [branch.branch_name for branch in listed] == ["main"]
    assert listed[0].head_commit_sha == head


async def test_branch_mismatch_creates_no_run_and_no_chunks(
    db_engine: AsyncEngine, tmp_path: Path
) -> None:
    checkout = tmp_path / "repo"
    checkout.mkdir()
    await _make_repo(checkout, {"src/app.py": "x = 1\n"})
    project, repository = await _register_with_local_path(db_engine, checkout)

    with pytest.raises(BranchMismatchError) as error:
        await _indexer(db_engine, FakeSync(), str(tmp_path)).index(
            project.id, repository.id, branch="feature/index"
        )

    assert error.value.requested == "feature/index"
    assert error.value.current == "main"
    assert error.value.code == "branch_mismatch"

    async with _sessions(db_engine)() as session:
        runs = list((await session.execute(select(IndexingRun))).scalars())
        chunks = list((await session.execute(select(CodeChunk))).scalars())
        branches = list((await session.execute(select(RepositoryBranch))).scalars())

    assert runs == []
    assert chunks == []
    assert branches == []


async def test_sync_failure_marks_run_failed_and_keeps_chunks(
    db_engine: AsyncEngine, tmp_path: Path
) -> None:
    checkout = tmp_path / "repo"
    checkout.mkdir()
    await _make_repo(checkout, {"src/app.py": "x = 1\n"})
    project, repository = await _register_with_local_path(db_engine, checkout)

    result = await _indexer(db_engine, FakeSync(fail=True), str(tmp_path)).index(
        project.id, repository.id
    )

    assert result.run_status == "failed"
    assert result.vectors_synced == 0
    assert [failure.scope for failure in result.failures] == ["sync"]
    assert [failure.reason for failure in result.failures] == [REASON_SYNC_FAILED]
    assert result.failures[0].stage == UPSERT_FAILED

    async with _sessions(db_engine)() as session:
        chunks = list((await session.execute(select(CodeChunk))).scalars())
        run = list((await session.execute(select(IndexingRun))).scalars())

    assert len(chunks) == 1  # PostgreSQL first: the row survives a failed sync
    assert run[0].status == "failed"


async def test_unreadable_file_is_reported_not_silent(
    db_engine: AsyncEngine, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    checkout = tmp_path / "repo"
    checkout.mkdir()
    await _make_repo(checkout, {"src/app.py": "x = 1\n"})
    project, repository = await _register_with_local_path(db_engine, checkout)

    import code_memory.indexing.repository_indexer as module

    monkeypatch.setattr(module, "read_text", lambda path: None)

    result = await _indexer(db_engine, FakeSync(), str(tmp_path)).index(project.id, repository.id)

    assert result.run_status == "failed"
    assert [failure.reason for failure in result.failures] == ["unreadable"]
    assert result.chunks_persisted == 0


async def test_batch_size_splits_sync_calls(db_engine: AsyncEngine, tmp_path: Path) -> None:
    checkout = tmp_path / "repo"
    checkout.mkdir()
    await _make_repo(
        checkout,
        {"a.py": "a = 1\n", "b.py": "b = 2\n", "c.py": "c = 3\n"},
    )
    project, repository = await _register_with_local_path(db_engine, checkout)
    sync = FakeSync()

    result = await _indexer(db_engine, sync, str(tmp_path), batch_size=2).index(
        project.id, repository.id
    )

    assert result.run_status == "succeeded"
    assert result.chunks_persisted == 3
    assert len(sync.calls) == 2


async def test_batch_boundary_splits_within_one_file(
    db_engine: AsyncEngine, tmp_path: Path
) -> None:
    checkout = tmp_path / "repo"
    checkout.mkdir()
    content = "\n".join(f"line {index}" for index in range(1, 21))
    await _make_repo(checkout, {"src/big.py": content})
    project, repository = await _register_with_local_path(db_engine, checkout)
    sync = FakeSync()

    result = await _indexer(db_engine, sync, str(tmp_path), batch_size=3, chunk_lines=2).index(
        project.id, repository.id
    )

    assert result.run_status == "succeeded"
    assert result.files_indexed == 1
    assert result.chunks_persisted == 10
    assert result.vectors_synced == 10
    assert sync.record_counts == [3, 3, 3, 1]

    async with _sessions(db_engine)() as session:
        chunks = list(
            (await session.execute(select(CodeChunk).order_by(CodeChunk.ordinal))).scalars()
        )

    assert [chunk.ordinal for chunk in chunks] == list(range(10))
    assert all(chunk.file_path == "src/big.py" for chunk in chunks)


async def test_chunk_cap_truncation_marks_run_failed(
    db_engine: AsyncEngine, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    checkout = tmp_path / "repo"
    checkout.mkdir()
    content = "\n".join(f"line {index}" for index in range(1, 21))
    await _make_repo(checkout, {"src/big.py": content})
    project, repository = await _register_with_local_path(db_engine, checkout)

    import code_memory.indexing.repository_indexer as module

    def capped(content: str, **kwargs: Any) -> Any:
        kwargs.pop("chunk_lines", None)
        kwargs.pop("max_chunks", None)
        return chunk_file(content, chunk_lines=2, max_chunks=4, **kwargs)

    monkeypatch.setattr(module, "chunk_file", capped)

    result = await _indexer(db_engine, FakeSync(), str(tmp_path)).index(project.id, repository.id)

    assert result.run_status == "failed"
    assert result.truncated is True
    assert result.files_indexed == 1
    assert result.chunks_persisted == 4
    assert result.failures == ()

    async with _sessions(db_engine)() as session:
        run = list((await session.execute(select(IndexingRun))).scalars())

    assert run[0].status == "failed"
    assert run[0].error_message is not None
    assert "per-file chunk limit" in run[0].error_message


async def test_missing_local_path_is_structured(
    db_engine: AsyncEngine, indexed: tuple[Project, Repository]
) -> None:
    project, repository = indexed

    with pytest.raises(LocalPathUnavailableError):
        await _indexer(db_engine, FakeSync(), str(uuid.uuid4())).index(project.id, repository.id)


async def test_detached_head_requires_explicit_branch(
    db_engine: AsyncEngine, tmp_path: Path
) -> None:
    checkout = tmp_path / "repo"
    checkout.mkdir()
    await _make_repo(checkout, {"src/app.py": "x = 1\n"})
    await _git_async(checkout, "checkout", "--detach", "HEAD")
    project, repository = await _register_with_local_path(db_engine, checkout)

    with pytest.raises(UnsupportedBranchError):
        await _indexer(db_engine, FakeSync(), str(tmp_path)).index(project.id, repository.id)


async def test_detached_head_with_explicit_branch_is_structured(
    db_engine: AsyncEngine, tmp_path: Path
) -> None:
    checkout = tmp_path / "repo"
    checkout.mkdir()
    await _make_repo(checkout, {"src/app.py": "x = 1\n"})
    await _git_async(checkout, "checkout", "--detach", "HEAD")
    project, repository = await _register_with_local_path(db_engine, checkout)

    with pytest.raises(UnsupportedBranchError):
        await _indexer(db_engine, FakeSync(), str(tmp_path)).index(
            project.id, repository.id, branch="main"
        )


# ---------------------------------------------------------------------------
# Branch head provenance across re-indexing
# ---------------------------------------------------------------------------


async def test_reindex_updates_branch_head_without_duplicate(
    db_engine: AsyncEngine, tmp_path: Path
) -> None:
    checkout = tmp_path / "repo"
    checkout.mkdir()
    first_head = await _make_repo(checkout, {"src/app.py": "x = 1\n"})
    project, repository = await _register_with_local_path(db_engine, checkout)

    first = await _indexer(db_engine, FakeSync(), str(tmp_path)).index(project.id, repository.id)
    assert first.run_status == "succeeded"
    assert first.commit_sha == first_head

    async with _sessions(db_engine)() as session:
        branch = (await session.execute(select(RepositoryBranch))).scalar_one()
    assert branch.branch_name == "main"
    assert branch.is_default is True
    assert branch.head_commit_sha == first_head
    branch_id = branch.id

    (checkout / "src" / "app.py").write_text("x = 2\n", encoding="utf-8")
    await _git_async(checkout, "add", "-A")
    await _git_async(checkout, "commit", "-q", "-m", "second")
    second_head = await _git_async(checkout, "rev-parse", "HEAD")

    second = await _indexer(db_engine, FakeSync(), str(tmp_path)).index(project.id, repository.id)
    assert second.run_status == "succeeded"
    assert second.commit_sha == second_head

    async with _sessions(db_engine)() as session:
        branches = list((await session.execute(select(RepositoryBranch))).scalars())
        runs = {str(run.id): run for run in (await session.execute(select(IndexingRun))).scalars()}
        chunks = list((await session.execute(select(CodeChunk))).scalars())

    assert len(branches) == 1
    assert branches[0].id == branch_id
    assert branches[0].branch_name == "main"
    assert branches[0].is_default is True
    assert branches[0].head_commit_sha == second_head

    assert len(runs) == 2
    assert runs[first.run_id].commit_sha == first_head
    assert runs[second.run_id].commit_sha == second_head

    first_chunks = [chunk for chunk in chunks if chunk.commit_sha == first_head]
    second_chunks = [chunk for chunk in chunks if chunk.commit_sha == second_head]
    assert len(first_chunks) == 1
    assert first_chunks[0].branch_id == branch_id
    assert len(second_chunks) == 1
    assert second_chunks[0].branch_id == branch_id


async def test_reindex_same_head_leaves_branch_unchanged(
    db_engine: AsyncEngine, tmp_path: Path
) -> None:
    checkout = tmp_path / "repo"
    checkout.mkdir()
    head = await _make_repo(checkout, {"src/app.py": "x = 1\n"})
    project, repository = await _register_with_local_path(db_engine, checkout)

    first = await _indexer(db_engine, FakeSync(), str(tmp_path)).index(project.id, repository.id)
    assert first.run_status == "succeeded"

    async with _sessions(db_engine)() as session:
        branch = (await session.execute(select(RepositoryBranch))).scalar_one()
    original_updated_at = branch.updated_at

    second = await _indexer(db_engine, FakeSync(), str(tmp_path)).index(project.id, repository.id)
    assert second.run_status == "succeeded"

    async with _sessions(db_engine)() as session:
        branches = list((await session.execute(select(RepositoryBranch))).scalars())

    assert len(branches) == 1
    assert branches[0].head_commit_sha == head
    assert branches[0].updated_at == original_updated_at
