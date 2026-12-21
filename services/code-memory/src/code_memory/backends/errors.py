"""Normalized errors for every vector backend.

Provider-specific exceptions are mapped into this hierarchy at the adapter
boundary so callers see one error vocabulary regardless of backend. Every
subclass carries the collection, the affected record ids, and the stage at
which the failure occurred, so diagnostics never depend on the provider.
"""

from collections.abc import Sequence
from dataclasses import dataclass
from uuid import UUID


@dataclass(frozen=True)
class ErrorContext:
    """Where and when a backend failure happened."""

    collection: str
    record_ids: tuple[UUID, ...] = ()
    stage: str = ""


class VectorStoreError(RuntimeError):
    """Base class for all vector-backend failures."""

    def __init__(
        self,
        message: str,
        *,
        collection: str = "",
        record_ids: Sequence[UUID] = (),
        stage: str = "",
    ) -> None:
        super().__init__(message)
        self.collection = collection
        self.record_ids = tuple(record_ids)
        self.stage = stage

    @property
    def context(self) -> ErrorContext:
        return ErrorContext(collection=self.collection, record_ids=self.record_ids, stage=self.stage)


class BackendUnavailable(VectorStoreError):
    """The backend could not be reached or is not healthy."""


class CollectionConfigError(VectorStoreError):
    """An existing collection does not match the required vector configuration."""


class CapabilityError(VectorStoreError):
    """The backend does not support the requested mandatory or optional capability."""


class SyncError(VectorStoreError):
    """A write, delete, or read operation failed against the backend."""


class ConfigError(VectorStoreError):
    """Backend selection or tuning configuration is invalid."""