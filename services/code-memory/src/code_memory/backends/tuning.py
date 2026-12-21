"""Configuration modes and tuning profiles.

Two modes:

``compatibility``
    Only the portable contract. No backend-specific tuning is applied, so the
    deployment behaves identically on any backend that satisfies the mandatory
    capabilities.

``native_tuned``
    The selected backend may apply its own tuning parameters. Parameters come
    from a tuning profile and are validated before the deployment starts. A
    profile with no implemented mapping for the selected backend fails clearly
    instead of silently doing nothing.

Profiles are scoped per deployment, workload, and collection — not per request.
No profile invents Qdrant defaults that have not been measured; each profile
declares its intent and the concrete knobs are filled in only after benchmarks.
"""

from dataclasses import dataclass, field
from typing import Literal

from code_memory.backends.errors import ConfigError

ConfigMode = Literal["compatibility", "native_tuned"]

CONFIG_MODES: tuple[ConfigMode, ...] = ("compatibility", "native_tuned")

TUNING_PROFILES: tuple[str, ...] = (
    "balanced",
    "low_latency",
    "high_throughput",
    "low_memory",
    "high_recall",
)

#: Intent each profile expresses. These are goals, not measured values.
PROFILE_INTENT: dict[str, str] = {
    "balanced": "Even trade-off between latency, throughput, and memory.",
    "low_latency": "Minimise query latency at the cost of throughput and memory.",
    "high_throughput": "Maximise write and query throughput at the cost of latency.",
    "low_memory": "Minimise resident memory, accepting slower queries.",
    "high_recall": "Maximise retrieval recall, accepting higher cost.",
}


@dataclass(frozen=True)
class TuningProfile:
    """A validated tuning selection for one deployment.

    ``knobs`` holds backend-specific parameters. It is empty until a profile has
    been measured for the selected backend; an empty knob set means the backend
    runs with its own defaults, which is always valid.
    """

    name: str
    mode: ConfigMode = "compatibility"
    knobs: dict[str, object] = field(default_factory=dict)

    def validate(self, backend: str) -> None:
        if self.name not in TUNING_PROFILES:
            raise ConfigError(
                f"Unknown tuning profile {self.name!r}; "
                f"supported profiles: {', '.join(TUNING_PROFILES)}",
                stage="config",
            )
        if self.mode not in CONFIG_MODES:
            raise ConfigError(
                f"Unknown configuration mode {self.mode!r}; "
                f"supported modes: {', '.join(CONFIG_MODES)}",
                stage="config",
            )

    def as_dict(self) -> dict[str, object]:
        return {
            "profile": self.name,
            "mode": self.mode,
            "intent": PROFILE_INTENT.get(self.name, ""),
            "knobs": dict(self.knobs),
        }


def resolve_profile(
    name: str | None, mode: ConfigMode = "compatibility"
) -> TuningProfile:
    """Validate and return a tuning profile for the given name and mode.

    ``None`` selects the ``balanced`` profile, which is the default intent and
    carries no backend-specific knobs until measured.
    """
    resolved = name if name is not None else "balanced"
    profile = TuningProfile(name=resolved, mode=mode)
    profile.validate(backend="")
    return profile


@dataclass(frozen=True)
class TuningReport:
    """What tuning was actually applied, reported at startup.

    ``applied`` is True only when the backend received and accepted tuning
    parameters; a backend that received none never reports True.
    ``unsupported_settings`` lists requested knobs the backend mapping does not
    cover.
    """

    requested_profile: str
    mode: ConfigMode
    applied: bool
    effective_settings: dict[str, object]
    unsupported_settings: tuple[str, ...] = ()

    def as_dict(self) -> dict[str, object]:
        return {
            "requested_profile": self.requested_profile,
            "mode": self.mode,
            "applied": self.applied,
            "effective_settings": dict(self.effective_settings),
            "unsupported_settings": list(self.unsupported_settings),
        }