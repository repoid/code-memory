//! Application-layer result projections.
//!
//! These types carry structured dependency state; each transport projects them
//! onto its own wire shape (the REST projection lives in
//! [`crate::transport::rest::handlers`]).

use std::collections::BTreeMap;

/// One dependency's contribution to the readiness report.
///
/// Each dependency populates a distinct subset of the optional fields:
///
/// * PostgreSQL (available or not) populates only `name` and `available`.
/// * The vector backend populates `collections` when available, or `kind` and
///   `message` when unavailable.
/// * The embedding provider populates `models_available` and `model_count`
///   when available, or `message` when unavailable.
#[derive(Debug, Clone, Default)]
pub struct DependencyCheck {
    pub name: String,
    pub available: bool,
    /// Vector backend, available: configured collections and their status.
    pub collections: Option<BTreeMap<String, String>>,
    /// Vector backend, unavailable: the error kind.
    pub kind: Option<String>,
    /// Vector backend or embedding provider, unavailable: the failure message.
    pub message: Option<String>,
    /// Embedding provider, available: whether models are reachable.
    pub models_available: Option<bool>,
    /// Embedding provider, available: the number of models.
    pub model_count: Option<usize>,
}

/// Readiness of the service's dependencies.
#[derive(Debug, Clone)]
pub struct ReadinessReport {
    pub ready: bool,
    pub checks: Vec<DependencyCheck>,
}
