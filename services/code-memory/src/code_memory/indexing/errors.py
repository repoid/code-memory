class IndexingError(Exception):
    """Base class for structured indexing-persistence errors.

    Messages never contain secrets, raw database exceptions, or data owned by
    another project (data-model.md §2 project-context boundary).
    """

    def __init__(self, message: str) -> None:
        super().__init__(message)


class LocalPathUnavailableError(IndexingError):
    """The repository has no usable local checkout, or it is not readable.

    Identifies the failure category only: the stored path is echoed, never the
    contents of the directory or any driver error.
    """

    def __init__(self, reason: str, local_path: str | None = None) -> None:
        detail = f" ({local_path})" if local_path else ""
        super().__init__(f"repository local checkout unavailable: {reason}{detail}")
        self.reason = reason


class GitRepositoryError(IndexingError):
    """Git metadata could not be resolved for the checkout."""

    def __init__(self, reason: str) -> None:
        super().__init__(f"git metadata unavailable: {reason}")
        self.reason = reason


class UnsupportedBranchError(IndexingError):
    """The checkout cannot provide the requested branch."""

    def __init__(self, reason: str) -> None:
        super().__init__(f"branch not indexable: {reason}")
        self.reason = reason


class BranchMismatchError(IndexingError):
    """The requested branch disagrees with the checkout's current branch.

    Both names are branch identifiers only: no remote URL, credential or driver
    text is carried, so the message stays safe to return to a caller.
    """

    code = "branch_mismatch"

    def __init__(self, requested: str, current: str) -> None:
        super().__init__(f"requested branch does not match checkout: {requested} != {current}")
        self.requested = requested
        self.current = current


class InvalidRunInputError(IndexingError):
    """An indexing-run input violates a field-level limit or format."""


class RunNotFoundError(IndexingError):
    """The run is unknown, or belongs to a different repository/project."""

    def __init__(self, run_id: object) -> None:
        super().__init__(f"unknown indexing run: {run_id}")
        self.run_id = run_id


class ActiveRunExistsError(IndexingError):
    """An active run already exists for this (repository, branch).

    Enforced by the partial unique index ``uq_indexing_runs_active``: at most
    one pending/running run per branch (data-model.md §4).
    """

    code = "active_run_exists"

    def __init__(self, repository_id: object, branch_id: object) -> None:
        super().__init__(
            f"an active run already exists for repository {repository_id} branch {branch_id}"
        )
        self.repository_id = repository_id
        self.branch_id = branch_id


class InvalidRunTransitionError(IndexingError):
    """The requested lifecycle transition is not allowed from the current status."""

    def __init__(self, current_status: str, target_status: str) -> None:
        super().__init__(f"invalid run transition: {current_status} -> {target_status}")
        self.current_status = current_status
        self.target_status = target_status


class RunNotActiveError(IndexingError):
    """Chunk insertion requires the producing run to be pending or running."""

    def __init__(self, run_id: object, status: str) -> None:
        super().__init__(f"indexing run {run_id} is not active: {status}")
        self.run_id = run_id
        self.status = status


class ChunkNotFoundError(IndexingError):
    """The chunk is unknown, or belongs to a different repository/project."""

    def __init__(self, chunk_id: object) -> None:
        super().__init__(f"unknown code chunk: {chunk_id}")
        self.chunk_id = chunk_id


class InvalidChunkInputError(IndexingError):
    """A chunk input violates a field-level limit, format, or ordering rule."""

    def __init__(self, reason: str) -> None:
        super().__init__(f"invalid chunk input: {reason}")
        self.reason = reason


class ChunkConflictError(IndexingError):
    """A uniqueness constraint rejected the chunk insert (e.g. duplicate ordinal)."""

    code = "chunk_conflict"

    def __init__(self, reason: str) -> None:
        super().__init__(f"chunk insert conflicted: {reason}")
        self.reason = reason
