"""Repository indexing orchestration for the indexing demo slice.

One call indexes one repository of one project into PostgreSQL and Qdrant:
resolve git metadata, resolve or register the branch row, open an indexing run,
discover and chunk files, persist chunks, then embed and upsert through the
existing write-path service. PostgreSQL stays authoritative throughout: chunks
are committed before their vectors exist, and a failed sync leaves the run
``failed`` while the committed rows stay available for reconciliation
(uuid-qdrant-contract.md §3, §5).
"""

import asyncio
import hashlib
import logging
import time
import uuid
from collections import Counter
from collections.abc import Sequence
from dataclasses import dataclass
from pathlib import Path

from sqlalchemy.ext.asyncio import AsyncEngine

from code_memory.db_models.registry import RepositoryBranch
from code_memory.indexing.chunker import (
    CHUNK_KIND,
    DEFAULT_CHUNK_LINES,
    chunk_file,
    embed_text,
)
from code_memory.indexing.chunks import ChunkInput, CodeChunkService
from code_memory.indexing.discovery import (
    DEFAULT_MAX_FILE_BYTES,
    REASON_OUTSIDE_ROOT,
    discover_files,
    is_within_root,
    read_text,
)
from code_memory.indexing.errors import (
    BranchMismatchError,
    GitRepositoryError,
    LocalPathUnavailableError,
    UnsupportedBranchError,
)
from code_memory.indexing.runs import IndexingRunService
from code_memory.registry.branches import BranchRegistryService
from code_memory.registry.repositories import DEFAULT_WORKSPACE_ROOT, RepositoryRegistryService
from code_memory.sync.writepath import QdrantSyncService, VectorRecord

logger = logging.getLogger(__name__)

GIT_TIMEOUT_SECONDS = 30.0
MAX_REPORTED_FAILURES = 20

REASON_UNREADABLE = "unreadable"
REASON_NO_INDEXABLE_CONTENT = "no_indexable_content"
REASON_SYNC_FAILED = "sync_failed"


@dataclass(frozen=True, slots=True)
class _CheckoutOutcome:
    """Internal result of walking and chunking one checkout."""

    files_discovered: int
    files_indexed: int
    chunks_persisted: int
    vectors_synced: int
    truncated: bool
    truncated_files: int
    discovery_truncated: bool
    skipped_reasons: Counter[str]
    failures: list[IndexFailure]


@dataclass(frozen=True, slots=True)
class IndexFailure:
    """One accounted failure or skip, safe to return to a caller."""

    scope: str
    reason: str
    path: str | None = None
    record_id: str | None = None
    stage: str | None = None

    def as_dict(self) -> dict[str, object]:
        payload: dict[str, object] = {"scope": self.scope, "reason": self.reason}
        if self.path is not None:
            payload["path"] = self.path
        if self.record_id is not None:
            payload["record_id"] = self.record_id
        if self.stage is not None:
            payload["stage"] = self.stage
        return payload


@dataclass(frozen=True, slots=True)
class IndexResult:
    """Outcome of one indexing run, including every accounted failure."""

    project_id: str
    repository_id: str
    repository_name: str
    branch: str
    commit_sha: str
    run_id: str
    run_status: str
    files_discovered: int
    files_indexed: int
    files_skipped: int
    chunks_persisted: int
    vectors_synced: int
    truncated: bool
    skipped_reasons: dict[str, int]
    failures: tuple[IndexFailure, ...]
    failures_total: int
    elapsed_ms: int

    def as_dict(self) -> dict[str, object]:
        return {
            "project_id": self.project_id,
            "repository_id": self.repository_id,
            "repository_name": self.repository_name,
            "branch": self.branch,
            "commit_sha": self.commit_sha,
            "run_id": self.run_id,
            "run_status": self.run_status,
            "files_discovered": self.files_discovered,
            "files_indexed": self.files_indexed,
            "files_skipped": self.files_skipped,
            "chunks_persisted": self.chunks_persisted,
            "vectors_synced": self.vectors_synced,
            "truncated": self.truncated,
            "skipped_reasons": self.skipped_reasons,
            "failures": [failure.as_dict() for failure in self.failures],
            "failures_total": self.failures_total,
            "elapsed_ms": self.elapsed_ms,
        }


