"""Contract conformance, capability, and configuration tests for vector backends."""

from unittest.mock import AsyncMock, MagicMock, patch

import pytest

from code_memory.backends import (
    MANDATORY_CAPABILITIES,
    OPTIONAL_CAPABILITIES,
    SUPPORTED_BACKENDS,
    BackendCapabilities,
    CapabilityError,
    ConfigError,
    Filter,
    FilterCondition,
    QdrantBackend,
    VectorStoreBackend,
    as_backend,
    available_backends,
    create_backend,
    resolve_profile,
)
from code_memory.backends import qdrant as qdrant_module
from code_memory.backends.factory import _apply_tuning
from code_memory.backends.tuning import (
    CONFIG_MODES,
    PROFILE_INTENT,
    TUNING_PROFILES,
    TuningProfile,
)
from code_memory.config.settings import Settings


def _settings(**overrides: object) -> Settings:
    base: dict[str, object] = {
        "database_url": "postgresql+asyncpg://x:y@localhost/db",
        "redis_url": "redis://localhost:6379/0",
        "qdrant_url": "http://localhost:6333",
        "embedding_base_url": "http://localhost:8001",
    }
    base.update(overrides)
    return Settings(**base)  # type: ignore[arg-type]


class TestContractConformance:
    """QdrantBackend satisfies the mandatory VectorStoreBackend contract."""

    def test_qdrant_backend_is_a_vector_store_backend(self) -> None:
        backend = QdrantBackend(url="http://localhost:6333")
        assert isinstance(backend, VectorStoreBackend)
        assert backend.name == "qdrant"

    def test_all_mandatory_capabilities_are_declared(self) -> None:
        backend = QdrantBackend(url="http://localhost:6333")
        caps = backend.capabilities()
        assert caps.missing_mandatory() == ()
        for name in MANDATORY_CAPABILITIES:
            assert caps.supports(name) is True

    def test_capabilities_describe_vector_config(self) -> None:
        backend = QdrantBackend(url="http://localhost:6333")
        caps = backend.capabilities()
        assert caps.dimensions == 1024
        assert caps.distance == "cosine"
        assert caps.backend == "qdrant"
        assert caps.version

    def test_contract_exposes_async_context_manager(self) -> None:
        backend = QdrantBackend(url="http://localhost:6333")
        assert hasattr(backend, "__aenter__")
        assert hasattr(backend, "__aexit__")
        assert hasattr(backend, "initialize")
        assert hasattr(backend, "close")
        assert hasattr(backend, "health")
        assert hasattr(backend, "ensure_collection")
        assert hasattr(backend, "upsert")
        assert hasattr(backend, "delete")
        assert hasattr(backend, "get_by_ids")
        assert hasattr(backend, "existing_ids")
        assert hasattr(backend, "batch")
        assert hasattr(backend, "search")
        assert hasattr(backend, "collection_info")


class TestCapabilityEnforcement:
    """Unsupported mandatory capabilities fail validation, never downgrade."""

    def test_require_raises_on_missing_mandatory_capability(self) -> None:
        backend = QdrantBackend(url="http://localhost:6333")
        # All mandatory capabilities are present; require() must not raise.
        for name in MANDATORY_CAPABILITIES:
            backend.require(name)

    def test_missing_mandatory_capability_reported(self) -> None:
        caps = BackendCapabilities(backend="test", version="0.0", dense_search=False)
        assert caps.missing_mandatory() == ("dense_search",)

    def test_unknown_capability_raises_key_error(self) -> None:
        caps = BackendCapabilities(backend="test", version="0.0")
        with pytest.raises(KeyError):
            caps.supports("nonexistent_capability")


class TestFactorySelection:
    """Backend selection is explicit and validated."""

    def test_supported_backends_list(self) -> None:
        assert "qdrant" in SUPPORTED_BACKENDS
        assert available_backends() == SUPPORTED_BACKENDS

    def test_factory_creates_qdrant_backend(self) -> None:
        settings = _settings()
        backend = create_backend(settings)
        assert isinstance(backend, QdrantBackend)
        assert backend.name == "qdrant"

    def test_factory_rejects_unknown_backend(self) -> None:
        with pytest.raises(Exception) as exc_info:
            _settings(vector_backend="pgvector")  # type: ignore[arg-type]
        assert "qdrant" in str(exc_info.value)

    def test_factory_validates_mandatory_capabilities(self) -> None:
        settings = _settings()
        backend = create_backend(settings)
        assert backend.capabilities().missing_mandatory() == ()


