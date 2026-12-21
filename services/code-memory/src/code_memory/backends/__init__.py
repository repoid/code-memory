"""Provider-independent vector-backend contract and adapters.

Import from this package, not from individual modules, so the public surface
stable across future backends.
"""

from code_memory.backends.base import (
    BatchOp,
    BatchResult,
    Filter,
    FilterCondition,
    RetrievedPoint,
    SearchHit,
    VectorPoint,
    VectorRecord,
    VectorStoreBackend,
)
from code_memory.backends.capabilities import (
    MANDATORY_CAPABILITIES,
    OPTIONAL_CAPABILITIES,
    BackendCapabilities,
)
from code_memory.backends.errors import (
    BackendUnavailable,
    CapabilityError,
    CollectionConfigError,
    ConfigError,
    ErrorContext,
    SyncError,
    VectorStoreError,
)
from code_memory.backends.factory import (
    SUPPORTED_BACKENDS,
    available_backends,
    create_backend,
)
from code_memory.backends.qdrant import QdrantBackend, as_backend
from code_memory.backends.tuning import (
    CONFIG_MODES,
    PROFILE_INTENT,
    TUNING_PROFILES,
    ConfigMode,
    TuningProfile,
    TuningReport,
    resolve_profile,
)

__all__ = [
    "BACKEND",
    "CONFIG_MODES",
    "MANDATORY_CAPABILITIES",
    "OPTIONAL_CAPABILITIES",
    "PROFILE_INTENT",
    "SUPPORTED_BACKENDS",
    "TUNING_PROFILES",
    "BackendCapabilities",
    "BackendUnavailable",
    "BatchOp",
    "BatchResult",
    "CapabilityError",
    "CollectionConfigError",
    "ConfigError",
    "ConfigMode",
    "ErrorContext",
    "Filter",
    "FilterCondition",
    "QdrantBackend",
    "RetrievedPoint",
    "SearchHit",
    "SyncError",
    "TuningProfile",
    "TuningReport",
    "VectorPoint",
    "VectorRecord",
    "VectorStoreBackend",
    "VectorStoreError",
    "as_backend",
    "available_backends",
    "create_backend",
    "resolve_profile",
]

BACKEND = "qdrant"