class RepositoryIndexer:
    """Index one repository checkout into the shared ``code_chunks`` collection.

    The indexer owns no state beyond its configuration, so a caller may build one
    per request. Every step is scoped by ``(project_id, repository_id)`` and
    delegates persistence to the existing registry, run, chunk and write-path
    services, which never surface raw driver exceptions.
    """

    def __init__(
        self,
        engine: AsyncEngine,
        *,
        sync: QdrantSyncService,
        collection: str,
        workspace_root: str = DEFAULT_WORKSPACE_ROOT,
        chunk_lines: int = DEFAULT_CHUNK_LINES,
        max_file_bytes: int = DEFAULT_MAX_FILE_BYTES,
        batch_size: int = 8,
    ) -> None:
        self._engine = engine
        self._sync = sync
        self._collection = collection
        self._workspace_root = workspace_root
        self._chunk_lines = chunk_lines
        self._max_file_bytes = max_file_bytes
        self._batch_size = max(1, batch_size)

    async def index(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        *,
        branch: str | None = None,
    ) -> IndexResult:
        started = time.monotonic()
        repositories = RepositoryRegistryService(self._engine, workspace_root=self._workspace_root)
        repository = await repositories.get_repository(project_id, repository_id)
        root = self._checkout_root(repository.local_path)
        commit_sha = await self._head_commit(root)
        branch_name = await self._resolve_branch_name(root, branch)
        branch_row = await self._resolve_branch(project_id, repository_id, branch_name, commit_sha)

        runs = IndexingRunService(self._engine)
        run = await runs.create_run(project_id, repository_id, branch_row.id, commit_sha)
        await runs.start_run(project_id, repository_id, run.id)

        try:
            outcome = await self._index_checkout(project_id, repository_id, run.id, root)
        except Exception:
            await self._fail_best_effort(project_id, repository_id, run.id)
            raise

        failures = list(outcome.failures)
        sync_failures = sum(1 for failure in failures if failure.scope == "sync")
        if not failures and not outcome.truncated:
            status = "succeeded"
            await runs.succeed_run(
                project_id,
                repository_id,
                run.id,
                files_total=outcome.files_discovered,
                files_indexed=outcome.files_indexed,
                chunks_total=outcome.chunks_persisted,
            )
        else:
            status = "failed"
            await runs.fail_run(
                project_id,
                repository_id,
                run.id,
                error_message=_incomplete_summary(outcome, len(failures), sync_failures),
            )

        elapsed_ms = int((time.monotonic() - started) * 1000)
        return IndexResult(
            project_id=str(project_id),
            repository_id=str(repository_id),
            repository_name=repository.name,
            branch=branch_row.branch_name,
            commit_sha=commit_sha,
            run_id=str(run.id),
            run_status=status,
            files_discovered=outcome.files_discovered,
            files_indexed=outcome.files_indexed,
            files_skipped=sum(outcome.skipped_reasons.values()),
            chunks_persisted=outcome.chunks_persisted,
            vectors_synced=outcome.vectors_synced,
            truncated=outcome.truncated,
            skipped_reasons=dict(outcome.skipped_reasons),
            failures=_bounded(failures, MAX_REPORTED_FAILURES),
            failures_total=len(failures),
            elapsed_ms=elapsed_ms,
        )

    async def _index_checkout(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        run_id: uuid.UUID,
        root: Path,
    ) -> _CheckoutOutcome:
        discovery = discover_files(root, max_file_bytes=self._max_file_bytes)
        skipped_reasons = Counter(item.reason for item in discovery.skipped)
        failures: list[IndexFailure] = []
        chunks = CodeChunkService(self._engine)
        pending: list[tuple[ChunkInput, str]] = []
        ordinal = 0
        files_indexed = 0
        chunks_persisted = 0
        vectors_synced = 0
        truncated_files = 0

        for item in discovery.files:
            target = root / item.path
            if not is_within_root(root, target):
                failures.append(
                    IndexFailure(scope="file", reason=REASON_OUTSIDE_ROOT, path=item.path)
                )
                continue
            content = read_text(target)
            if content is None:
                failures.append(
                    IndexFailure(scope="file", reason=REASON_UNREADABLE, path=item.path)
                )
                continue
            result = chunk_file(
                content,
                file_path=item.path,
                language=item.language,
                chunk_lines=self._chunk_lines,
            )
            if not result.drafts:
                skipped_reasons[REASON_NO_INDEXABLE_CONTENT] += 1
                continue
            if result.truncated:
                truncated_files += 1
            files_indexed += 1
            for draft in result.drafts:
                pending.append(
                    (
                        ChunkInput(
                            ordinal=ordinal,
                            file_path=draft.file_path,
                            chunk_kind=CHUNK_KIND,
                            start_line=draft.start_line,
                            end_line=draft.end_line,
                            content=draft.content,
                            content_hash=_content_hash(draft.content),
                            language=draft.language,
                        ),
                        embed_text(draft),
                    )
                )
                ordinal += 1
                if len(pending) >= self._batch_size:
                    persisted, synced, batch_failures = await self._flush(
                        chunks, project_id, repository_id, run_id, pending
                    )
                    chunks_persisted += persisted
                    vectors_synced += synced
                    failures.extend(batch_failures)
                    pending = []

        if pending:
            persisted, synced, batch_failures = await self._flush(
                chunks, project_id, repository_id, run_id, pending
            )
            chunks_persisted += persisted
            vectors_synced += synced
            failures.extend(batch_failures)

        return _CheckoutOutcome(
            files_discovered=len(discovery.files),
            files_indexed=files_indexed,
            chunks_persisted=chunks_persisted,
            vectors_synced=vectors_synced,
            truncated=discovery.truncated or truncated_files > 0,
            truncated_files=truncated_files,
            discovery_truncated=discovery.truncated,
            skipped_reasons=skipped_reasons,
            failures=failures,
        )

    async def _flush(
        self,
        chunks: CodeChunkService,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        run_id: uuid.UUID,
        pending: Sequence[tuple[ChunkInput, str]],
    ) -> tuple[int, int, list[IndexFailure]]:
        """Commit chunks, then embed and upsert them (contract §3, PostgreSQL first).

        A sync failure never rolls the committed chunks back; it is reported so the
        caller can mark the run failed and leave reconciliation the retry.
        """
        inputs = [item[0] for item in pending]
        created = await chunks.insert_chunks(project_id, repository_id, run_id, inputs)
        records = [
            VectorRecord(
                id=chunk.id,
                text=text,
                payload={
                    "project_id": str(project_id),
                    "repository_id": str(repository_id),
                    "branch_id": str(chunk.branch_id),
                    "commit_sha": chunk.commit_sha,
                    "file_path": chunk.file_path,
                    "language": chunk.language or "",
                    "content_hash": chunk.content_hash or "",
                },
            )
            for chunk, (_, text) in zip(created, pending, strict=True)
        ]
        summary = await self._sync.sync_records(self._collection, records)
        failures = [
            IndexFailure(
                scope="sync",
                reason=REASON_SYNC_FAILED,
                record_id=str(failure.record_id),
                stage=failure.stage,
            )
            for failure in summary.failures
        ]
        return len(created), summary.synced, failures

    async def _resolve_branch(
        self,
        project_id: uuid.UUID,
        repository_id: uuid.UUID,
        branch_name: str,
        commit_sha: str,
    ) -> RepositoryBranch:
        """Resolve the branch row for this checkout, keeping its head commit current.

        An existing branch keeps its ID, name and default flag; only its recorded
        head commit advances to the checkout's current HEAD, so re-indexing never
        duplicates or renames the branch and historical runs stay untouched.
        """
        branches = BranchRegistryService(self._engine)
        existing = await branches.list_branches(project_id, repository_id)
        for branch in existing:
            if branch.branch_name == branch_name:
                return await branches.update_head_commit(
                    project_id, repository_id, branch.id, head_commit_sha=commit_sha
                )
        return await branches.create_branch(
            project_id,
            repository_id,
            branch_name=branch_name,
            head_commit_sha=commit_sha,
            is_default=not existing,
        )

    def _checkout_root(self, local_path: str | None) -> Path:
        if not local_path:
            raise LocalPathUnavailableError("no local_path registered", local_path)
        root = Path(local_path)
        if not root.is_dir():
            raise LocalPathUnavailableError("local_path is not a directory", local_path)
        return root

    @staticmethod
    async def _head_commit(root: Path) -> str:
        return await _run_git(root, "rev-parse", "HEAD")

    @staticmethod
    async def _resolve_branch_name(root: Path, requested: str | None) -> str:
        """Validate ``requested`` against the checkout, returning the recorded name.

        Provenance is decided before any run is created: a detached HEAD cannot
        carry a named branch, and a named branch must be the checkout's current
        branch. Only branch names travel in the error, never a remote URL.
        """
        current = await _run_git(root, "rev-parse", "--abbrev-ref", "HEAD")
        detached = not current or current == "HEAD"
        if requested is None:
            if detached:
                raise UnsupportedBranchError("detached HEAD requires an explicit branch")
            return current
        if detached:
            raise UnsupportedBranchError(
                f"detached HEAD cannot be indexed under branch: {requested}"
            )
        if current != requested:
            raise BranchMismatchError(requested=requested, current=current)
        return current

    async def _fail_best_effort(
        self, project_id: uuid.UUID, repository_id: uuid.UUID, run_id: uuid.UUID
    ) -> None:
        """Never leave a handled failure with a permanently active run."""
        try:
            await IndexingRunService(self._engine).fail_run(
                project_id, repository_id, run_id, error_message="indexing interrupted"
            )
        except Exception as exc:  # noqa: BLE001 - the original failure still propagates
            logger.warning("Could not mark run %s failed: %s", run_id, type(exc).__name__)


