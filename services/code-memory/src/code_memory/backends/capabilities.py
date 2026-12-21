"""Backend capability descriptors.

A capability descriptor is data, not code: it declares what a backend supports
so configuration can be validated before the deployment starts. Mandatory
capabilities are the portable compatibility contract; optional capabilities
extend it and never replace it. An unsupported mandatory capability fails
validation instead of silently downgrading.

Capability support is reported in three distinct layers so a provider's native
support is never mistaken for something Code Memory can actually invoke:

1. ``mandatory`` / ``optional`` describe what the Code Memory adapter
   *implements and exposes* through the portable contract. These are the only
   capabilities runtime negotiation may rely on.
2. ``native_capabilities`` describes features the underlying provider supports
   that the adapter does not yet expose. Informational only; never negotiated.
3. Version provenance is reported separately for the adapter implementation,
   the client package, and the server (``version``, ``client_version``,
   ``server_version``), so a reported version is never ambiguous about what it
   identifies.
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
    """What one backend supports, reported at startup and used for validation.

    ``version`` identifies the Code Memory adapter implementation, not the
    provider. ``client_version`` and ``server_version`` report the client
    package and server versions separately (``"unknown"`` when not detected).
    The boolean capability fields describe adapter-exposed support;
    ``native_capabilities`` records provider-native features the adapter does
    not expose.
    """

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
    client_version: str = "unknown"
    server_version: str = "unknown"
    native_capabilities: dict[str, bool] = field(default_factory=dict)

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
        """Whether the adapter exposes ``name`` through the portable contract.

        Only adapter-exposed capabilities are negotiable; provider-native
        features live in :attr:`native_capabilities`.
        """
        if name not in self._FIELDS:
            raise KeyError(f"Unknown capability: {name!r}")
        return bool(getattr(self, name))

    def native_support(self, name: str) -> bool:
        """Whether the provider natively supports ``name`` (informational)."""
        return bool(self.native_capabilities.get(name, False))

    def as_dict(self) -> dict[str, object]:
        return {
            "backend": self.backend,
            "version": self.version,
            "client_version": self.client_version,
            "server_version": self.server_version,
            "mandatory": self.mandatory,
            "optional": self.optional,
            "native_capabilities": dict(self.native_capabilities),
            "vector_config": {"dimensions": self.dimensions, "distance": self.distance},
            "notes": list(self.notes),
        }