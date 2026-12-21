"""Backend factory: select and validate a vector backend from settings.

Selection is explicit. An unknown backend raises :class:`ConfigError` listing
the supported backends rather than falling back silently. Mandatory capabilities
are checked here, before the deployment starts, so a backend that cannot satisfy
the portable contract fails validation instead of downgrading at runtime.
"""

from typing import TYPE_CHECKING

from code_memory.backends.base import VectorStoreBackend
from code_memory.backends.capabilities import MANDATORY_CAPABILITIES
from code_memory.backends.errors import ConfigError
from code_memory.backends.qdrant import QdrantBackend
from code_memory.backends.tuning import ConfigMode, TuningProfile, resolve_profile

if TYPE_CHECKING:
    from code_memory.config.settings import Settings

SUPPORTED_BACKENDS: tuple[str, ...] = ("qdrant",)


def create_backend(settings: Settings) -> VectorStoreBackend:
    """Build the configured vector backend and validate its capabilities."""
    backend_name = settings.vector_backend
    if backend_name not in SUPPORTED_BACKENDS:
        raise ConfigError(
            f"Unknown vector backend {backend_name!r}; "
            f"supported backends: {', '.join(SUPPORTED_BACKENDS)}",
            stage="config",
        )

    profile = resolve_profile(settings.vector_tuning_profile, settings.vector_config_mode)

    if backend_name == "qdrant":
        backend = QdrantBackend(
            url=settings.qdrant_url,
            api_key=settings.qdrant_api_key,
            collections=(
                settings.qdrant_code_collection,
                settings.qdrant_memory_collection,
                settings.qdrant_docs_collection,
            ),
        )
    else:
        raise ConfigError(f"No adapter for vector backend {backend_name!r}", stage="config")

    _validate_capabilities(backend)
    _apply_tuning(backend, profile)
    return backend


def _validate_capabilities(backend: VectorStoreBackend) -> None:
    missing = backend.capabilities().missing_mandatory()
    if missing:
        raise ConfigError(
            f"Backend {backend.name!r} does not satisfy mandatory capabilities: "
            f"{', '.join(missing)}",
            stage="config",
        )


def _apply_tuning(backend: VectorStoreBackend, profile: TuningProfile) -> None:
    """Attach the selected tuning profile to the backend when it is native_tuned.

    In ``compatibility`` mode no backend-specific parameters are applied, so the
    deployment behaves identically on any compliant backend.
    """
    if profile.mode == "native_tuned" and profile.knobs:
        setter = getattr(backend, "apply_tuning", None)
        if setter is None:
            raise ConfigError(
                f"Backend {backend.name!r} does not accept tuning parameters",
                stage="config",
            )
        setter(profile.knobs)


def available_backends() -> tuple[str, ...]:
    return SUPPORTED_BACKENDS


def validate_config_mode(mode: ConfigMode) -> ConfigMode:
    if mode not in ("compatibility", "native_tuned"):
        raise ConfigError(
            f"Unknown configuration mode {mode!r}; supported modes: compatibility, native_tuned",
            stage="config",
        )
    return mode


__all__ = [
    "MANDATORY_CAPABILITIES",
    "SUPPORTED_BACKENDS",
    "available_backends",
    "create_backend",
    "validate_config_mode",
]