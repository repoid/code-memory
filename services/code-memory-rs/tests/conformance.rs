//! Contract conformance and pure-logic unit tests.
//!
//! The conformance harness runs against an in-memory reference backend so the
//! mandatory contract is proven satisfiable without a provider. The remaining
//! tests cover value types, error vocabulary, capability negotiation, tuning
//! resolution, and configuration parsing without touching the network.

mod common;

use std::collections::BTreeMap;

use serde_json::{Value, json};
use uuid::Uuid;

use code_memory_rs::capabilities::{
    BackendCapabilities, MANDATORY_CAPABILITIES, OPTIONAL_CAPABILITIES,
};
use code_memory_rs::config::{REQUIRED_EMBEDDING_DIMENSIONS, Settings};
use code_memory_rs::contract::{Distance, FilterCondition, VectorStoreBackend};
use code_memory_rs::errors::VectorStoreError;
use code_memory_rs::factory::{SUPPORTED_BACKENDS, available_backends, create_backend};
use code_memory_rs::qualification::{sha256_hex, version_in_range};
use code_memory_rs::tuning::{
    CONFIG_MODES, ConfigMode, TUNING_PROFILES, TuningProfile, profile_intent, resolve_profile,
};

use common::{CONFORMANCE_COLLECTION, MockBackend, contract_conformance, visibility_conformance};

fn valid_env() -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "DATABASE_URL".to_string(),
            "postgresql://user:password@localhost:5432/code_memory".to_string(),
        ),
        (
            "REDIS_URL".to_string(),
            "redis://localhost:6379/0".to_string(),
        ),
        (
            "QDRANT_URL".to_string(),
            "http://localhost:6333".to_string(),
        ),
        (
            "EMBEDDING_BASE_URL".to_string(),
            "http://localhost:8080/v1".to_string(),
        ),
    ])
}

#[test]
fn distance_round_trips_through_its_name() {
    for distance in Distance::ALL {
        let name = distance.as_str();
        assert_eq!(Distance::parse(name), Some(distance));
    }
    assert_eq!(Distance::parse("Cosine"), None);
    assert_eq!(Distance::parse(""), None);
    assert_eq!(Distance::Cosine.as_str(), "cosine");
}

#[test]
fn filter_condition_requires_exactly_one_selector() {
    assert!(FilterCondition::new("scope", None, Vec::new()).is_err());
    assert!(FilterCondition::new("scope", Some(json!("code")), vec![json!("docs")]).is_err());
    assert!(FilterCondition::exact("scope", json!("code")).is_ok());
    assert!(FilterCondition::any_of("scope", vec![json!("code")]).is_ok());
    assert!(FilterCondition::any_of("scope", Vec::new()).is_err());

    let exact = FilterCondition::exact("scope", json!("code")).unwrap();
    assert_eq!(exact.key, "scope");
    assert!(exact.value.is_some());
    assert!(exact.values.is_empty());

    let any_of = FilterCondition::any_of("scope", vec![json!("code")]).unwrap();
    assert!(any_of.value.is_none());
    assert_eq!(any_of.values.len(), 1);
}

