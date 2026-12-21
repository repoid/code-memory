//! Provider-independent vector-backend contract.
//!
//! Mirrors `code_memory.backends.base`. This is the portable compatibility
//! layer: the operations and semantic guarantees every backend must satisfy so
//! that one deployment can run against a different vector store without changing
//! behaviour. Optional capabilities extend this contract and never replace it;
//! an unsupported mandatory capability returns a `CapabilityError` instead of
//! downgrading.
//!
//! PostgreSQL remains authoritative for ownership and snapshot membership
//! (OD-8). A backend executes writes and reads; it never decides membership. The
//! write ordering is PG-first: callers commit the metadata row before handing the
//! point here, and nothing rolls back on failure.

use std::collections::{BTreeMap, HashSet};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::capabilities::BackendCapabilities;
use crate::errors::VectorStoreError;
use crate::tuning::TuningReport;

/// Backend payload fields, backend-neutral.
pub type Payload = Map<String, Value>;

/// Distance metric for vector comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Distance {
    Cosine,
    Euclid,
    Dot,
    Manhattan,
}

impl Distance {
    pub const ALL: [Distance; 4] = [
        Distance::Cosine,
        Distance::Euclid,
        Distance::Dot,
        Distance::Manhattan,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Cosine => "cosine",
            Self::Euclid => "euclid",
            Self::Dot => "dot",
            Self::Manhattan => "manhattan",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Distance::ALL.into_iter().find(|d| d.as_str() == name)
    }
}

/// One embeddable row: its UUID, the text to embed, and scope payload.
#[derive(Debug, Clone)]
pub struct VectorRecord {
    pub id: Uuid,
    pub text: String,
    pub payload: Payload,
}

/// An already-embedded record ready for the backend to write.
#[derive(Debug, Clone)]
pub struct VectorPoint {
    pub id: Uuid,
    pub vector: Vec<f64>,
    pub payload: Payload,
}

/// A point read back from a backend, with its vector when requested.
#[derive(Debug, Clone)]
pub struct RetrievedPoint {
    pub id: Uuid,
    pub vector: Option<Vec<f64>>,
    pub payload: Payload,
}

/// One metadata filter condition.
///
/// `value` selects an exact match; `values` selects any-of. The two are mutually
/// exclusive, which keeps the expression translatable across backends with very
/// different filter syntaxes.
#[derive(Debug, Clone)]
pub struct FilterCondition {
    pub key: String,
    pub value: Option<Value>,
    pub values: Vec<Value>,
}

impl FilterCondition {
    pub fn new(
        key: impl Into<String>,
        value: Option<Value>,
        values: Vec<Value>,
    ) -> Result<Self, VectorStoreError> {
        let key = key.into();
        let has_value = value.is_some();
        let has_values = !values.is_empty();
        if !has_value && !has_values {
            return Err(VectorStoreError::config(
                format!("FilterCondition requires either 'value' or 'values' (key {key:?})"),
                "contract",
            ));
        }
        if has_value && has_values {
            return Err(VectorStoreError::config(
                format!(
                    "FilterCondition accepts either 'value' or 'values', not both (key {key:?})"
                ),
                "contract",
            ));
        }
        Ok(Self { key, value, values })
    }

    /// An exact-match condition.
    pub fn exact(key: impl Into<String>, value: Value) -> Result<Self, VectorStoreError> {
        Self::new(key, Some(value), Vec::new())
    }

    /// An any-of condition.
    pub fn any_of(key: impl Into<String>, values: Vec<Value>) -> Result<Self, VectorStoreError> {
        Self::new(key, None, values)
    }
}

/// A conjunction of conditions, always required for scope isolation.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub must: Vec<FilterCondition>,
}

/// One normalized search result, independent of backend response shape.
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub id: Uuid,
    pub score: f64,
    pub payload: Payload,
}

/// One batched operation: upsert points, or delete ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchOpKind {
    Upsert,
    Delete,
}

#[derive(Debug, Clone)]
pub struct BatchOp {
    pub kind: BatchOpKind,
    pub points: Vec<VectorPoint>,
    pub ids: Vec<Uuid>,
}

/// Outcome of a batch operation, including per-record fallback results.
#[derive(Debug, Clone)]
pub struct BatchResult {
    pub succeeded: usize,
    pub failed: usize,
    pub failures: Vec<(Uuid, String)>,
}

/// Reachability plus configured collection status.
#[derive(Debug, Clone, Serialize)]
pub struct HealthReport {
    pub collections: BTreeMap<String, String>,
}

