"""Backend factory: select and validate a vector backend from settings.

Selection is explicit. An unknown backend raises :class:`ConfigError` listing
the supported backends rather than falling back silently. Mandatory capabilities
are checked here, before the deployment starts, so a backend that cannot satisfy
the portable contract fails validation instead of downgrading at runtime.
"""

import logging
from typing import TYPE_CHECKING

from code_memory.backends.base import VectorStoreBackend
from code_memory.backends.capabilities import MANDATORY_CAPABILITIES
from code_memory.backends.errors import ConfigError
from code_memory.backends.qdrant import QdrantBackend
from code_memory.backends.tuning import ConfigMode, TuningProfile, TuningReport, resolve_profile

if TYPE_CHECKING:
    from code_memory.config.settings import Settings

logger = logging.getLogger(__name__)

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
    backend.tuning_report = _apply_tuning(backend, profile)
    logger.info("Vector backend tuning resolved: %s", backend.tuning_report.as_dict())
    return backend


def _validate_capabilities(backend: VectorStoreBackend) -> None:
    missing = backend.capabilities().missing_mandatory()
    if missing:
        raise ConfigError(
            f"Backend {backend.name!r} does not satisfy mandatory capabilities: "
            f"{', '.join(missing)}",
            stage="config",
        )


def _apply_tuning(backend: VectorStoreBackend, profile: TuningProfile) -> TuningReport:
    """Resolve the selected tuning profile into applied settings.

    ``compatibility`` applies nothing and reports it. ``native_tuned`` applies
    the backend's implemented mapping for the profile, or fails clearly when the
    profile has no implemented mapping — it never silently does nothing.
    """
    mappings = backend.tuning_mappings()
    implemented = mappings.get(profile.name)

    if profile.mode == "compatibility":
        return TuningReport(
            requested_profile=profile.name,
            mode="compatibility",
            applied=False,
            effective_settings={},
            unsupported_settings=_unsupported_settings(profile, mappings),
        )

    if not implemented:
        raise ConfigError(
            f"Tuning profile {profile.name!r} has no implemented mapping for backend "
            f"{backend.name!r}; native_tuned mode cannot silently no-op. Add a "
            f"benchmarked mapping or select compatibility mode.",
            stage="config",
        )

    setter = getattr(backend, "apply_tuning", None)
    if setter is None:
        raise ConfigError(
            f"Backend {backend.name!r} does not accept tuning parameters",
            stage="config",
        )
    setter(dict(implemented))
    return TuningReport(
        requested_profile=profile.name,
        mode="native_tuned",
        applied=True,
        effective_settings=dict(implemented),
        unsupported_settings=_unsupported_settings(profile, mappings),
    )


def _unsupported_settings(
    profile: TuningProfile, mappings: dict[str, dict[str, object]]
) -> tuple[str, ...]:
    """Profile knobs the backend's implemented mapping does not cover."""
    implemented = mappings.get(profile.name, {})
    return tuple(sorted(set(profile.knobs) - set(implemented)))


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