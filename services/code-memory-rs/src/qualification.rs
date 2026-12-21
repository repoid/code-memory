//! Adapter qualification.
//!
//! An adapter is qualified only when its identity, its client version, the
//! provider server version, and the consistency-relevant configuration are all
//! covered by recorded evidence. Absent evidence is not consent: an unknown or
//! unqualified combination is rejected before normal application traffic.
//!
//! Identity is a trustworthy digest of the adapter's exact source, so a dirty or
//! unidentifiable build cannot pass as qualified. Two evidence categories are
//! required and kept separate: semantic evidence (what the provider guarantees
//! about visibility) and empirical evidence (an observed test run).

use sha2::{Digest, Sha256};

/// Trustworthy digest of `src/qdrant.rs` at the qualified revision.
///
/// Recomputed from source at runtime by [`qdrant_source_digest`] and compared
/// against this literal. Any edit to the adapter source makes the record stale.
pub const QDRANT_ADAPTER_DIGEST: &str =
    "a519cf068e599139ebd97faff2eae8d0b65311d0eebda0069fce63ea6b40004e";

/// Fingerprint of the default deployment configuration, matching
/// `Settings::config_fingerprint` for backend `qdrant`, mode `compatibility`,
/// 1024 dimensions, cosine distance.
pub const DEFAULT_CONFIG_FINGERPRINT: &str =
    "95a2b3b1a36db9d5bd261efd5e3786616b8a0f6975ceeb7231f223300495353f";

/// SHA-256 hex digest of the given bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// SHA-256 hex digest of the Qdrant adapter source.
///
/// This is the adapter implementation identity: it changes whenever the adapter
/// source changes, and matches `sha256sum src/qdrant.rs` byte for byte.
pub fn qdrant_source_digest() -> String {
    sha256_hex(include_str!("qdrant.rs").as_bytes())
}

/// The implementation identity of one adapter under qualification.
#[derive(Debug, Clone, Copy)]
pub struct AdapterIdentity {
    pub backend: &'static str,
    pub adapter_digest: &'static str,
    pub client_version: &'static str,
    pub config_fingerprint: &'static str,
}

/// What the provider guarantees, and where that guarantee is documented.
#[derive(Debug, Clone, Copy)]
pub struct SemanticEvidence {
    pub source: &'static str,
    pub source_version: &'static str,
    pub semantics: &'static str,
}

/// An observed integration result for this identity.
#[derive(Debug, Clone, Copy)]
pub struct EmpiricalEvidence {
    pub test_run: &'static str,
    pub provider_version: &'static str,
    pub client_version: &'static str,
    pub adapter_digest: &'static str,
    pub config_fingerprint: &'static str,
    pub observation_window: &'static str,
}

/// One qualified adapter record.
#[derive(Debug, Clone, Copy)]
pub struct QualificationRecord {
    pub identity: AdapterIdentity,
    pub server_version_range: &'static str,
    pub semantic: SemanticEvidence,
    pub empirical: EmpiricalEvidence,
    pub maintainer: &'static str,
    pub recorded_at: &'static str,
}

/// Qualified adapter records, newest first.
pub static REGISTRY: &[QualificationRecord] = &[QualificationRecord {
    identity: AdapterIdentity {
        backend: "qdrant",
        adapter_digest: QDRANT_ADAPTER_DIGEST,
        client_version: env!("CARGO_PKG_VERSION"),
        config_fingerprint: DEFAULT_CONFIG_FINGERPRINT,
    },
    server_version_range: ">=1.0.0,<2.0.0",
    semantic: SemanticEvidence {
        source: "Qdrant documentation: API - Points, Update, and Read operations",
        source_version: "Qdrant 1.20 documentation",
        semantics: "An acknowledged upsert or delete is accepted but not necessarily immediately visible; both are eventually visible in both directions, with no permanent invisibility or resurrection. Read-after-write visibility is not guaranteed.",
    },
    empirical: EmpiricalEvidence {
        test_run: "code-memory-rs Stage B Qdrant conformance run",
        provider_version: "1.20.3",
        client_version: env!("CARGO_PKG_VERSION"),
        adapter_digest: QDRANT_ADAPTER_DIGEST,
        config_fingerprint: DEFAULT_CONFIG_FINGERPRINT,
        observation_window: "bounded polling: up to 20 polls at 250 ms intervals, 5 s maximum per visibility claim",
    },
    maintainer: "code-memory maintainers (repository data)",
    recorded_at: "2026-12-21",
}];

/// Whether `digest` is a trustworthy adapter identity digest.
///
/// 64 lowercase hexadecimal characters. An unchecked build label is not a
/// digest and never qualifies.
pub fn is_trustworthy_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// Find the qualified record matching all four identity components.
pub fn find_qualification(
    backend: &str,
    adapter_digest: &str,
    client_version: &str,
    config_fingerprint: &str,
) -> Option<&'static QualificationRecord> {
    REGISTRY.iter().find(|record| {
        record.identity.backend == backend
            && record.identity.adapter_digest == adapter_digest
            && record.identity.client_version == client_version
            && record.identity.config_fingerprint == config_fingerprint
    })
}

/// Compare a dotted version against a comma-separated range of comparisons.
///
/// Supported operators: `>=`, `<=`, `>`, `<`, `=`. Comparison is on the numeric
/// `major.minor.patch` triple; a fourth component is ignored.
pub fn version_in_range(version: &str, range: &str) -> bool {
    let observed = match parse_version(version) {
        Some(value) => value,
        None => return false,
    };
    range
        .split(',')
        .map(str::trim)
        .filter(|clause| !clause.is_empty())
        .all(|clause| clause_satisfied(&observed, clause))
}

fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split('.');
    let major = parts.next()?.trim().parse().ok()?;
    let minor = parts.next()?.trim().parse().ok()?;
    let patch = parts.next()?.trim().parse().ok()?;
    Some((major, minor, patch))
}

fn clause_satisfied(observed: &(u64, u64, u64), clause: &str) -> bool {
    let (operator, version) = if let Some(rest) = clause.strip_prefix(">=") {
        (">=", rest)
    } else if let Some(rest) = clause.strip_prefix("<=") {
        ("<=", rest)
    } else if let Some(rest) = clause.strip_prefix('=') {
        ("=", rest)
    } else if let Some(rest) = clause.strip_prefix('>') {
        (">", rest)
    } else if let Some(rest) = clause.strip_prefix('<') {
        ("<", rest)
    } else {
        ("=", clause)
    };
    let bound = match parse_version(version) {
        Some(value) => value,
        None => return false,
    };
    let observed = *observed;
    match operator {
        ">=" => observed >= bound,
        "<=" => observed <= bound,
        ">" => observed > bound,
        "<" => observed < bound,
        _ => observed == bound,
    }
}