/// Name, dimensions, distance, point count, and index status.
#[derive(Debug, Clone, Serialize)]
pub struct CollectionInfo {
    pub name: String,
    pub dimensions: Option<u32>,
    pub distance: Option<String>,
    pub points_count: Option<u64>,
    pub indexed: Option<String>,
    pub payload_schema: Vec<String>,
}

/// Mandatory contract every vector backend implements.
#[async_trait]
pub trait VectorStoreBackend: Send + Sync {
    /// Backend identifier, e.g. `qdrant`.
    fn name(&self) -> &'static str;

    /// Declared capability descriptor for this backend.
    fn capabilities(&self) -> BackendCapabilities;

    /// Return a `CapabilityError` when the backend lacks `capability`.
    fn require(&self, capability: &str) -> Result<(), VectorStoreError> {
        match self.capabilities().supports(capability) {
            Some(true) => Ok(()),
            Some(false) => Err(VectorStoreError::capability(
                format!(
                    "Backend {:?} does not support mandatory capability {:?}",
                    self.name(),
                    capability
                ),
                "",
                "",
            )),
            None => Err(VectorStoreError::capability(
                format!("Unknown capability: {:?}", capability),
                "",
                "",
            )),
        }
    }

    /// Implemented tuning profile-name to knob mappings for this backend.
    ///
    /// An empty result means no profile has been measured for this backend, so
    /// selecting `native_tuned` fails clearly instead of silently no-oping.
    fn tuning_mappings(&self) -> BTreeMap<String, BTreeMap<String, Value>> {
        BTreeMap::new()
    }

    /// Tuning resolution outcome, set by the factory. `None` until configured.
    fn tuning_report(&self) -> Option<TuningReport> {
        None
    }

    /// Establish the client. Idempotent.
    async fn initialize(&self) -> Result<(), VectorStoreError>;

    /// Reachability plus configured collection status. Never creates.
    async fn health(&self) -> Result<HealthReport, VectorStoreError>;

    /// Compatibility alias for [`VectorStoreBackend::health`].
    async fn check(&self) -> Result<HealthReport, VectorStoreError> {
        self.health().await
    }

    /// Create or validate a collection. Returns `true` when created.
    ///
    /// An existing collection whose vector configuration differs returns a
    /// `CollectionConfigError`.
    async fn ensure_collection(
        &self,
        name: &str,
        dimensions: usize,
        distance: Distance,
    ) -> Result<bool, VectorStoreError>;

    /// Idempotent upsert by id. Returns the number written.
    async fn upsert(
        &self,
        collection: &str,
        points: &[VectorPoint],
    ) -> Result<usize, VectorStoreError>;

    /// Idempotent delete by id. Returns the number deleted.
    async fn delete(&self, collection: &str, ids: &[Uuid]) -> Result<usize, VectorStoreError>;

    /// Retrieve points by id, including vector values when requested.
    ///
    /// Required for migration transfer without re-embedding.
    async fn get_by_ids(
        &self,
        collection: &str,
        ids: &[Uuid],
        with_vectors: bool,
    ) -> Result<Vec<RetrievedPoint>, VectorStoreError>;

    /// Which of `ids` already exist. Used by skip-existing writes.
    async fn existing_ids(
        &self,
        collection: &str,
        ids: &[Uuid],
    ) -> Result<HashSet<Uuid>, VectorStoreError>;

    /// Batched upsert/delete where supported, with per-record fallback.
    async fn batch(
        &self,
        collection: &str,
        ops: &[BatchOp],
    ) -> Result<BatchResult, VectorStoreError>;

    /// Dense ANN search with metadata filtering.
    async fn search(
        &self,
        collection: &str,
        vector: &[f64],
        filters: &Filter,
        limit: usize,
        with_payload: bool,
    ) -> Result<Vec<SearchHit>, VectorStoreError>;

    /// Portable scan: return up to `limit` points starting after the opaque
    /// `cursor`, plus the next opaque cursor (`None` when exhausted).
    ///
    /// The cursor is opaque to callers: backends pass it through unchanged. This
    /// is the contract extension that lets reconciliation scan a backend without
    /// depending on its native pagination shape.
    async fn scroll(
        &self,
        collection: &str,
        limit: usize,
        cursor: Option<&str>,
        with_payload: bool,
        with_vectors: bool,
    ) -> Result<(Vec<RetrievedPoint>, Option<String>), VectorStoreError>;

    /// Name, dimensions, distance, point count, and index status.
    async fn collection_info(&self, collection: &str) -> Result<CollectionInfo, VectorStoreError>;

    /// Release resources. Idempotent.
    async fn close(&self) -> Result<(), VectorStoreError>;
}
