//! Backend factory and startup qualification gate.
//!
//! Mirrors `code_memory.backends.factory`. The application layer receives a
//! [`crate::contract::VectorStoreBackend`] and never a provider client type, so
//! the live execution path cannot reach around the contract.
//!
//! Qualification happens in two stages: synchronous identity checks at
//! construction, then an asynchronous check that the running provider's server
//! version falls inside the qualified range. Anything unqualified is rejected
//! before normal application traffic.

use std::sync::Arc;

use crate::capabilities::MANDATORY_CAPABILITIES;
use crate::config::Settings;
use crate::contract::VectorStoreBackend;
use crate::errors::VectorStoreError;
use crate::qdrant::QdrantBackend;
use crate::qualification::{find_qualification, is_trustworthy_digest, version_in_range};
use crate::tuning::{ConfigMode, TuningReport, resolve_profile};

/// Backends the factory can construct.
pub const SUPPORTED_BACKENDS: &[&str] = &["qdrant"];

/// Names of every backend the factory can construct.
pub fn available_backends() -> Vec<&'static str> {
    SUPPORTED_BACKENDS.to_vec()
}

/// A constructed backend together with the concrete adapter it wraps.
///
/// The concrete handle exists so the asynchronous qualification stage can read
/// the provider server version; callers still program against the contract.
pub struct CreatedBackend {
    pub backend: Arc<dyn VectorStoreBackend>,
    pub qdrant: Arc<QdrantBackend>,
    pub tuning_report: TuningReport,
}

/// Construct and qualify a backend for the given settings.
pub fn create_backend(settings: &Settings) -> Result<CreatedBackend, VectorStoreError> {
    let backend = match settings.vector_backend.as_str() {
        "qdrant" => QdrantBackend::new(
            &settings.qdrant_url,
            settings.qdrant_api_key.as_deref(),
            settings.collections(),
        )?,
        other => {
            return Err(VectorStoreError::config(
                format!(
                    "Unknown vector backend {:?}; supported backends: {}",
                    other,
                    SUPPORTED_BACKENDS.join(", ")
                ),
                "config",
            ));
        }
    };

    check_trustworthy_identity(&backend, settings)?;

    let capabilities = backend.capabilities();
    let missing = capabilities.missing_mandatory();
    if !missing.is_empty() {
        return Err(VectorStoreError::config(
            format!(
                "Backend {:?} does not implement mandatory capabilities: {}",
                backend.name(),
                missing.join(", ")
            ),
            "config",
        ));
    }

    let profile = resolve_profile(
        settings.vector_tuning_profile.as_deref(),
        settings.vector_config_mode,
    )?;

    let applied = match settings.vector_config_mode {
        ConfigMode::Compatibility => false,
        ConfigMode::NativeTuned => {
            let mappings = backend.tuning_mappings();
            let knob_set = mappings.get(&profile.name).cloned().unwrap_or_default();
            if knob_set.is_empty() {
                return Err(VectorStoreError::config(
                    format!(
                        "Backend {:?} has no measured tuning mapping for profile {:?}; native_tuned mode requires one",
                        backend.name(),
                        profile.name
                    ),
                    "config",
                ));
            }
            backend.apply_tuning(&knob_set)?;
            true
        }
    };

    let unsupported: Vec<String> = profile
        .knobs
        .keys()
        .filter(|key| {
            !backend
                .tuning_mappings()
                .get(&profile.name)
                .map(|m| m.contains_key(*key))
                .unwrap_or(false)
        })
        .cloned()
        .collect();

    let report = TuningReport {
        requested_profile: profile.name.clone(),
        mode: settings.vector_config_mode,
        applied,
        effective_settings: backend.tuning_knobs(),
        unsupported_settings: unsupported,
    };
    backend.set_tuning_report(report.clone());

    let concrete: Arc<QdrantBackend> = Arc::new(backend);
    Ok(CreatedBackend {
        backend: concrete.clone(),
        qdrant: concrete,
        tuning_report: report,
    })
}

/// Synchronous identity checks: digest, client version, fingerprint, registry.
fn check_trustworthy_identity(
    backend: &QdrantBackend,
    settings: &Settings,
) -> Result<(), VectorStoreError> {
    let digest = backend.adapter_digest();
    let client_version = backend.client_version();
    let fingerprint = settings.config_fingerprint();

    if !is_trustworthy_digest(&digest) {
        return Err(VectorStoreError::config(
            format!(
                "Adapter {:?} has no trustworthy identity digest; a dirty or unidentifiable build is not qualified",
                backend.name()
            ),
            "qualification",
        ));
    }
    if client_version.trim().is_empty() || client_version == "unknown" {
        return Err(VectorStoreError::config(
            "Adapter client version is unknown; the client package version is required for qualification",
            "qualification",
        ));
    }
    if !is_trustworthy_digest(&fingerprint) {
        return Err(VectorStoreError::config(
            "Configuration fingerprint is malformed; consistency-relevant settings cannot be identified",
            "qualification",
        ));
    }

    find_qualification(backend.name(), &digest, client_version, &fingerprint)
        .map(|_| ())
        .ok_or_else(|| {
            VectorStoreError::config(
                format!(
                    "No qualification record for backend {:?} with adapter digest {} and configuration fingerprint {}; absent evidence is not consent",
                    backend.name(),
                    &digest[..12],
                    &fingerprint[..12],
                ),
                "qualification",
            )
        })
}

/// Asynchronous qualification: the running provider must be inside the
/// qualified server version range.
pub async fn validate_qualification(
    backend: &QdrantBackend,
    settings: &Settings,
) -> Result<(), VectorStoreError> {
    check_trustworthy_identity(backend, settings)?;

    let digest = backend.adapter_digest();
    let client_version = backend.client_version();
    let fingerprint = settings.config_fingerprint();
    let record = find_qualification(backend.name(), &digest, client_version, &fingerprint)
        .ok_or_else(|| {
            VectorStoreError::config(
                "Qualification record disappeared between stages; absent evidence is not consent",
                "qualification",
            )
        })?;

    let server_version = backend.discover_server_version().await?;
    if !version_in_range(&server_version, record.server_version_range) {
        return Err(VectorStoreError::capability(
            format!(
                "Qdrant server version {} is outside the qualified range {}; the adapter is not qualified for this provider",
                server_version, record.server_version_range
            ),
            "",
            "qualification",
        ));
    }

    tracing::info!(
        backend = backend.name(),
        server_version = %server_version,
        client_version = client_version,
        "Qdrant backend qualified"
    );
    Ok(())
}

/// Mandatory capability names used by callers that must not be downgraded.
pub const MANDATORY: &[&str] = MANDATORY_CAPABILITIES;
