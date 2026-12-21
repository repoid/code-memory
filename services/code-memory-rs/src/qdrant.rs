//! Qdrant adapter: the sole initial provider behind the portable contract.
//!
//! Mirrors the behaviour of `code_memory.backends.qdrant` (MBR-01 incumbent):
//! unchanged collection names, UUID point ids carried as strings, the same
//! payload fields and filtering, 1024-dimension Cosine pinning, and the same
//! error semantics. Qdrant-specific types stay inside this module; callers only
//! ever see [`crate::contract::VectorStoreBackend`].
//!
//! ## Ownership
//!
//! The adapter owns its HTTP client when built with [`QdrantBackend::new`] and
//! closes it exactly once. Built with [`QdrantBackend::with_client`] the client is
//! borrowed, so [`QdrantBackend::close`] leaves it alone. Ownership is reported by
//! [`QdrantBackend::owns_client`] and the number of closes by
//! [`QdrantBackend::close_count`], which is what the lifecycle conformance tests
//! assert.
//!
//! ## Version provenance
//!
//! The Rust adapter embeds its HTTP client, so the crate version identifies the
//! client implementation. The Python adapter reports the `qdrant-client` package
//! version there. Both are recorded as `client_version` and never as `version`,
//! which always identifies the adapter implementation.
//!
//! ## Divergence from the Python adapter
//!
//! `reqwest::Client` has no base URL, so an injected client still needs the
//! server URL to build request paths. [`QdrantBackend::as_backend`] therefore
//! takes `url` in addition to the client, unlike Python's `as_backend(client)`.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, Method};
use serde_json::{Value, json};
use tracing::{debug, warn};
use uuid::Uuid;

use crate::capabilities::BackendCapabilities;
use crate::config::REQUIRED_EMBEDDING_DIMENSIONS;
use crate::contract::{
    BatchOp, BatchOpKind, BatchResult, CollectionInfo, Distance, Filter, HealthReport,
    RetrievedPoint, SearchHit, VectorPoint, VectorStoreBackend,
};
use crate::errors::VectorStoreError;
use crate::qualification::qdrant_source_digest;
use crate::tuning::TuningReport;

/// Adapter implementation identity: the Code Memory Rust adapter, not the provider.
pub const ADAPTER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Client implementation version. The Rust adapter embeds its HTTP client, so
/// this is the crate version; see the module documentation.
pub const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Backend identifier used by the contract and by configuration.
pub const BACKEND: &str = "qdrant";

/// Qdrant tuning parameters the adapter knows how to forward.
pub const TUNABLE_KEYS: &[&str] = &[
    "hnsw_ef",
    "exact",
    "indexed_only",
    "acorn",
    "quantization",
    "deleted_threshold",
    "vacuum_min_vector_number",
    "default_segment_number",
    "max_segment_size",
    "memmap_threshold",
    "indexing_threshold",
    "flush_interval_sec",
    "max_optimization_threads",
    "prevent_unoptimized",
];

/// Payload fields indexed by UUID.
pub const UUID_PAYLOAD_FIELDS: &[&str] = &["project_id", "repository_id", "branch_id"];

/// Payload fields indexed as keywords.
pub const KEYWORD_PAYLOAD_FIELDS: &[&str] = &["commit_sha", "scope", "content_hash"];

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Normalized transport or HTTP failure, reported as a category only.
#[derive(Debug)]
enum HttpError {
    Transport(&'static str),
    Status(u16),
}

impl HttpError {
    /// The category reported by the live path, never the driver message.
    fn category(&self) -> String {
        match self {
            Self::Transport(category) => (*category).to_string(),
            Self::Status(status) => format!("http-{}", status),
        }
    }
}

fn category_of(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timeout"
    } else if error.is_connect() {
        "connect"
    } else {
        "transport"
    }
}

/// Qdrant distance names are capitalized; the contract uses lowercase.
fn qdrant_distance_name(distance: Distance) -> &'static str {
    match distance {
        Distance::Cosine => "Cosine",
        Distance::Euclid => "Euclid",
        Distance::Dot => "Dot",
        Distance::Manhattan => "Manhattan",
    }
}

