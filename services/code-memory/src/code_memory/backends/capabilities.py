"""Backend capability descriptors.

A capability descriptor is data, not code: it declares what a backend supports
so configuration can be validated before the deployment starts. Mandatory
capabilities are the portable compatibility contract; optional capabilities
extend it and never replace it. An unsupported mandatory capability fails
validation instead of silently downgrading.
"""

from dataclasses import dataclass, field
from typing import Literal

Distance = Literal["cosine", "euclid", "dot", "manhattan"]

MANDATORY_CAPABILITIES: tuple[str, ...] = (
    "dense_search",
    "metadata_filtering",
    "crud",
    "get_by_ids_with_vectors",
    "batch_interface",
)

OPTIONAL_CAPABILITIES: tuple[str, ...] = (
    "partial_update",
    "sparse_vectors",
    "hybrid_search",
    "full_text_search",
    "quantization",
    "advanced_ranking",
    "distributed_search",
    "replication",
)


@dataclass(frozen=True)
class BackendCapabilities:
    """What one backend supports, reported at startup and used for validation."""

    backend: str
    version: str
    dense_search: bool = True
    metadata_filtering: bool = True
    crud: bool = True
    get_by_ids_with_vectors: bool = True
    batch_interface: bool = True
    partial_update: bool = False
    sparse_vectors: bool = False
    hybrid_search: bool = False
    full_text_search: bool = False
    quantization: bool = False
    advanced_ranking: bool = False
    distributed_search: bool = False
    replication: bool = False
    dimensions: int = 0
    distance: Distance = "cosine"
    notes: tuple[str, ...] = field(default_factory=tuple)

    _FIELDS: tuple[str, ...] = (
        "dense_search",
        "metadata_filtering",
        "crud",
        "get_by_ids_with_vectors",
        "batch_interface",
        "partial_update",
        "sparse_vectors",
        "hybrid_search",
        "full_text_search",
        "quantization",
        "advanced_ranking",
        "distributed_search",
        "replication",
    )

    @property
    def mandatory(self) -> dict[str, bool]:
        return {name: getattr(self, name) for name in MANDATORY_CAPABILITIES}

    @property
    def optional(self) -> dict[str, bool]:
        return {name: getattr(self, name) for name in OPTIONAL_CAPABILITIES}

    def missing_mandatory(self) -> tuple[str, ...]:
        """Mandatory capabilities this backend does not provide."""
        return tuple(name for name in MANDATORY_CAPABILITIES if not getattr(self, name))

    def supports(self, name: str) -> bool:
        if name not in self._FIELDS:
            raise KeyError(f"Unknown capability: {name!r}")
        return bool(getattr(self, name))

    def as_dict(self) -> dict[str, object]:
        return {
            "backend": self.backend,
            "version": self.version,
            "mandatory": self.mandatory,
            "optional": self.optional,
            "vector_config": {"dimensions": self.dimensions, "distance": self.distance},
            "notes": list(self.notes),
        }