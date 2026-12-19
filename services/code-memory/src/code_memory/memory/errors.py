class MemoryError(Exception):
    """Base class for structured agent-memory persistence errors.

    Messages never contain secrets, raw database exceptions, or data owned by
    another project (data-model.md §2 project-context boundary).
    """


class MemoryNotFoundError(MemoryError):
    """The memory is unknown, expired, or outside the requested scope."""

    def __init__(self, memory_id: object) -> None:
        super().__init__(f"unknown agent memory: {memory_id}")
        self.memory_id = memory_id


class InvalidMemoryInputError(MemoryError):
    """A memory input violates a field-level limit or format."""

    def __init__(self, reason: str) -> None:
        super().__init__(f"invalid agent memory: {reason}")
        self.reason = reason


class InvalidMemoryScopeError(MemoryError):
    """The requested scope and ownership columns disagree.

    Mirrors ``ck_agent_memories_scope_ownership`` and
    ``ck_agent_memories_repo_implies_project`` (ownership-and-isolation.md) so
    a caller mistake surfaces as a structured error instead of a raw database
    exception: global memories carry no ownership columns, a project memory
    carries only its project, a repository memory always carries its project,
    and a session memory narrows but never widens.
    """

    def __init__(self, reason: str) -> None:
        super().__init__(f"invalid memory scope: {reason}")
        self.reason = reason


class MemoryPersistenceError(MemoryError):
    """The database rejected the row for a reason the service did not predict.

    Guarantees that raw database exceptions never escape this API.
    """