fn contract_distance_name(name: &str) -> Option<Distance> {
    Distance::ALL
        .into_iter()
        .find(|d| d.as_str().eq_ignore_ascii_case(name))
}

fn uuid_value(value: &Value) -> Option<Uuid> {
    match value {
        Value::String(text) => Uuid::parse_str(text).ok(),
        other => other.as_str().and_then(|text| Uuid::parse_str(text).ok()),
    }
}

fn point_vector(value: &Value) -> Option<Vec<f64>> {
    match value {
        Value::Array(items) => items
            .iter()
            .map(|item| item.as_f64().unwrap_or_default())
            .collect::<Vec<f64>>()
            .into(),
        Value::Object(map) => map.values().next().and_then(|v| match v {
            Value::Array(items) => Some(
                items
                    .iter()
                    .map(|item| item.as_f64().unwrap_or_default())
                    .collect::<Vec<f64>>(),
            ),
            _ => None,
        }),
        _ => None,
    }
}

/// Build an owned HTTP client. Authentication is attached per request so a
/// caller-supplied client can carry its own credentials.
fn build_client() -> Result<Client, VectorStoreError> {
    Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT)
        .user_agent(format!("code-memory-rs/{ADAPTER_VERSION}"))
        .build()
        .map_err(|error| {
            VectorStoreError::backend_unavailable(
                format!("Qdrant client failed: {}", category_of(&error)),
                "client",
            )
        })
}

/// One backend instance sharing an inner client and its ownership flag.
#[derive(Clone)]
pub struct QdrantBackend {
    inner: Arc<Inner>,
}

struct Inner {
    client: Client,
    owns_client: bool,
    closed: AtomicBool,
    close_count: AtomicUsize,
    url: String,
    api_key: Option<String>,
    collections: Vec<String>,
    tuning_knobs: Mutex<BTreeMap<String, Value>>,
    tuning_report: Mutex<Option<TuningReport>>,
}

impl QdrantBackend {
    /// Construct an adapter that owns its client and closes it on [`close`].
    pub fn new(
        url: &str,
        api_key: Option<&str>,
        collections: Vec<String>,
    ) -> Result<Self, VectorStoreError> {
        Ok(Self {
            inner: Arc::new(Inner {
                client: build_client()?,
                owns_client: true,
                closed: AtomicBool::new(false),
                close_count: AtomicUsize::new(0),
                url: url.to_string(),
                api_key: api_key.map(str::to_string),
                collections,
                tuning_knobs: Mutex::new(BTreeMap::new()),
                tuning_report: Mutex::new(None),
            }),
        })
    }