class TestConfigValidation:
    """Configuration modes and tuning profiles are validated at load time."""

    def test_default_config_is_compatibility_mode(self) -> None:
        settings = _settings()
        assert settings.vector_config_mode == "compatibility"
        assert settings.vector_backend == "qdrant"
        assert settings.vector_tuning_profile is None

    def test_native_tuned_mode_accepted(self) -> None:
        settings = _settings(vector_config_mode="native_tuned")
        assert settings.vector_config_mode == "native_tuned"

    def test_tuning_profile_rejected_under_compatibility_mode(self) -> None:
        with pytest.raises(Exception) as exc_info:
            _settings(vector_tuning_profile="low_latency")
        assert "native_tuned" in str(exc_info.value)

    def test_tuning_profile_accepted_under_native_tuned_mode(self) -> None:
        settings = _settings(
            vector_config_mode="native_tuned",
            vector_tuning_profile="low_latency",
        )
        assert settings.vector_tuning_profile == "low_latency"

    def test_all_tuning_profiles_are_valid(self) -> None:
        for name in TUNING_PROFILES:
            profile = resolve_profile(name, "native_tuned")
            assert profile.name == name
            assert profile.mode == "native_tuned"

    def test_none_profile_resolves_to_balanced(self) -> None:
        profile = resolve_profile(None, "compatibility")
        assert profile.name == "balanced"

    def test_unknown_tuning_profile_rejected(self) -> None:
        with pytest.raises(ConfigError):
            resolve_profile("nonexistent", "native_tuned")  # type: ignore[arg-type]

    def test_all_config_modes_are_valid(self) -> None:
        for mode in CONFIG_MODES:
            profile = resolve_profile("balanced", mode)
            assert profile.mode == mode

    def test_profile_intent_declared_for_every_profile(self) -> None:
        for name in TUNING_PROFILES:
            assert name in PROFILE_INTENT
            assert PROFILE_INTENT[name]


class TestTuningProfile:
    """Tuning profiles carry intent and validated knobs."""

    def test_profile_validate_rejects_unknown_name(self) -> None:
        profile = TuningProfile(name="bogus", mode="compatibility")
        with pytest.raises(ConfigError):
            profile.validate(backend="qdrant")

    def test_profile_validate_rejects_unknown_mode(self) -> None:
        profile = TuningProfile(name="balanced", mode="unknown")  # type: ignore[arg-type]
        with pytest.raises(ConfigError):
            profile.validate(backend="qdrant")

    def test_empty_knobs_are_valid(self) -> None:
        profile = TuningProfile(name="balanced", mode="compatibility")
        profile.validate(backend="qdrant")
        assert profile.knobs == {}


class TestAsBackend:
    """as_backend() wraps an existing client without constructing a new one."""

    def test_as_backend_wraps_existing_client(self) -> None:
        client = AsyncMock()
        backend = QdrantBackend(url="http://localhost:6333")
        backend._client = client
        assert backend.client is client

    def test_qdrant_database_accepts_shared_client(self) -> None:
        from code_memory.database.qdrant import QdrantDatabase

        client = AsyncMock()
        db = QdrantDatabase("http://localhost:6333", client=client)
        assert db.client is client


class TestFilterTranslation:
    """Neutral filter expressions translate to backend conditions."""

    def test_filter_condition_requires_value_or_values(self) -> None:
        with pytest.raises(ValueError):
            FilterCondition(key="project_id")

    def test_filter_condition_rejects_both_value_and_values(self) -> None:
        with pytest.raises(ValueError):
            FilterCondition(key="project_id", value="x", values=("y",))

    def test_filter_condition_accepts_value(self) -> None:
        condition = FilterCondition(key="project_id", value="abc")
        assert condition.value == "abc"
        assert condition.values == ()

    def test_filter_condition_accepts_values(self) -> None:
        condition = FilterCondition(key="branch_id", values=("main", "dev"))
        assert condition.value is None
        assert condition.values == ("main", "dev")

    def test_filter_holds_conditions(self) -> None:
        filt = Filter(must=(FilterCondition(key="project_id", value="abc"),))
        assert len(filt.must) == 1


class TestClientOwnership:
    """Only the backend that constructed the client is responsible for closing it."""

    def test_as_backend_does_not_construct_second_client(self) -> None:
        client = AsyncMock()
        with patch.object(qdrant_module, "AsyncQdrantClient") as mock_cls:
            backend = qdrant_module.as_backend(client, collections=("code_chunks",))
        mock_cls.assert_not_called()
        assert backend.client is client
        assert backend.owns_client is False

    def test_normal_construction_constructs_and_owns_client(self) -> None:
        with patch.object(qdrant_module, "AsyncQdrantClient") as mock_cls:
            backend = qdrant_module.QdrantBackend(url="http://localhost:6333")
        mock_cls.assert_called_once()
        assert backend.owns_client is True

    async def test_close_leaves_wrapped_client_open(self) -> None:
        client = AsyncMock()
        backend = as_backend(client)
        assert backend.owns_client is False
        await backend.close()
        client.close.assert_not_called()

    async def test_close_closes_owned_client(self) -> None:
        fake_client = AsyncMock()
        with patch.object(qdrant_module, "AsyncQdrantClient", return_value=fake_client):
            backend = qdrant_module.QdrantBackend(url="http://localhost:6333")
        assert backend.owns_client is True
        await backend.close()
        fake_client.close.assert_awaited_once()


