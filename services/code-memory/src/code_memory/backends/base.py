"""Provider-independent vector-backend contract.

This is the portable compatibility layer: the operations and semantic
guarantees every backend must satisfy so that one deployment can run against a
different vector store without changing behaviour. Optional capabilities extend
this contract and never replace it; an unsupported mandatory capability raises
:class:`~code_memory.backends.errors.CapabilityError` instead of downgrading.

The contract mirrors the shape of :class:`code_memory.embeddings.base.EmbeddingProvider`:
a small abstract surface, concrete async context-manager helpers, and normalized
data types shared by every adapter.
"""

from abc import ABC, abstractmethod
from collections.abc import Sequence
from dataclasses import dataclass, field
from types import TracebackType
from typing import Literal, Self
from uuid import UUID

from code_memory.backends.capabilities import BackendCapabilities
from code_memory.backends.errors import CapabilityError
from code_memory.backends.tuning import TuningReport

Distance = Literal["cosine", "euclid", "dot", "manhattan"]


@dataclass(frozen=True)
class VectorRecord:
    """One embeddable row: its UUID, the text to embed, and scope payload."""

    id: UUID
    text: str
    payload: dict[str, object] = field(default_factory=dict)


@dataclass(frozen=True)
class VectorPoint:
    """An already-embedded record ready for the backend to write."""

    id: UUID
    vector: Sequence[float]
    payload: dict[str, object] = field(default_factory=dict)


@dataclass(frozen=True)
class RetrievedPoint:
    """A point read back from a backend, with its vector when requested."""

    id: UUID
    vector: Sequence[float] | None
    payload: dict[str, object] = field(default_factory=dict)


@dataclass(frozen=True)
class FilterCondition:
    """One metadata filter condition.

    ``value`` selects an exact match; ``values`` selects any-of. The two are
    mutually exclusive, which keeps the expression translatable across
    backends with very different filter syntaxes.
    """

    key: str
    value: object | None = None
    values: tuple[object, ...] = ()

    def __post_init__(self) -> None:
        if self.value is None and not self.values:
            raise ValueError("FilterCondition requires either 'value' or 'values'")
        if self.value is not None and self.values:
            raise ValueError("FilterCondition accepts either 'value' or 'values', not both")


@dataclass(frozen=True)
class Filter:
    """A conjunction of conditions, always required for scope isolation."""

    must: tuple[FilterCondition, ...] = ()


@dataclass(frozen=True)
class SearchHit:
    """One normalized search result, independent of backend response shape."""

    id: UUID
    score: float
    payload: dict[str, object] = field(default_factory=dict)


@dataclass(frozen=True)
class BatchOp:
    """One batched operation: upsert points, or delete ids."""

    kind: Literal["upsert", "delete"]
    points: tuple[VectorPoint, ...] = ()
    ids: tuple[UUID, ...] = ()


@dataclass(frozen=True)
class BatchResult:
    """Outcome of a batch operation, including per-record fallback results."""

    succeeded: int
    failed: int
    failures: tuple[tuple[UUID, str], ...] = ()


class VectorStoreBackend(ABC):
    """Mandatory contract every vector backend implements.

    PostgreSQL remains authoritative for ownership and snapshot membership
    (OD-8). A backend executes writes and reads; it never decides membership.
    The write ordering is PG-first: callers commit the metadata row before
    handing the point here, and nothing rolls back on failure.
    """

    #: Tuning resolution outcome, set by the factory. ``None`` until configured.
    tuning_report: TuningReport | None = None

    @property
    @abstractmethod
    def name(self) -> str:
        """Backend identifier, e.g. ``qdrant``."""

    @abstractmethod
    def capabilities(self) -> BackendCapabilities:
        """Declared capability descriptor for this backend."""

    def require(self, capability: str) -> None:
        """Raise :class:`CapabilityError` when the backend lacks ``capability``."""
        if not self.capabilities().supports(capability):
            raise CapabilityError(
                f"Backend {self.name!r} does not support mandatory capability {capability!r}"
            )

    def tuning_mappings(self) -> dict[str, dict[str, object]]:
        """Implemented tuning profile-name to knob mappings for this backend.

        An empty result means no profile has been measured for this backend, so
        selecting ``native_tuned`` fails clearly instead of silently no-oping.
        """
        return {}

    @abstractmethod
    async def initialize(self) -> None:
        """Establish the client. Idempotent."""

    @abstractmethod
    async def health(self) -> dict[str, object]:
        """Reachability plus configured collection status. Never creates."""

    @abstractmethod
    async def ensure_collection(
        self, name: str, *, dimensions: int, distance: Distance
    ) -> bool:
        """Create or validate a collection. Returns True when created.

        An existing collection whose vector configuration differs raises
        :class:`~code_memory.backends.errors.CollectionConfigError`.
        """

    @abstractmethod
    async def upsert(self, collection: str, points: Sequence[VectorPoint]) -> int:
        """Idempotent upsert by id. Returns the number written."""

    @abstractmethod
    async def delete(self, collection: str, ids: Sequence[UUID]) -> int:
        """Idempotent delete by id. Returns the number deleted."""

    @abstractmethod
    async def get_by_ids(
        self, collection: str, ids: Sequence[UUID], *, with_vectors: bool = True
    ) -> list[RetrievedPoint]:
        """Retrieve points by id, including vector values when requested.

        Required for migration transfer without re-embedding.
        """

    @abstractmethod
    async def existing_ids(self, collection: str, ids: Sequence[UUID]) -> set[UUID]:
        """Which of ``ids`` already exist. Used by skip-existing writes."""

    @abstractmethod
    async def batch(self, collection: str, ops: Sequence[BatchOp]) -> BatchResult:
        """Batched upsert/delete where supported, with per-record fallback."""

    @abstractmethod
    async def search(
        self,
        collection: str,
        vector: Sequence[float],
        filters: Filter,
        *,
        limit: int,
        with_payload: bool = False,
    ) -> list[SearchHit]:
        """Dense ANN search with metadata filtering."""

    @abstractmethod
    async def collection_info(self, collection: str) -> dict[str, object]:
        """Name, dimensions, distance, point count, and index status."""

    @abstractmethod
    async def close(self) -> None:
        """Release resources. Idempotent."""

    async def __aenter__(self) -> Self:
        await self.initialize()
        return self

    async def __aexit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        tb: TracebackType | None,
    ) -> None:
        await self.close()