    /// Construct an adapter borrowing a caller-owned client.
    ///
    /// `api_key` is attached per request when supplied, so the caller may build
    /// the client with its own transport settings and leave authentication to the
    /// adapter. The adapter never closes a borrowed client.
    pub fn with_client(
        client: Client,
        url: &str,
        api_key: Option<&str>,
        collections: Vec<String>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                client,
                owns_client: false,
                closed: AtomicBool::new(false),
                close_count: AtomicUsize::new(0),
                url: url.to_string(),
                api_key: api_key.map(str::to_string),
                collections,
                tuning_knobs: Mutex::new(BTreeMap::new()),
                tuning_report: Mutex::new(None),
            }),
        }
    }

    /// Wrap a caller-owned client for the contract, mirroring Python's
    /// `as_backend(client)` plus the URL that `reqwest` has no place to store.
    pub fn as_backend(
        client: Client,
        url: &str,
        collections: Vec<String>,
    ) -> Arc<dyn VectorStoreBackend> {
        Arc::new(Self::with_client(client, url, None, collections))
    }

    pub fn url(&self) -> &str {
        &self.inner.url
    }

    pub fn collections(&self) -> &[String] {
        &self.inner.collections
    }

    pub fn owns_client(&self) -> bool {
        self.inner.owns_client
    }

    pub fn close_count(&self) -> usize {
        self.inner.close_count.load(Ordering::Acquire)
    }

    pub fn client_version(&self) -> &'static str {
        CLIENT_VERSION
    }

    /// Trustworthy digest of this adapter's exact source, used by qualification.
    pub fn adapter_digest(&self) -> String {
        qdrant_source_digest()
    }

    /// Provider server version, read from the server root document.
    ///
    /// An unreachable or unparsable server is a `BackendUnavailable`, never a
    /// silently accepted `"unknown"`.
    pub async fn discover_server_version(&self) -> Result<String, VectorStoreError> {
        let body = self
            .send(Method::GET, &format!("{}/", self.inner.url), None)
            .await
            .map_err(|error| {
                VectorStoreError::backend_unavailable(
                    format!(
                        "Qdrant server version discovery failed: {}",
                        error.category()
                    ),
                    "qualification",
                )
            })?;
        body.get("version")
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|version| !version.trim().is_empty())
            .ok_or_else(|| {
                VectorStoreError::backend_unavailable(
                    "Qdrant server version discovery failed: version absent",
                    "qualification",
                )
            })
    }

    pub fn tuning_knobs(&self) -> BTreeMap<String, Value> {
        self.inner
            .tuning_knobs
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// Forward tuned parameters to the backend, rejecting unknown knobs.
    pub fn apply_tuning(&self, knobs: &BTreeMap<String, Value>) -> Result<(), VectorStoreError> {
        for key in knobs.keys() {
            if !TUNABLE_KEYS.contains(&key.as_str()) {
                return Err(VectorStoreError::capability(
                    format!(
                        "Qdrant tuning knob {:?} is not supported; supported knobs: {}",
                        key,
                        TUNABLE_KEYS.join(", ")
                    ),
                    "",
                    "tuning",
                ));
            }
        }
        *self
            .inner
            .tuning_knobs
            .lock()
            .map_err(|_| VectorStoreError::config("Tuning state lock poisoned", "tuning"))? =
            knobs.clone();
        Ok(())
    }

    pub fn set_tuning_report(&self, report: TuningReport) {
        if let Ok(mut guard) = self.inner.tuning_report.lock() {
            *guard = Some(report);
        }
    }

    pub fn tuning_report(&self) -> Option<TuningReport> {
        self.inner
            .tuning_report
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// Send one request and return the parsed body.
    async fn send(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<Value, HttpError> {
        let mut request = self.inner.client.request(method, url);
        if let Some(api_key) = &self.inner.api_key {
            request = request.header("api-key", api_key.as_str());
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request
            .send()
            .await
            .map_err(|error| HttpError::Transport(category_of(&error)))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|error| HttpError::Transport(category_of(&error)))?;
        let parsed: Value = if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::Null)
        };
        if !status.is_success() {
            let message = parsed
                .pointer("/status/error")
                .and_then(Value::as_str)
                .unwrap_or("");
            tracing::debug!(
                status = status.as_u16(),
                detail = message,
                "Qdrant request failed"
            );
            return Err(HttpError::Status(status.as_u16()));
        }
        Ok(parsed)
    }

    fn collection_path(&self, collection: &str) -> String {
        format!("{}/collections/{}", self.inner.url, collection)
    }

    fn points_path(&self, collection: &str) -> String {
        format!("{}/collections/{}/points", self.inner.url, collection)
    }

    /// Ensure payload indexes exist for the scope-isolation and keyword fields.
    ///
    /// Idempotent: only fields absent from `payload_schema` are created.
    async fn ensure_payload_indexes(&self, collection: &str) -> Result<(), VectorStoreError> {
        let info = self
            .send(Method::GET, &self.collection_path(collection), None)
            .await
            .map_err(|error| {
                VectorStoreError::sync(
                    format!("Qdrant payload index read failed: {}", error.category()),
                    collection,
                    Vec::new(),
                    "ensure_collection",
                )
            })?;
        let schema = info
            .get("result")
            .and_then(|result| result.get("payload_schema"));
        let existing: HashSet<String> = schema
            .and_then(Value::as_object)
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default();
        let mut wanted: Vec<(&str, &str)> = Vec::new();
        for field in UUID_PAYLOAD_FIELDS {
            if !existing.contains(*field) {
                wanted.push((field, "uuid"));
            }
        }
        for field in KEYWORD_PAYLOAD_FIELDS {
            if !existing.contains(*field) {
                wanted.push((field, "keyword"));
            }
        }
        for (field, schema_type) in wanted {
            self.send(
                Method::PUT,
                &format!("{}/index", self.collection_path(collection)),
                Some(&json!({"field_name": field, "field_schema": {"type": schema_type}})),
            )
            .await
            .map_err(|error| {
                warn!(
                    field,
                    kind = error.category(),
                    "Qdrant payload index creation failed"
                );
                VectorStoreError::sync(
                    format!("Qdrant payload index creation failed: {}", error.category()),
                    collection,
                    Vec::new(),
                    "ensure_collection",
                )
            })?;
        }
        Ok(())
    }
}