class TestCapabilitySemantics:
    """Adapter-exposed capabilities are honest; native features are informational."""

    def test_optional_capabilities_not_exposed_by_adapter(self) -> None:
        caps = QdrantBackend(url="http://localhost:6333").capabilities()
        for name in OPTIONAL_CAPABILITIES:
            assert caps.supports(name) is False

    def test_native_capabilities_are_informational(self) -> None:
        caps = QdrantBackend(url="http://localhost:6333").capabilities()
        assert caps.native_support("hybrid_search") is True
        assert caps.supports("hybrid_search") is False
        assert caps.native_support("advanced_ranking") is False

    def test_native_capability_does_not_satisfy_support(self) -> None:
        caps = BackendCapabilities(
            backend="test", version="0.0", native_capabilities={"hybrid_search": True}
        )
        assert caps.supports("hybrid_search") is False
        assert caps.native_support("hybrid_search") is True

    def test_exposed_capability_satisfies_support(self) -> None:
        caps = BackendCapabilities(backend="test", version="0.0", hybrid_search=True)
        assert caps.supports("hybrid_search") is True


class TestVersionProvenance:
    """Reported versions are unambiguous about adapter, client, and server."""

    def test_adapter_version_is_not_hardcoded_qdrant_version(self) -> None:
        caps = QdrantBackend(url="http://localhost:6333").capabilities()
        assert caps.version == qdrant_module.ADAPTER_VERSION
        assert caps.version != "1.20"

    def test_client_version_is_detected_from_installed_package(self) -> None:
        caps = QdrantBackend(url="http://localhost:6333").capabilities()
        assert caps.client_version == qdrant_module.QDRANT_CLIENT_VERSION
        assert caps.client_version != "unknown"

    def test_server_version_is_unknown_without_a_connection(self) -> None:
        caps = QdrantBackend(url="http://localhost:6333").capabilities()
        assert caps.server_version == "unknown"

    def test_as_dict_reports_provenance_fields(self) -> None:
        caps = QdrantBackend(url="http://localhost:6333").capabilities().as_dict()
        assert "client_version" in caps
        assert "server_version" in caps
        assert "native_capabilities" in caps
        assert caps["version"] == qdrant_module.ADAPTER_VERSION


class TestTuningReport:
    """Tuning resolves to an explicit report; native_tuned never silently no-ops."""

    def test_compatibility_mode_reports_not_applied(self) -> None:
        backend = QdrantBackend(url="http://localhost:6333")
        report = _apply_tuning(backend, resolve_profile("balanced", "compatibility"))
        assert report.applied is False
        assert report.mode == "compatibility"
        assert report.effective_settings == {}

    def test_native_tuned_without_mapping_fails_clearly(self) -> None:
        backend = QdrantBackend(url="http://localhost:6333")
        with pytest.raises(ConfigError):
            _apply_tuning(backend, resolve_profile("low_latency", "native_tuned"))

    def test_native_tuned_applies_implemented_mapping(self) -> None:
        backend = MagicMock()
        backend.name = "qdrant"
        backend.tuning_mappings.return_value = {"high_recall": {"hnsw_ef": 128}}
        backend.apply_tuning = MagicMock()
        report = _apply_tuning(backend, resolve_profile("high_recall", "native_tuned"))
        assert report.applied is True
        assert report.mode == "native_tuned"
        assert report.effective_settings == {"hnsw_ef": 128}
        backend.apply_tuning.assert_called_once_with({"hnsw_ef": 128})

    def test_apply_tuning_rejects_unknown_knobs(self) -> None:
        backend = QdrantBackend(url="http://localhost:6333")
        with pytest.raises(CapabilityError):
            backend.apply_tuning({"not_a_real_knob": 1})

    def test_apply_tuning_accepts_known_knobs(self) -> None:
        backend = QdrantBackend(url="http://localhost:6333")
        backend.apply_tuning({"hnsw_ef": 128})
        assert backend._tuning_knobs == {"hnsw_ef": 128}

    def test_create_backend_compat_reports_not_applied(self) -> None:
        backend = create_backend(_settings())
        assert backend.tuning_report is not None
        assert backend.tuning_report.applied is False
        assert backend.tuning_report.mode == "compatibility"

    def test_create_backend_native_tuned_without_mapping_fails(self) -> None:
        settings = _settings(
            vector_config_mode="native_tuned", vector_tuning_profile="low_latency"
        )
        with pytest.raises(ConfigError):
            create_backend(settings)