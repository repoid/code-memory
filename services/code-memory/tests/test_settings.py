from collections.abc import Iterator

import pytest

from code_memory.config import ConfigError, Settings, load_settings, reset_settings_cache

BASE_ENV = {
    "DATABASE_URL": "postgresql+asyncpg://user:pass@postgres:5432/db",
    "REDIS_URL": "redis://redis:6379/0",
    "QDRANT_URL": "http://qdrant:6333",
    "EMBEDDING_BASE_URL": "http://unsloth:8000/v1",
}


@pytest.fixture(autouse=True)
def _clean_env(monkeypatch: pytest.MonkeyPatch) -> Iterator[None]:
    for key in list(BASE_ENV) + [
        "APP_ENV",
        "EMBEDDING_MODEL",
        "EMBEDDING_DIMENSIONS",
        "EMBEDDING_API_KEY",
        "QDRANT_API_KEY",
    ]:
        monkeypatch.delenv(key, raising=False)
    reset_settings_cache()
    yield
    reset_settings_cache()


def _set_env(monkeypatch: pytest.MonkeyPatch, env: dict[str, str]) -> None:
    for key, value in env.items():
        monkeypatch.setenv(key, value)


def test_valid_settings(monkeypatch: pytest.MonkeyPatch) -> None:
    _set_env(monkeypatch, BASE_ENV)
    settings = Settings()
    assert settings.embedding_dimensions == 1024
    assert settings.embedding_model == "unsloth/Qwen3-Embedding-0.6B"
    assert settings.qdrant_code_collection == "code_chunks"


def test_missing_required_settings(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("DATABASE_URL", raising=False)
    with pytest.raises(Exception) as exc_info:
        Settings()
    assert "database_url" in str(exc_info.value)


def test_load_settings_sanitizes_errors(monkeypatch: pytest.MonkeyPatch) -> None:
    _set_env(monkeypatch, {"DATABASE_URL": "mysql://nope"})
    with pytest.raises(ConfigError) as exc_info:
        load_settings()
    message = str(exc_info.value)
    assert "mysql://nope" not in message
    assert "Invalid or missing configuration" in message


def test_invalid_embedding_dimensions(monkeypatch: pytest.MonkeyPatch) -> None:
    _set_env(monkeypatch, {**BASE_ENV, "EMBEDDING_DIMENSIONS": "512"})
    with pytest.raises(ConfigError):
        load_settings()


def test_invalid_urls(monkeypatch: pytest.MonkeyPatch) -> None:
    _set_env(monkeypatch, {**BASE_ENV, "REDIS_URL": "http://redis:6379"})
    with pytest.raises(ConfigError):
        load_settings()


def test_production_flag(monkeypatch: pytest.MonkeyPatch) -> None:
    _set_env(monkeypatch, {**BASE_ENV, "APP_ENV": "production"})
    assert Settings().is_production


def test_port_bounds(monkeypatch: pytest.MonkeyPatch) -> None:
    _set_env(monkeypatch, {**BASE_ENV, "MCP_PORT": "99999"})
    with pytest.raises(ConfigError):
        load_settings()
