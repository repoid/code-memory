class DocumentationError(Exception):
    """Base class for structured documentation-persistence errors.

    Messages never contain secrets, raw database exceptions, or data owned by
    another project (data-model.md §2 project-context boundary).
    """


class DocumentationSourceNotFoundError(DocumentationError):
    """The source is unknown, or belongs to a different project/repository."""

    def __init__(self, source_id: object) -> None:
        super().__init__(f"unknown documentation source: {source_id}")
        self.source_id = source_id


class DocumentationChunkNotFoundError(DocumentationError):
    """The chunk is unknown, or belongs to a different source."""

    def __init__(self, chunk_id: object) -> None:
        super().__init__(f"unknown documentation chunk: {chunk_id}")
        self.chunk_id = chunk_id


class InvalidSourceInputError(DocumentationError):
    """A source input violates a field-level limit or format."""

    def __init__(self, reason: str) -> None:
        super().__init__(f"invalid documentation source: {reason}")
        self.reason = reason


class InvalidChunkInputError(DocumentationError):
    """A chunk input violates a field-level limit, format, or ordering rule."""

    def __init__(self, reason: str) -> None:
        super().__init__(f"invalid documentation chunk: {reason}")
        self.reason = reason


class SourceConflictError(DocumentationError):
    """The same content is already registered inside this scope (OQ-5 default).

    Enforced by the three partial unique indexes
    ``uq_documentation_sources_global_hash``, ``_project_hash`` and
    ``_repo_hash`` (data-model.md §7). A single composite index cannot express
    this: PostgreSQL default ``NULLS DISTINCT`` semantics would silently allow
    duplicates, so each scope carries its own unique index and the application
    surfaces the conflict instead of a raw database exception.
    """

    code = "source_conflict"

    def __init__(self, scope: str) -> None:
        super().__init__(f"documentation content already registered in {scope} scope")
        self.scope = scope


class ChunkConflictError(DocumentationError):
    """A uniqueness constraint rejected the chunk insert (duplicate ordinal)."""

    code = "chunk_conflict"

    def __init__(self, reason: str) -> None:
        super().__init__(f"documentation chunk insert conflicted: {reason}")
        self.reason = reason