#[test]
fn error_vocabulary_reports_its_category() {
    let id = Uuid::new_v4();
    let cases: Vec<(VectorStoreError, &str)> = vec![
        (
            VectorStoreError::backend_unavailable("down", "health"),
            "BackendUnavailable",
        ),
        (VectorStoreError::config("bad", "config"), "ConfigError"),
        (
            VectorStoreError::capability("missing", "c", "config"),
            "CapabilityError",
        ),
        (
            VectorStoreError::collection_config("mismatch", "c", "ensure_collection"),
            "CollectionConfigError",
        ),
        (
            VectorStoreError::sync("failed", "c", vec![id], "upsert"),
            "SyncError",
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(error.kind(), expected);
        assert_eq!(error.to_string(), error_context_message(&error));
    }

    let sync = VectorStoreError::sync("failed", "code_chunks", vec![id], "upsert");
    assert_eq!(sync.context().collection, "code_chunks");
    assert_eq!(sync.context().record_ids, vec![id]);
    assert_eq!(sync.context().stage, "upsert");
}

fn error_context_message(error: &VectorStoreError) -> String {
    match error {
        VectorStoreError::BackendUnavailable { message, .. }
        | VectorStoreError::CollectionConfigError { message, .. }
        | VectorStoreError::CapabilityError { message, .. }
        | VectorStoreError::SyncError { message, .. }
        | VectorStoreError::ConfigError { message, .. } => message.clone(),
    }
}

#[test]
fn capabilities_separate_mandatory_optional_and_native() {
    let capabilities = BackendCapabilities {
        backend: "test".to_string(),
        version: "test".to_string(),
        dense_search: true,
        metadata_filtering: true,
        crud: true,
        get_by_ids_with_vectors: true,
        batch_interface: false,
        partial_update: false,
        sparse_vectors: false,
        hybrid_search: false,
        full_text_search: false,
        quantization: false,
        advanced_ranking: false,
        distributed_search: false,
        replication: false,
        dimensions: 1024,
        distance: Distance::Cosine,
        notes: Vec::new(),
        client_version: "0.1.0".to_string(),
        server_version: "unknown".to_string(),
        native_capabilities: BTreeMap::from([("sparse_vectors".to_string(), true)]),
    };

    assert_eq!(capabilities.missing_mandatory(), vec!["batch_interface"]);
    assert_eq!(capabilities.supports("batch_interface"), Some(false));
    assert_eq!(capabilities.supports("nonsense"), None);
    assert_eq!(capabilities.supports("dense_search"), Some(true));

    assert!(capabilities.native_support("sparse_vectors"));
    assert!(!capabilities.native_support("hybrid_search"));
    assert_eq!(capabilities.mandatory().len(), MANDATORY_CAPABILITIES.len());
    assert_eq!(capabilities.optional().len(), OPTIONAL_CAPABILITIES.len());

    let descriptor = capabilities.as_dict();
    assert_eq!(descriptor["backend"], json!("test"));
    assert_eq!(descriptor["dimensions"], json!(1024));
}

#[test]
fn config_modes_round_trip() {
    assert_eq!(ConfigMode::ALL.len(), CONFIG_MODES.len());
    for mode in ConfigMode::ALL {
        assert_eq!(ConfigMode::parse(mode.as_str()), Some(mode));
    }
    assert_eq!(ConfigMode::parse("native-tuned"), None);
    assert_eq!(ConfigMode::NativeTuned.as_str(), "native_tuned");
}

#[test]
fn tuning_profiles_validate_and_resolve() {
    for name in TUNING_PROFILES {
        let profile = TuningProfile {
            name: name.to_string(),
            mode: ConfigMode::Compatibility,
            knobs: BTreeMap::new(),
        };
        assert!(profile.validate().is_ok());
        assert!(profile_intent(name).is_some());
        let descriptor = profile.as_dict();
        assert_eq!(descriptor["profile"], json!(name));
        assert_eq!(descriptor["knobs"], json!({}));
    }
    assert!(profile_intent("nonsense").is_none());

    let unknown = TuningProfile {
        name: "nonsense".to_string(),
        mode: ConfigMode::Compatibility,
        knobs: BTreeMap::new(),
    };
    assert_eq!(unknown.validate().unwrap_err().kind(), "ConfigError");

    let resolved = resolve_profile(None, ConfigMode::Compatibility).unwrap();
    assert_eq!(resolved.name, "balanced");
    assert_eq!(resolved.mode, ConfigMode::Compatibility);
    assert!(resolved.knobs.is_empty());

    let named = resolve_profile(Some("low_memory"), ConfigMode::NativeTuned).unwrap();
    assert_eq!(named.name, "low_memory");
    assert_eq!(named.mode, ConfigMode::NativeTuned);

    assert!(resolve_profile(Some("nonsense"), ConfigMode::Compatibility).is_err());
}

#[test]
fn settings_apply_defaults_and_validate_required_fields() {
    let settings = Settings::parse(&valid_env()).unwrap();
    assert_eq!(settings.embedding_dimensions, REQUIRED_EMBEDDING_DIMENSIONS);
    assert_eq!(settings.vector_backend, "qdrant");
    assert_eq!(settings.vector_config_mode, ConfigMode::Compatibility);
    assert!(settings.vector_tuning_profile.is_none());
    assert_eq!(settings.indexing_batch_size, 8);
    assert_eq!(settings.indexing_workers, 1);
    assert_eq!(settings.reconcile_interval_seconds, 0);
    assert_eq!(settings.listen_addr(), "127.0.0.1:8001");
    assert_eq!(
        settings.collections(),
        vec![
            "code_chunks".to_string(),
            "agent_memories".to_string(),
            "documentation_chunks".to_string()
        ]
    );
    assert!(settings.qdrant_api_key.is_none());

    let mut incomplete = valid_env();
    incomplete.remove("REDIS_URL");
    let error = Settings::parse(&incomplete).unwrap_err();
    assert_eq!(error.kind(), "ConfigError");
    assert!(error.to_string().contains("REDIS_URL"));
}

#[test]
fn settings_reject_malformed_urls_and_dimensions() {
    let mut bad_database = valid_env();
    bad_database.insert(
        "DATABASE_URL".to_string(),
        "mysql://localhost/db".to_string(),
    );
    assert!(Settings::parse(&bad_database).is_err());

    let mut bad_redis = valid_env();
    bad_redis.insert("REDIS_URL".to_string(), "amqp://localhost".to_string());
    assert!(Settings::parse(&bad_redis).is_err());

    let mut bad_qdrant = valid_env();
    bad_qdrant.insert(
        "QDRANT_URL".to_string(),
        "grpc://localhost:6333".to_string(),
    );
    assert!(Settings::parse(&bad_qdrant).is_err());

    let mut bad_dimensions = valid_env();
    bad_dimensions.insert("EMBEDDING_DIMENSIONS".to_string(), "768".to_string());
    let error = Settings::parse(&bad_dimensions).unwrap_err();
    assert!(error.to_string().contains("1024"));

    let mut not_numeric = valid_env();
    not_numeric.insert("EMBEDDING_DIMENSIONS".to_string(), "wide".to_string());
    assert!(Settings::parse(&not_numeric).is_err());
}

#[test]
fn settings_reject_incompatible_tuning_selection() {
    let mut compatibility_with_profile = valid_env();
    compatibility_with_profile.insert(
        "VECTOR_TUNING_PROFILE".to_string(),
        "low_latency".to_string(),
    );
    let error = Settings::parse(&compatibility_with_profile).unwrap_err();
    assert!(error.to_string().contains("native_tuned"));

    let mut unknown_profile = valid_env();
    unknown_profile.insert("VECTOR_TUNING_PROFILE".to_string(), "turbo".to_string());
    assert!(Settings::parse(&unknown_profile).is_err());

    let mut native_tuned = valid_env();
    native_tuned.insert("VECTOR_CONFIG_MODE".to_string(), "native_tuned".to_string());
    native_tuned.insert(
        "VECTOR_TUNING_PROFILE".to_string(),
        "high_recall".to_string(),
    );
    let settings = Settings::parse(&native_tuned).unwrap();
    assert_eq!(settings.vector_config_mode, ConfigMode::NativeTuned);
    assert_eq!(
        settings.vector_tuning_profile.as_deref(),
        Some("high_recall")
    );
}

#[test]
fn settings_enforce_indexing_ranges() {
    let mut too_many_workers = valid_env();
    too_many_workers.insert("INDEXING_WORKERS".to_string(), "65".to_string());
    assert!(Settings::parse(&too_many_workers).is_err());

    let mut zero_batch = valid_env();
    zero_batch.insert("INDEXING_BATCH_SIZE".to_string(), "0".to_string());
    assert!(Settings::parse(&zero_batch).is_err());

    let mut within_range = valid_env();
    within_range.insert("INDEXING_BATCH_SIZE".to_string(), "256".to_string());
    within_range.insert("INDEXING_WORKERS".to_string(), "64".to_string());
    within_range.insert("RECONCILE_INTERVAL_SECONDS".to_string(), "0".to_string());
    let settings = Settings::parse(&within_range).unwrap();
    assert_eq!(settings.indexing_batch_size, 256);
    assert_eq!(settings.indexing_workers, 64);
}

#[test]
fn settings_fingerprint_is_secret_free_and_stable() {
    let first = Settings::parse(&valid_env()).unwrap();
    let mut with_secret = valid_env();
    with_secret.insert("QDRANT_API_KEY".to_string(), "super-secret".to_string());
    let second = Settings::parse(&with_secret).unwrap();

    assert_eq!(first.config_fingerprint(), second.config_fingerprint());
    assert!(!first.config_fingerprint().contains("super-secret"));
    assert_eq!(
        first.config_fingerprint().len(),
        code_memory_rs::qualification::DEFAULT_CONFIG_FINGERPRINT.len()
    );

    let mut changed = valid_env();
    changed.insert("VECTOR_CONFIG_MODE".to_string(), "native_tuned".to_string());
    assert_ne!(
        first.config_fingerprint(),
        Settings::parse(&changed).unwrap().config_fingerprint()
    );
}

#[test]
fn factory_rejects_unknown_backends() {
    let mut settings_env = valid_env();
    settings_env.insert("VECTOR_BACKEND".to_string(), "weaviate".to_string());
    let settings = Settings::parse(&settings_env).unwrap();
    let error = match create_backend(&settings) {
        Ok(_) => panic!("an unknown backend must be rejected"),
        Err(error) => error,
    };
    assert_eq!(error.kind(), "ConfigError");
    assert!(error.to_string().contains("weaviate"));
    assert!(error.to_string().contains("qdrant"));

    assert_eq!(available_backends(), SUPPORTED_BACKENDS.to_vec());
}

#[test]
fn sha256_hex_matches_a_known_vector() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn version_ranges_compare_numeric_triples() {
    assert!(version_in_range("1.20.3", ">=1.0.0,<2.0.0"));
    assert!(!version_in_range("2.0.0", ">=1.0.0,<2.0.0"));
    assert!(!version_in_range("0.9.9", ">=1.0.0,<2.0.0"));
    assert!(version_in_range("1.0.0", ">=1.0.0,<2.0.0"));
    assert!(version_in_range("1.20.3.1", ">=1.0.0,<2.0.0"));
    assert!(!version_in_range("not-a-version", ">=1.0.0"));
    assert!(version_in_range("1.2.3", ">=1.2.3"));
    assert!(version_in_range("1.2.3", "<=1.2.3"));
    assert!(!version_in_range("1.2.3", ">1.2.3"));
    assert!(version_in_range("1.2.4", ">1.2.3"));
    assert!(!version_in_range("1.2.3", "<1.2.3"));
    assert!(version_in_range("1.2.2", "<1.2.3"));
}

#[tokio::test]
async fn in_memory_backend_satisfies_the_mandatory_contract() {
    let backend = MockBackend::new(vec![CONFORMANCE_COLLECTION.to_string()]);
    contract_conformance(&backend, CONFORMANCE_COLLECTION)
        .await
        .unwrap();
    assert_eq!(backend.close_count(), 2, "close must be callable twice");
}

#[tokio::test]
async fn in_memory_backend_reports_eventual_visibility() {
    let backend = MockBackend::new(vec!["code_chunks".to_string()]);
    backend
        .ensure_collection(
            common::CONFORMANCE_COLLECTION,
            common::CONFORMANCE_DIMENSIONS,
            Distance::Cosine,
        )
        .await
        .unwrap();
    visibility_conformance(&backend, CONFORMANCE_COLLECTION)
        .await
        .unwrap();
}

#[tokio::test]
async fn unsupported_mandatory_capability_is_not_downgraded() {
    let backend = MockBackend::new(Vec::new());
    backend.require("batch_interface").unwrap();
    let unsupported = backend.require("sparse_vectors").unwrap_err();
    assert_eq!(unsupported.kind(), "CapabilityError");
    let unknown = backend.require("nonsense").unwrap_err();
    assert_eq!(unknown.kind(), "CapabilityError");
}

#[test]
fn value_types_are_used_by_the_contract() {
    let value: Value = json!({"scope": "code"});
    assert_eq!(value["scope"], json!("code"));
    assert!(Value::Null.is_null());
}