async def _run_git(root: Path, *arguments: str) -> str:
    process = await asyncio.create_subprocess_exec(
        "git",
        "-C",
        str(root),
        *arguments,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE,
    )
    stdout, stderr = await asyncio.wait_for(process.communicate(), timeout=GIT_TIMEOUT_SECONDS)
    if process.returncode != 0:
        raise GitRepositoryError(_git_reason(stderr, process.returncode))
    return stdout.decode("utf-8", errors="replace").strip()


def _git_reason(stderr: bytes, returncode: int | None) -> str:
    message = stderr.decode("utf-8", errors="replace").strip().splitlines()
    detail = message[0][:200] if message else ""
    return f"{detail} (exit {returncode})" if detail else f"exit {returncode}"


def _content_hash(content: str) -> str:
    return hashlib.sha256(content.encode("utf-8")).hexdigest()


def _incomplete_summary(outcome: _CheckoutOutcome, total: int, sync_failures: int) -> str:
    """Build a credential-free reason for a failed run, naming every gap."""
    parts: list[str] = []
    if outcome.discovery_truncated:
        parts.append("discovery truncated at the max-files limit")
    if outcome.truncated_files:
        parts.append(f"{outcome.truncated_files} file(s) exceeded the per-file chunk limit")
    if total:
        parts.append(f"{total} failure(s)")
    if sync_failures:
        parts.append(f"{sync_failures} vector sync failure(s)")
    return "indexing incomplete: " + "; ".join(parts)


def _bounded(failures: list[IndexFailure], limit: int) -> tuple[IndexFailure, ...]:
    return tuple(failures[:limit])
