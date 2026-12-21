from functools import lru_cache
from typing import Literal

from pydantic import Field, ValidationError, field_validator, model_validator
from pydantic_settings import BaseSettings, SettingsConfigDict

REQUIRED_EMBEDDING_DIMENSIONS = 1024

VectorBackend = Literal["qdrant"]
ConfigMode = Literal["compatibility", "native_tuned"]
TuningProfileName = Literal[
    "balanced", "low_latency", "high_throughput", "low_memory", "high_recall"
]


class Settings(BaseSettings):
    model_config = SettingsConfigDict(
        env_file=".env",
        env_file_encoding="utf-8",
        extra="ignore",
    )

    app_env: Literal["development", "production", "test"] = "development"

    mcp_host: str = "127.0.0.1"
    mcp_port: int = Field(default=8000, ge=1, le=65535)

    database_url: str
    redis_url: str
    qdrant_url: str
    qdrant_api_key: str | None = None

    qdrant_code_collection: str = "code_chunks"
    qdrant_memory_collection: str = "agent_memories"
    qdrant_docs_collection: str = "documentation_chunks"

    vector_backend: VectorBackend = "qdrant"
    vector_config_mode: ConfigMode = "compatibility"
    vector_tuning_profile: TuningProfileName | None = None

    embedding_base_url: str
    embedding_model: str = "unsloth/Qwen3-Embedding-0.6B"
    embedding_api_key: str | None = None
    embedding_dimensions: int = REQUIRED_EMBEDDING_DIMENSIONS

    workspace_root: str = "/repos"
    indexing_batch_size: int = Field(default=8, ge=1, le=256)
    indexing_workers: int = Field(default=1, ge=1, le=64)

    reconcile_interval_seconds: int = Field(default=0, ge=0)

    @field_validator("database_url")
    @classmethod
    def _validate_database_url(cls, value: str) -> str:
        if not value.startswith(("postgresql+asyncpg://", "postgresql://")):
            raise ValueError("DATABASE_URL must be a PostgreSQL URL")
        return value

    @field_validator("redis_url")
    @classmethod
    def _validate_redis_url(cls, value: str) -> str:
        if not value.startswith(("redis://", "rediss://")):
            raise ValueError("REDIS_URL must be a Redis URL")
        return value

    @field_validator("qdrant_url", "embedding_base_url")
    @classmethod
    def _validate_http_url(cls, value: str) -> str:
        if not value.startswith(("http://", "https://")):
            raise ValueError("URL must start with http:// or https://")
        return value

    @field_validator("embedding_dimensions")
    @classmethod
    def _validate_embedding_dimensions(cls, value: int) -> int:
        if value != REQUIRED_EMBEDDING_DIMENSIONS:
            raise ValueError(f"EMBEDDING_DIMENSIONS must be {REQUIRED_EMBEDDING_DIMENSIONS}")
        return value

    @model_validator(mode="after")
    def _validate_vector_config(self) -> Settings:
        """Reject a tuning profile selected under ``compatibility`` mode.

        In ``compatibility`` mode only the portable contract applies, so a
        backend-specific tuning profile is meaningless and must fail loudly
        rather than be silently ignored.
        """
        if self.vector_config_mode == "compatibility" and self.vector_tuning_profile is not None:
            raise ValueError(
                "VECTOR_TUNING_PROFILE requires VECTOR_CONFIG_MODE=native_tuned; "
                "compatibility mode applies only the portable contract"
            )
        return self

    @property
    def is_production(self) -> bool:
        return self.app_env == "production"


class ConfigError(RuntimeError):
    """Raised when configuration is missing or invalid; never contains secret values."""


def _sanitize_validation_error(exc: ValidationError) -> str:
    parts: list[str] = []
    for error in exc.errors(include_url=False):
        location = ".".join(str(part) for part in error.get("loc", ()))
        error_type = error.get("type", "invalid")
        message = error.get("msg", "invalid value")
        parts.append(f"{location or '<root>'}: {message} ({error_type})")
    return "; ".join(parts)


@lru_cache(maxsize=1)
def load_settings() -> Settings:
    try:
        return Settings()  # type: ignore[call-arg]
    except ValidationError as exc:
        raise ConfigError(
            "Invalid or missing configuration: " + _sanitize_validation_error(exc)
        ) from None


def reset_settings_cache() -> None:
    load_settings.cache_clear()
