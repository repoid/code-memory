//! Qualification registry tests.
//!
//! Qualification requires recorded evidence for the exact adapter identity:
//! backend name, adapter source digest, client version, and the consistency
//! fingerprint of the configuration. Absent evidence is not consent.

use std::collections::BTreeMap;

use code_memory_rs::config::Settings;
use code_memory_rs::qdrant::{BACKEND, CLIENT_VERSION, QdrantBackend};
use code_memory_rs::qualification::{
    DEFAULT_CONFIG_FINGERPRINT, QDRANT_ADAPTER_DIGEST, REGISTRY, find_qualification,
    is_trustworthy_digest, qdrant_source_digest, sha256_hex,
};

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

fn test_backend() -> QdrantBackend {
    QdrantBackend::new(
        "http://localhost:6333",
        None,
        vec!["code_chunks".to_string()],
    )
    .unwrap()
}

#[test]
fn registry_records_both_evidence_categories() {
    assert!(!REGISTRY.is_empty(), "the registry must not be empty");
    for record in REGISTRY {
        assert!(!record.semantic.source.is_empty());
        assert!(!record.semantic.source_version.is_empty());
        assert!(!record.semantic.semantics.is_empty());
        assert!(!record.empirical.test_run.is_empty());
        assert!(!record.empirical.provider_version.is_empty());
        assert!(!record.empirical.observation_window.is_empty());
        assert!(!record.maintainer.is_empty());
        assert!(!record.recorded_at.is_empty());
        assert!(!record.server_version_range.is_empty());
        assert!(is_trustworthy_digest(record.identity.adapter_digest));
        assert!(is_trustworthy_digest(record.identity.config_fingerprint));
    }
}

#[test]
fn the_qdrant_record_covers_the_consistency_semantics() {
    let record = find_qualification(
        BACKEND,
        &test_backend().adapter_digest(),
        CLIENT_VERSION,
        &Settings::parse(&valid_env()).unwrap().config_fingerprint(),
    )
    .expect("the default configuration must be qualified");

    assert_eq!(record.identity.backend, BACKEND);
    assert!(
        record
            .semantic
            .semantics
            .contains("eventually visible in both directions"),
        "the semantic evidence must state the mandated visibility guarantee"
    );
    assert!(
        record
            .semantic
            .semantics
            .contains("Read-after-write visibility is not guaranteed"),
        "the semantic evidence must state that read-after-write is not required"
    );
    assert!(
        record
            .empirical
            .observation_window
            .contains("bounded polling"),
        "the empirical evidence must declare a bounded observation window"
    );
}

#[test]
fn the_source_digest_matches_the_adapter_file() {
    let backend = test_backend();
    assert_eq!(
        backend.adapter_digest(),
        qdrant_source_digest(),
        "the adapter must report its own source digest"
    );
    assert_eq!(
        backend.adapter_digest(),
        QDRANT_ADAPTER_DIGEST,
        "the recorded digest must match the adapter source byte for byte; \
         recompute it after any edit to src/qdrant.rs"
    );
    assert_eq!(
        Settings::parse(&valid_env()).unwrap().config_fingerprint(),
        DEFAULT_CONFIG_FINGERPRINT,
        "the default configuration fingerprint must match the recorded value"
    );
}

#[test]
fn a_stale_digest_is_not_consent() {
    let backend = test_backend();
    assert!(
        find_qualification(
            BACKEND,
            "0000000000000000000000000000000000000000000000000000000000000000",
            CLIENT_VERSION,
            &Settings::parse(&valid_env()).unwrap().config_fingerprint(),
        )
        .is_none(),
        "an unknown adapter digest must not qualify"
    );
    assert!(
        find_qualification(
            "weaviate",
            &backend.adapter_digest(),
            CLIENT_VERSION,
            &Settings::parse(&valid_env()).unwrap().config_fingerprint(),
        )
        .is_none(),
        "an unknown backend must not qualify"
    );
    assert!(
        find_qualification(
            BACKEND,
            &backend.adapter_digest(),
            "9.9.9",
            &Settings::parse(&valid_env()).unwrap().config_fingerprint(),
        )
        .is_none(),
        "an unknown client version must not qualify"
    );
    assert!(
        find_qualification(
            BACKEND,
            &backend.adapter_digest(),
            CLIENT_VERSION,
            &sha256_hex(b"other configuration"),
        )
        .is_none(),
        "a differing configuration fingerprint must not qualify"
    );
}

#[test]
fn only_hexadecimal_digests_are_trustworthy() {
    assert!(is_trustworthy_digest(&"a".repeat(64)));
    assert!(is_trustworthy_digest(&"0".repeat(64)));
    assert!(!is_trustworthy_digest(&"a".repeat(63)));
    assert!(!is_trustworthy_digest(&"a".repeat(65)));
    assert!(
        !is_trustworthy_digest(&"A".repeat(64)),
        "uppercase is not a digest"
    );
    assert!(
        !is_trustworthy_digest(""),
        "an empty build label is not a digest"
    );
    assert!(
        !is_trustworthy_digest("dirty"),
        "a build label is not a digest"
    );
    assert!(!is_trustworthy_digest(&format!("{}g", "a".repeat(63))));
}
