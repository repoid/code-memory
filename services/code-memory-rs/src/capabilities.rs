//! Backend capability descriptors: data, not code.
//!
//! Mirrors `code_memory.backends.capabilities`. A capability descriptor declares
//! what a backend supports so configuration can be validated before the
//! deployment starts. Mandatory capabilities are the portable compatibility
//! contract; optional capabilities extend it and never replace it. An
//! unsupported mandatory capability fails validation instead of silently
//! downgrading.
//!
//! Capability support is reported in three distinct layers so a provider's
//! native support is never mistaken for something Code Memory can invoke:
//!
//! 1. `mandatory` / `optional` describe what the Code Memory adapter implements
//!    and exposes through the portable contract. These are the only capabilities
//!    runtime negotiation may rely on.
//! 2. `native_capabilities` describes features the underlying provider supports
//!    that the adapter does not yet expose. Informational only; never negotiated.
//! 3. Version provenance is reported separately for the adapter implementation,
//!    the client package, and the server (`version`, `client_version`,
//!    `server_version`), so a reported version is never ambiguous about what it
//!    identifies.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::contract::Distance;

/// Capabilities every backend must provide through the portable contract.
pub const MANDATORY_CAPABILITIES: &[&str] = &[
    "dense_search",
    "metadata_filtering",
    "crud",
    "get_by_ids_with_vectors",
    "batch_interface",
];

/// Capabilities that extend the contract and never replace it.
pub const OPTIONAL_CAPABILITIES: &[&str] = &[
    "partial_update",
    "sparse_vectors",
    "hybrid_search",
    "full_text_search",
    "quantization",
    "advanced_ranking",
    "distributed_search",
    "replication",
];

/// What one backend supports, reported at startup and used for validation.
///
/// `version` identifies the Code Memory adapter implementation, not the
/// provider. `client_version` and `server_version` report the client package and
/// server versions separately (`"unknown"` when not detected). The boolean
/// capability fields describe adapter-exposed support; `native_capabilities`
/// records provider-native features the adapter does not expose.
#[derive(Debug, Clone, Serialize)]
pub struct BackendCapabilities {
    pub backend: String,
    pub version: String,
    pub dense_search: bool,
    pub metadata_filtering: bool,
    pub crud: bool,
    pub get_by_ids_with_vectors: bool,
    pub batch_interface: bool,
    pub partial_update: bool,
    pub sparse_vectors: bool,
    pub hybrid_search: bool,
    pub full_text_search: bool,
    pub quantization: bool,
    pub advanced_ranking: bool,
    pub distributed_search: bool,
    pub replication: bool,
    pub dimensions: usize,
    pub distance: Distance,
    pub notes: Vec<String>,
    pub client_version: String,
    pub server_version: String,
    pub native_capabilities: BTreeMap<String, bool>,
}

impl BackendCapabilities {
    /// Adapter-exposed mandatory capabilities, keyed by name.
    pub fn mandatory(&self) -> BTreeMap<&'static str, bool> {
        MANDATORY_CAPABILITIES
            .iter()
            .map(|&name| (name, self.supports(name).unwrap_or(false)))
            .collect()
    }

    /// Adapter-exposed optional capabilities, keyed by name.
    pub fn optional(&self) -> BTreeMap<&'static str, bool> {
        OPTIONAL_CAPABILITIES
            .iter()
            .map(|&name| (name, self.supports(name).unwrap_or(false)))
            .collect()
    }

    /// Mandatory capabilities this backend does not provide.
    pub fn missing_mandatory(&self) -> Vec<&'static str> {
        MANDATORY_CAPABILITIES
            .iter()
            .copied()
            .filter(|&name| !self.supports(name).unwrap_or(false))
            .collect()
    }

    /// Whether the adapter exposes `name` through the portable contract.
    ///
    /// Only adapter-exposed capabilities are negotiable; provider-native features
    /// live in [`BackendCapabilities::native_capabilities`]. Returns `None` for an
    /// unknown capability name, mirroring the Python `KeyError`.
    pub fn supports(&self, name: &str) -> Option<bool> {
        match name {
            "dense_search" => Some(self.dense_search),
            "metadata_filtering" => Some(self.metadata_filtering),
            "crud" => Some(self.crud),
            "get_by_ids_with_vectors" => Some(self.get_by_ids_with_vectors),
            "batch_interface" => Some(self.batch_interface),
            "partial_update" => Some(self.partial_update),
            "sparse_vectors" => Some(self.sparse_vectors),
            "hybrid_search" => Some(self.hybrid_search),
            "full_text_search" => Some(self.full_text_search),
            "quantization" => Some(self.quantization),
            "advanced_ranking" => Some(self.advanced_ranking),
            "distributed_search" => Some(self.distributed_search),
            "replication" => Some(self.replication),
            _ => None,
        }
    }

    /// Whether the provider natively supports `name` (informational only).
    pub fn native_support(&self, name: &str) -> bool {
        self.native_capabilities.get(name).copied().unwrap_or(false)
    }

    /// The descriptor as a JSON value, for startup reporting.
    pub fn as_dict(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_default()
    }
}
