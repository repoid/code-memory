class SearchError(Exception):
    """Base class for structured retrieval errors.

    Messages carry the failure category only, never connection strings, driver
    exceptions, or another project's scope (ownership-and-isolation.md).
    """

    def __init__(self, message: str) -> None:
        super().__init__(message)


class InvalidSearchQueryError(SearchError):
    """The search query is empty or too long to embed."""

    def __init__(self, reason: str) -> None:
        super().__init__(f"invalid search query: {reason}")
        self.reason = reason


class InvalidSearchLimitError(SearchError):
    """The requested result limit is outside the supported range."""

    def __init__(self, reason: str) -> None:
        super().__init__(f"invalid search limit: {reason}")
        self.reason = reason


class SearchScopeError(SearchError):
    """The asserted scope cannot be resolved inside the project."""

    def __init__(self, reason: str) -> None:
        super().__init__(f"search scope unavailable: {reason}")
        self.reason = reason


class VectorQueryError(SearchError):
    """The vector query failed before PostgreSQL resolution could run."""

    def __init__(self, reason: str, error_type: str) -> None:
        super().__init__(f"vector query failed: {reason}")
        self.error_type = error_type