/// Verify that an existing collection carries the requested vector shape.
fn verify_collection_config(
    body: &Value,
    name: &str,
    dimensions: usize,
    distance: Distance,
) -> Result<(), VectorStoreError> {
    let config = body.get("result").and_then(|r| r.get("config"));
    let params = config
        .and_then(|c| c.get("params"))
        .and_then(|p| p.get("vectors"));
    let size = params.and_then(|v| v.get("size")).and_then(Value::as_u64);
    let remote_distance = params
        .and_then(|v| v.get("distance"))
        .and_then(Value::as_str)
        .and_then(contract_distance_name);
    match (size, remote_distance) {
        (Some(size), Some(remote_distance)) => {
            if size as usize != dimensions || remote_distance != distance {
                return Err(VectorStoreError::collection_config(
                    format!(
                        "Collection {:?} is configured for {} dimensions with {:?} distance; expected {} dimensions with {:?} distance",
                        name,
                        size,
                        remote_distance.as_str(),
                        dimensions,
                        distance.as_str()
                    ),
                    name,
                    "ensure_collection",
                ));
            }
            Ok(())
        }
        _ => Err(VectorStoreError::collection_config(
            format!(
                "Collection {:?} reports no named vector configuration",
                name
            ),
            name,
            "ensure_collection",
        )),
    }
}

#[async_trait]
impl VectorStoreBackend for QdrantBackend {
    fn name(&self) -> &'static str {
        BACKEND
    }

    fn capabilities(&self) -> BackendCapabilities {
        let mut native = BTreeMap::new();
        for name in [
            "partial_update",
            "sparse_vectors",
            "hybrid_search",
            "full_text_search",
            "quantization",
            "distributed_search",
            "replication",
        ] {
            native.insert(name.to_string(), true);
        }
        native.insert("advanced_ranking".to_string(), false);
        BackendCapabilities {
            backend: BACKEND.to_string(),
            version: ADAPTER_VERSION.to_string(),
            dense_search: true,
            metadata_filtering: true,
            crud: true,
            get_by_ids_with_vectors: true,
            batch_interface: true,
            partial_update: false,
            sparse_vectors: false,
            hybrid_search: false,
            full_text_search: false,
            quantization: false,
            advanced_ranking: false,
            distributed_search: false,
            replication: false,
            dimensions: REQUIRED_EMBEDDING_DIMENSIONS,
            distance: Distance::Cosine,
            notes: vec![
                "Adapter exposes the portable contract only; native features are listed in native_capabilities and are not negotiated.".to_string(),
            ],
            client_version: CLIENT_VERSION.to_string(),
            server_version: "unknown".to_string(),
            native_capabilities: native,
        }
    }

    async fn initialize(&self) -> Result<(), VectorStoreError> {
        self.send(Method::GET, &format!("{}/", self.inner.url), None)
            .await
            .map(|_| ())
            .map_err(|error| {
                VectorStoreError::backend_unavailable(
                    format!("Qdrant initialize failed: {}", error.category()),
                    "initialize",
                )
            })
    }

    async fn health(&self) -> Result<HealthReport, VectorStoreError> {
        let body = self
            .send(
                Method::GET,
                &format!("{}/collections", self.inner.url),
                None,
            )
            .await
            .map_err(|error| {
                VectorStoreError::backend_unavailable(
                    format!("Qdrant health failed: {}", error.category()),
                    "health",
                )
            })?;
        let present: HashSet<String> = body
            .get("result")
            .and_then(|r| r.get("collections"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get("name").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let mut collections = BTreeMap::new();
        for name in &self.inner.collections {
            collections.insert(
                name.clone(),
                if present.contains(name) {
                    "present"
                } else {
                    "missing"
                }
                .to_string(),
            );
        }
        Ok(HealthReport { collections })
    }

    async fn ensure_collection(
        &self,
        name: &str,
        dimensions: usize,
        distance: Distance,
    ) -> Result<bool, VectorStoreError> {
        let existing = self
            .send(Method::GET, &self.collection_path(name), None)
            .await;
        match existing {
            Ok(body) => {
                verify_collection_config(&body, name, dimensions, distance)?;
                self.ensure_payload_indexes(name).await?;
                Ok(false)
            }
            Err(HttpError::Status(404)) => {
                match self
                    .send(
                        Method::PUT,
                        &self.collection_path(name),
                        Some(&json!({"vectors": {"size": dimensions, "distance": qdrant_distance_name(distance)}})),
                    )
                    .await
                {
                    Ok(_) => {
                        debug!(collection = name, "Qdrant collection created");
                        self.ensure_payload_indexes(name).await?;
                        Ok(true)
                    }
                    Err(HttpError::Status(409)) => {
                        let body = self
                            .send(Method::GET, &self.collection_path(name), None)
                            .await
                            .map_err(|error| {
                                VectorStoreError::sync(
                                    format!(
                                        "Qdrant collection validation failed: {}",
                                        error.category()
                                    ),
                                    name,
                                    Vec::new(),
                                    "ensure_collection",
                                )
                            })?;
                        verify_collection_config(&body, name, dimensions, distance)?;
                        self.ensure_payload_indexes(name).await?;
                        Ok(false)
                    }
                    Err(error) => Err(VectorStoreError::sync(
                        format!("Qdrant collection creation failed: {}", error.category()),
                        name,
                        Vec::new(),
                        "ensure_collection",
                    )),
                }
            }
            Err(error) => Err(VectorStoreError::sync(
                format!("Qdrant collection validation failed: {}", error.category()),
                name,
                Vec::new(),
                "ensure_collection",
            )),
        }
    }

    async fn upsert(
        &self,
        collection: &str,
        points: &[VectorPoint],
    ) -> Result<usize, VectorStoreError> {
        if points.is_empty() {
            return Ok(0);
        }
        let body = json!({"points": points.iter().map(|point| json!({
            "id": point.id.to_string(),
            "vector": point.vector,
            "payload": point.payload,
        })).collect::<Vec<Value>>()});
        self.send(Method::PUT, &self.points_path(collection), Some(&body))
            .await
            .map_err(|error| {
                VectorStoreError::sync(
                    format!("Qdrant upsert failed: {}", error.category()),
                    collection,
                    points.iter().map(|point| point.id).collect(),
                    "upsert",
                )
            })?;
        Ok(points.len())
    }

    async fn delete(&self, collection: &str, ids: &[Uuid]) -> Result<usize, VectorStoreError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let body = json!({"points": ids.iter().map(|id| id.to_string()).collect::<Vec<String>>()});
        self.send(
            Method::POST,
            &format!("{}/points/delete", self.collection_path(collection)),
            Some(&body),
        )
        .await
        .map_err(|error| {
            VectorStoreError::sync(
                format!("Qdrant delete failed: {}", error.category()),
                collection,
                ids.to_vec(),
                "delete",
            )
        })?;
        Ok(ids.len())
    }

    async fn get_by_ids(
        &self,
        collection: &str,
        ids: &[Uuid],
        with_vectors: bool,
    ) -> Result<Vec<RetrievedPoint>, VectorStoreError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let body = json!({"ids": ids.iter().map(|id| id.to_string()).collect::<Vec<String>>(), "with_payload": true, "with_vectors": with_vectors});
        let result = self
            .send(Method::POST, &self.points_path(collection), Some(&body))
            .await
            .map_err(|error| {
                VectorStoreError::sync(
                    format!("Qdrant get-by-ids failed: {}", error.category()),
                    collection,
                    ids.to_vec(),
                    "get_by_ids",
                )
            })?
            .get("result")
            .cloned()
            .unwrap_or(Value::Null);
        let items = result.as_array().cloned().unwrap_or_default();
        items
            .into_iter()
            .map(|item| {
                let id = uuid_value(item.get("id").unwrap_or(&Value::Null)).ok_or_else(|| {
                    VectorStoreError::sync(
                        "Qdrant returned an unparsable point id",
                        collection,
                        Vec::new(),
                        "get_by_ids",
                    )
                })?;
                Ok(RetrievedPoint {
                    id,
                    vector: point_vector(item.get("vector").unwrap_or(&Value::Null)),
                    payload: item
                        .get("payload")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default(),
                })
            })
            .collect()
    }

    async fn existing_ids(
        &self,
        collection: &str,
        ids: &[Uuid],
    ) -> Result<HashSet<Uuid>, VectorStoreError> {
        if ids.is_empty() {
            return Ok(HashSet::new());
        }
        let body = json!({"ids": ids.iter().map(|id| id.to_string()).collect::<Vec<String>>(), "with_payload": false, "with_vectors": false});
        let result = self
            .send(Method::POST, &self.points_path(collection), Some(&body))
            .await
            .map_err(|error| {
                VectorStoreError::sync(
                    format!(
                        "Qdrant existing-ids enumeration failed: {}",
                        error.category()
                    ),
                    collection,
                    ids.to_vec(),
                    "existing_ids",
                )
            })?
            .get("result")
            .cloned()
            .unwrap_or(Value::Null);
        let items = result.as_array().cloned().unwrap_or_default();
        let mut found = HashSet::new();
        for item in items {
            if let Some(id) = uuid_value(item.get("id").unwrap_or(&Value::Null)) {
                found.insert(id);
            }
        }
        Ok(found)
    }

    async fn batch(
        &self,
        collection: &str,
        ops: &[BatchOp],
    ) -> Result<BatchResult, VectorStoreError> {
        let mut result = BatchResult {
            succeeded: 0,
            failed: 0,
            failures: Vec::new(),
        };
        for op in ops {
            match op.kind {
                BatchOpKind::Upsert => match self.upsert(collection, &op.points).await {
                    Ok(written) => result.succeeded += written,
                    Err(error) => {
                        result.failed += op.points.len();
                        result.failures.extend(
                            op.points
                                .iter()
                                .map(|point| (point.id, error.kind().to_string())),
                        );
                    }
                },
                BatchOpKind::Delete => match self.delete(collection, &op.ids).await {
                    Ok(deleted) => result.succeeded += deleted,
                    Err(error) => {
                        result.failed += op.ids.len();
                        result
                            .failures
                            .extend(op.ids.iter().map(|id| (*id, error.kind().to_string())));
                    }
                },
            }
        }
        Ok(result)
    }

    async fn search(
        &self,
        collection: &str,
        vector: &[f64],
        filters: &Filter,
        limit: usize,
        with_payload: bool,
    ) -> Result<Vec<SearchHit>, VectorStoreError> {
        let body = json!({
            "query": vector,
            "limit": limit,
            "with_payload": with_payload,
            "filter": build_filter(filters),
        });
        let result = self
            .send(
                Method::POST,
                &format!("{}/points/query", self.collection_path(collection)),
                Some(&body),
            )
            .await
            .map_err(|error| {
                VectorStoreError::sync(
                    format!("Qdrant search failed: {}", error.category()),
                    collection,
                    Vec::new(),
                    "search",
                )
            })?
            .get("result")
            .cloned()
            .unwrap_or(Value::Null);
        let items = result
            .get("points")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        items
            .into_iter()
            .map(|item| {
                let id = uuid_value(item.get("id").unwrap_or(&Value::Null)).ok_or_else(|| {
                    VectorStoreError::sync(
                        "Qdrant returned an unparsable point id",
                        collection,
                        Vec::new(),
                        "search",
                    )
                })?;
                Ok(SearchHit {
                    id,
                    score: item
                        .get("score")
                        .and_then(Value::as_f64)
                        .unwrap_or_default(),
                    payload: item
                        .get("payload")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default(),
                })
            })
            .collect()
    }

    async fn scroll(
        &self,
        collection: &str,
        limit: usize,
        cursor: Option<&str>,
        with_payload: bool,
        with_vectors: bool,
    ) -> Result<(Vec<RetrievedPoint>, Option<String>), VectorStoreError> {
        let mut body =
            json!({"limit": limit, "with_payload": with_payload, "with_vectors": with_vectors});
        if let Some(cursor) = cursor {
            body["offset"] = Value::String(cursor.to_string());
        }
        let result = self
            .send(
                Method::POST,
                &format!("{}/points/scroll", self.collection_path(collection)),
                Some(&body),
            )
            .await
            .map_err(|error| {
                VectorStoreError::sync(
                    format!("Qdrant scroll failed: {}", error.category()),
                    collection,
                    Vec::new(),
                    "scroll",
                )
            })?
            .get("result")
            .cloned()
            .unwrap_or(Value::Null);
        let items = result
            .get("points")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let next = result
            .get("next_page_offset")
            .and_then(Value::as_str)
            .map(str::to_string);
        let mut points = Vec::with_capacity(items.len());
        for item in items {
            let id = uuid_value(item.get("id").unwrap_or(&Value::Null)).ok_or_else(|| {
                VectorStoreError::sync(
                    "Qdrant returned an unparsable point id",
                    collection,
                    Vec::new(),
                    "scroll",
                )
            })?;
            points.push(RetrievedPoint {
                id,
                vector: point_vector(item.get("vector").unwrap_or(&Value::Null)),
                payload: item
                    .get("payload")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default(),
            });
        }
        Ok((points, next))
    }

    async fn collection_info(&self, collection: &str) -> Result<CollectionInfo, VectorStoreError> {
        let body = self
            .send(Method::GET, &self.collection_path(collection), None)
            .await
            .map_err(|error| match error {
                HttpError::Status(404) => VectorStoreError::sync(
                    "Qdrant collection not found".to_string(),
                    collection,
                    Vec::new(),
                    "info",
                ),
                other => VectorStoreError::backend_unavailable(
                    format!("Qdrant collection info failed: {}", other.category()),
                    "info",
                ),
            })?;
        let result = body.get("result").cloned().unwrap_or(Value::Null);
        let params = result.pointer("/config/params/vectors");
        let dimensions = params
            .and_then(|v| v.get("size"))
            .and_then(Value::as_u64)
            .map(|v| v as u32);
        let distance = params
            .and_then(|v| v.get("distance"))
            .and_then(Value::as_str)
            .and_then(contract_distance_name)
            .map(|distance| distance.as_str().to_string());
        let points_count = result.get("points_count").and_then(Value::as_u64);
        let indexed = result
            .get("optimizer_status")
            .and_then(Value::as_str)
            .map(str::to_string);
        let payload_schema: Vec<String> = result
            .get("payload_schema")
            .and_then(Value::as_object)
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default();
        Ok(CollectionInfo {
            name: collection.to_string(),
            dimensions,
            distance,
            points_count,
            indexed,
            payload_schema,
        })
    }

    async fn close(&self) -> Result<(), VectorStoreError> {
        if !self.inner.owns_client {
            return Ok(());
        }
        if self.inner.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        self.inner.close_count.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }
}

/// Translate the contract filter into Qdrant's must/should filter shape.
fn build_filter(filters: &Filter) -> Value {
    let must: Vec<Value> = filters
        .must
        .iter()
        .map(|condition| {
            let match_body = match &condition.value {
                Some(value) => json!({"value": value}),
                None => json!({"any": condition.values}),
            };
            json!({"key": condition.key, "match": match_body})
        })
        .collect();
    json!({"must": must})
}
