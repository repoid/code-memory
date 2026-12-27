#![allow(dead_code)]

//! Shared contract-conformance harness and an in-memory reference backend.
//!
//! The harness is backend-agnostic: it runs against any implementation of
//! [`code_memory_rs::contract::VectorStoreBackend`]. The in-memory backend
//! proves the harness is satisfiable without a provider, and the live Qdrant
//! integration test runs the same harness against the real adapter.

use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use uuid::Uuid;

use code_memory_rs::capabilities::BackendCapabilities;
use code_memory_rs::contract::{
    BatchOp, BatchOpKind, BatchResult, CollectionInfo, Distance, Filter, FilterCondition,
    HealthReport, Payload, RetrievedPoint, SearchHit, VectorPoint, VectorStoreBackend,
};
use code_memory_rs::errors::VectorStoreError;

pub const CONFORMANCE_COLLECTION: &str = "rs_conformance";
pub const CONFORMANCE_DIMENSIONS: usize = 3;
pub const VISIBILITY_POLLS: usize = 20;
pub const VISIBILITY_INTERVAL_MS: u64 = 250;

fn cosine_similarity(left: &[f64], right: &[f64]) -> f64 {
    let dot: f64 = left.iter().zip(right).map(|(a, b)| a * b).sum();
    let left_norm: f64 = left.iter().map(|value| value * value).sum::<f64>().sqrt();
    let right_norm: f64 = right.iter().map(|value| value * value).sum::<f64>().sqrt();
    if left_norm == 0.0 || right_norm == 0.0 {
        0.0
    } else {
        dot / (left_norm * right_norm)
    }
}

fn payload_matches(payload: &Payload, filter: &Filter) -> bool {
    filter.must.iter().all(|condition| match &condition.value {
        Some(value) => payload.get(&condition.key) == Some(value),
        None => condition
            .values
            .iter()
            .any(|value| payload.get(&condition.key) == Some(value)),
    })
}

struct MockCollection {
    dimensions: usize,
    distance: Distance,
    points: BTreeMap<Uuid, (Vec<f64>, Payload)>,
}

/// In-memory reference backend used to validate the conformance harness.
pub struct MockBackend {
    collections: Mutex<BTreeMap<String, MockCollection>>,
    configured: Vec<String>,
    closed: AtomicUsize,
}

impl MockBackend {
    pub fn new(configured: Vec<String>) -> Self {
        Self {
            collections: Mutex::new(BTreeMap::new()),
            configured,
            closed: AtomicUsize::new(0),
        }
    }

    pub fn close_count(&self) -> usize {
        self.closed.load(Ordering::Acquire)
    }

    fn collection(
        &self,
        _name: &str,
    ) -> Result<std::sync::MutexGuard<'_, BTreeMap<String, MockCollection>>, VectorStoreError> {
        self.collections.lock().map_err(|_| {
            VectorStoreError::backend_unavailable("Mock backend lock poisoned", "mock")
        })
    }
}

#[async_trait]
impl VectorStoreBackend for MockBackend {
    fn name(&self) -> &'static str {
        "mock"
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            backend: "mock".to_string(),
            version: "test".to_string(),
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
            dimensions: CONFORMANCE_DIMENSIONS,
            distance: Distance::Cosine,
            notes: vec!["In-memory reference backend".to_string()],
            client_version: "test".to_string(),
            server_version: "unknown".to_string(),
            native_capabilities: BTreeMap::new(),
        }
    }

    async fn initialize(&self) -> Result<(), VectorStoreError> {
        Ok(())
    }

    async fn health(&self) -> Result<HealthReport, VectorStoreError> {
        let collections = self.collection(CONFORMANCE_COLLECTION)?;
        Ok(HealthReport {
            collections: self
                .configured
                .iter()
                .map(|name| {
                    (
                        name.clone(),
                        if collections.contains_key(name) {
                            "present"
                        } else {
                            "missing"
                        }
                        .to_string(),
                    )
                })
                .collect(),
        })
    }

    async fn ensure_collection(
        &self,
        name: &str,
        dimensions: usize,
        distance: Distance,
    ) -> Result<bool, VectorStoreError> {
        let mut collections = self.collection(CONFORMANCE_COLLECTION)?;
        if let Some(existing) = collections.get(name) {
            if existing.dimensions != dimensions || existing.distance != distance {
                return Err(VectorStoreError::collection_config(
                    format!(
                        "Collection {:?} exists with {} dimensions and {:?} distance, requested {} and {:?}",
                        name, existing.dimensions, existing.distance, dimensions, distance
                    ),
                    name,
                    "ensure_collection",
                ));
            }
            return Ok(false);
        }
        collections.insert(
            name.to_string(),
            MockCollection {
                dimensions,
                distance,
                points: BTreeMap::new(),
            },
        );
        Ok(true)
    }

    async fn upsert(
        &self,
        collection: &str,
        points: &[VectorPoint],
    ) -> Result<usize, VectorStoreError> {
        let mut collections = self.collection(CONFORMANCE_COLLECTION)?;
        let target = collections.get_mut(collection).ok_or_else(|| {
            VectorStoreError::sync(
                format!("Unknown collection {:?}", collection),
                collection,
                Vec::new(),
                "upsert",
            )
        })?;
        for point in points {
            if point.vector.len() != target.dimensions {
                return Err(VectorStoreError::collection_config(
                    format!(
                        "Point {:?} has {} dimensions, collection expects {}",
                        point.id,
                        point.vector.len(),
                        target.dimensions
                    ),
                    collection,
                    "upsert",
                ));
            }
            target
                .points
                .insert(point.id, (point.vector.clone(), point.payload.clone()));
        }
        Ok(points.len())
    }

    async fn delete(&self, collection: &str, ids: &[Uuid]) -> Result<usize, VectorStoreError> {
        let mut collections = self.collection(CONFORMANCE_COLLECTION)?;
        let target = collections.get_mut(collection).ok_or_else(|| {
            VectorStoreError::sync(
                format!("Unknown collection {:?}", collection),
                collection,
                ids.to_vec(),
                "delete",
            )
        })?;
        for id in ids {
            target.points.remove(id);
        }
        Ok(ids.len())
    }

    async fn get_by_ids(
        &self,
        collection: &str,
        ids: &[Uuid],
        with_vectors: bool,
    ) -> Result<Vec<RetrievedPoint>, VectorStoreError> {
        let collections = self.collection(CONFORMANCE_COLLECTION)?;
        let target = collections.get(collection).ok_or_else(|| {
            VectorStoreError::sync(
                format!("Unknown collection {:?}", collection),
                collection,
                ids.to_vec(),
                "get_by_ids",
            )
        })?;
        Ok(ids
            .iter()
            .filter_map(|id| {
                target
                    .points
                    .get(id)
                    .map(|(vector, payload)| RetrievedPoint {
                        id: *id,
                        vector: if with_vectors {
                            Some(vector.clone())
                        } else {
                            None
                        },
                        payload: payload.clone(),
                    })
            })
            .collect())
    }

    async fn existing_ids(
        &self,
        collection: &str,
        ids: &[Uuid],
    ) -> Result<HashSet<Uuid>, VectorStoreError> {
        let collections = self.collection(CONFORMANCE_COLLECTION)?;
        let target = collections.get(collection).ok_or_else(|| {
            VectorStoreError::sync(
                format!("Unknown collection {:?}", collection),
                collection,
                ids.to_vec(),
                "existing_ids",
            )
        })?;
        Ok(ids
            .iter()
            .filter(|id| target.points.contains_key(id))
            .copied()
            .collect())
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
        let collections = self.collection(CONFORMANCE_COLLECTION)?;
        let target = collections.get(collection).ok_or_else(|| {
            VectorStoreError::sync(
                format!("Unknown collection {:?}", collection),
                collection,
                Vec::new(),
                "search",
            )
        })?;
        let mut hits: Vec<SearchHit> = target
            .points
            .iter()
            .filter(|(_, (_, payload))| payload_matches(payload, filters))
            .map(|(id, (point_vector, payload))| SearchHit {
                id: *id,
                score: cosine_similarity(vector, point_vector),
                payload: if with_payload {
                    payload.clone()
                } else {
                    Payload::new()
                },
            })
            .collect();
        hits.sort_by(|left, right| {
            right
                .score
                .total_cmp(&left.score)
                .then(left.id.cmp(&right.id))
        });
        hits.truncate(limit);
        Ok(hits)
    }

    async fn scroll(
        &self,
        collection: &str,
        limit: usize,
        cursor: Option<&str>,
        with_payload: bool,
        with_vectors: bool,
    ) -> Result<(Vec<RetrievedPoint>, Option<String>), VectorStoreError> {
        let collections = self.collection(CONFORMANCE_COLLECTION)?;
        let target = collections.get(collection).ok_or_else(|| {
            VectorStoreError::sync(
                format!("Unknown collection {:?}", collection),
                collection,
                Vec::new(),
                "scroll",
            )
        })?;
        let mut after: Option<Uuid> = None;
        if let Some(cursor) = cursor {
            after = Some(Uuid::parse_str(cursor).map_err(|_| {
                VectorStoreError::sync(
                    format!("Opaque cursor {:?} is not readable", cursor),
                    collection,
                    Vec::new(),
                    "scroll",
                )
            })?);
        }
        let mut entries: Vec<(Uuid, Vec<f64>, Payload)> = target
            .points
            .iter()
            .filter(|(id, _)| match after {
                Some(boundary) => **id > boundary,
                None => true,
            })
            .map(|(id, (vector, payload))| (*id, vector.clone(), payload.clone()))
            .collect();
        let take = limit.min(entries.len());
        let page: Vec<(Uuid, Vec<f64>, Payload)> = entries.drain(..take).collect();
        let next = if entries.is_empty() {
            None
        } else {
            page.last().map(|(id, _, _)| id.hyphenated().to_string())
        };
        Ok((
            page.iter()
                .map(|(id, vector, payload)| RetrievedPoint {
                    id: *id,
                    vector: if with_vectors {
                        Some(vector.clone())
                    } else {
                        None
                    },
                    payload: if with_payload {
                        payload.clone()
                    } else {
                        Payload::new()
                    },
                })
                .collect(),
            next,
        ))
    }

    async fn collection_info(&self, collection: &str) -> Result<CollectionInfo, VectorStoreError> {
        let collections = self.collection(CONFORMANCE_COLLECTION)?;
        let target = collections.get(collection).ok_or_else(|| {
            VectorStoreError::sync(
                format!("Unknown collection {:?}", collection),
                collection,
                Vec::new(),
                "info",
            )
        })?;
        Ok(CollectionInfo {
            name: collection.to_string(),
            dimensions: Some(target.dimensions as u32),
            distance: Some(target.distance.as_str().to_string()),
            points_count: Some(target.points.len() as u64),
            indexed: Some(
                target
                    .points
                    .values()
                    .next()
                    .map(|(_, payload)| payload.len())
                    .unwrap_or(0)
                    .to_string(),
            ),
            payload_schema: target
                .points
                .values()
                .flat_map(|(_, payload)| payload.keys())
                .cloned()
                .collect(),
        })
    }

    async fn close(&self) -> Result<(), VectorStoreError> {
        self.closed.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }
}

/// Poll `probe` until it yields `Some(value)`, within the bounded window.
///
/// Mirrors the observation window recorded in the qualification registry.
pub async fn poll_until<T, F, Fut>(mut probe: F) -> Result<T, String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Option<T>, String>>,
{
    for attempt in 0..VISIBILITY_POLLS {
        match probe().await {
            Ok(Some(value)) => return Ok(value),
            Ok(None) => {}
            Err(message) => return Err(message),
        }
        if attempt + 1 < VISIBILITY_POLLS {
            tokio::time::sleep(std::time::Duration::from_millis(VISIBILITY_INTERVAL_MS)).await;
        }
    }
    Err("bounded visibility window expired".to_string())
}

/// Wait until an acknowledged upsert becomes searchable.
pub async fn wait_for_searchable(
    backend: &dyn VectorStoreBackend,
    collection: &str,
    vector: &[f64],
    id: Uuid,
) -> Result<(), String> {
    poll_until(|| async {
        let hits = backend
            .search(collection, vector, &Filter::default(), 100, false)
            .await
            .map_err(|error| error.kind().to_string())?;
        Ok(hits.iter().any(|hit| hit.id == id).then_some(()))
    })
    .await
    .map(|_| ())
}

/// Wait until an acknowledged delete stops being returned.
pub async fn wait_for_absent(
    backend: &dyn VectorStoreBackend,
    collection: &str,
    vector: &[f64],
    id: Uuid,
) -> Result<(), String> {
    poll_until(|| async {
        let hits = backend
            .search(collection, vector, &Filter::default(), 100, false)
            .await
            .map_err(|error| error.kind().to_string())?;
        Ok((!hits.iter().any(|hit| hit.id == id)).then_some(()))
    })
    .await
    .map(|_| ())
}

/// Exercise the mandatory contract against any backend implementation.
pub async fn contract_conformance(
    backend: &dyn VectorStoreBackend,
    collection: &str,
) -> Result<(), VectorStoreError> {
    backend.initialize().await?;
    backend.initialize().await?;

    assert!(
        backend
            .ensure_collection(collection, CONFORMANCE_DIMENSIONS, Distance::Cosine)
            .await?,
        "first ensure_collection must report creation"
    );
    assert!(
        !backend
            .ensure_collection(collection, CONFORMANCE_DIMENSIONS, Distance::Cosine)
            .await?,
        "second ensure_collection must report an existing collection"
    );

    let mismatch = backend
        .ensure_collection(collection, CONFORMANCE_DIMENSIONS + 1, Distance::Euclid)
        .await
        .expect_err("a differing vector configuration must be rejected");
    assert_eq!(
        mismatch.kind(),
        "CollectionConfigError",
        "configuration mismatch must report CollectionConfigError, got {:?}",
        mismatch.kind()
    );

    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let third = Uuid::new_v4();
    let missing = Uuid::new_v4();

    let points = vec![
        VectorPoint {
            id: first,
            vector: vec![1.0, 0.0, 0.0],
            payload: serde_json::json!({"scope": "code"})
                .as_object()
                .cloned()
                .unwrap_or_default(),
        },
        VectorPoint {
            id: second,
            vector: vec![0.0, 1.0, 0.0],
            payload: serde_json::json!({"scope": "docs"})
                .as_object()
                .cloned()
                .unwrap_or_default(),
        },
        VectorPoint {
            id: third,
            vector: vec![0.0, 0.0, 1.0],
            payload: serde_json::json!({"scope": "code"})
                .as_object()
                .cloned()
                .unwrap_or_default(),
        },
    ];
    assert_eq!(
        backend.upsert(collection, &points).await?,
        points.len(),
        "upsert must report every written point"
    );

    // Plan §4.6: an acknowledgement means accepted, not immediately visible.
    // Wait for eventual visibility before asserting read-after-write behaviour.
    poll_until(|| async {
        let found = backend
            .existing_ids(collection, &[first, second, third])
            .await
            .map_err(|error| error.kind().to_string())?;
        let visible = found.len() == 3
            && found.contains(&first)
            && found.contains(&second)
            && found.contains(&third);
        Ok(visible.then_some(()))
    })
    .await
    .map_err(|message| VectorStoreError::backend_unavailable(message, "upsert_visibility"))?;

    let fetched = backend
        .get_by_ids(collection, &[first, second, missing], true)
        .await?;
    assert_eq!(fetched.len(), 2, "get_by_ids must return only existing ids");
    assert!(
        fetched.iter().all(|point| point.vector.is_some()),
        "get_by_ids must return vectors when requested"
    );

    let without_vectors = backend.get_by_ids(collection, &[first], false).await?;
    assert_eq!(without_vectors.len(), 1);
    assert!(
        without_vectors[0].vector.is_none(),
        "get_by_ids must omit vectors when not requested"
    );

    let existing = backend
        .existing_ids(collection, &[first, second, missing])
        .await?;
    assert_eq!(
        existing.len(),
        2,
        "existing_ids must identify exactly the written ids"
    );
    assert!(existing.contains(&first) && existing.contains(&second));
    assert!(!existing.contains(&missing));

    let hits = backend
        .search(collection, &[1.0, 0.0, 0.0], &Filter::default(), 10, true)
        .await?;
    assert_eq!(hits.len(), 3, "unfiltered search must return every point");
    assert_eq!(hits[0].id, first, "the identical vector must rank first");
    assert!(
        (hits[0].score - 1.0).abs() < 1e-9,
        "cosine similarity of an identical vector must be 1, got {}",
        hits[0].score
    );
    assert!(
        hits[0].payload.get("scope").is_some(),
        "search must return payloads when requested"
    );

    let code_only =
        FilterCondition::exact("scope", serde_json::json!("code")).map(|condition| Filter {
            must: vec![condition],
        })?;
    let filtered = backend
        .search(collection, &[1.0, 0.0, 0.0], &code_only, 10, true)
        .await?;
    assert_eq!(
        filtered.len(),
        2,
        "an exact filter must restrict the result set"
    );
    assert!(
        filtered
            .iter()
            .all(|hit| hit.payload.get("scope").and_then(|v| v.as_str()) == Some("code")),
        "filtered search must return only matching payloads"
    );

    let any_of =
        FilterCondition::any_of("scope", vec![serde_json::json!("docs")]).map(|condition| {
            Filter {
                must: vec![condition],
            }
        })?;
    let any_of_hits = backend
        .search(collection, &[0.0, 1.0, 0.0], &any_of, 10, true)
        .await?;
    assert_eq!(
        any_of_hits.len(),
        1,
        "an any-of filter must restrict the result set"
    );
    assert_eq!(any_of_hits[0].id, second);

    let mut seen = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0usize;
    loop {
        let (page, next) = backend
            .scroll(collection, 1, cursor.as_deref(), true, false)
            .await?;
        assert!(
            page.len() <= 1,
            "scroll must respect the requested page limit"
        );
        for point in &page {
            assert!(
                seen.insert(point.id),
                "scroll must not repeat a point across pages"
            );
            assert!(
                point.vector.is_none(),
                "scroll must omit vectors when not requested"
            );
            assert!(
                point.payload.get("scope").is_some(),
                "scroll must return payloads"
            );
        }
        pages += 1;
        match next {
            Some(next) => cursor = Some(next),
            None => break,
        }
        assert!(
            pages <= 32,
            "scroll must terminate; observed {} pages",
            pages
        );
    }
    assert_eq!(seen.len(), 3, "scroll must return every point exactly once");
    assert_eq!(
        pages, 3,
        "scroll with limit 1 over 3 points must produce 3 pages"
    );

    let batch_ops = vec![
        BatchOp {
            kind: BatchOpKind::Upsert,
            points: vec![VectorPoint {
                id: Uuid::new_v4(),
                vector: vec![1.0, 1.0, 0.0],
                payload: Payload::new(),
            }],
            ids: Vec::new(),
        },
        BatchOp {
            kind: BatchOpKind::Delete,
            points: Vec::new(),
            ids: vec![second],
        },
    ];
    let batch_result = backend.batch(collection, &batch_ops).await?;
    assert_eq!(
        batch_result.succeeded, 2,
        "batch must report both operations as succeeded"
    );
    assert_eq!(batch_result.failed, 0, "batch must report no failures");
    // Plan §4.6: delete visibility is also eventual, and pre-delete visibility
    // was already established above, so this pass is not vacuous.
    poll_until(|| async {
        let found = backend
            .existing_ids(collection, &[second])
            .await
            .map_err(|error| error.kind().to_string())?;
        Ok((!found.contains(&second)).then_some(()))
    })
    .await
    .map_err(|message| VectorStoreError::backend_unavailable(message, "delete_visibility"))?;

    let info = poll_until(|| async {
        let info = backend
            .collection_info(collection)
            .await
            .map_err(|error| error.kind().to_string())?;
        Ok((info.points_count == Some(3)).then_some(info))
    })
    .await
    .map_err(|message| VectorStoreError::backend_unavailable(message, "collection_info"))?;
    assert_eq!(info.name, collection);
    assert_eq!(info.dimensions, Some(CONFORMANCE_DIMENSIONS as u32));
    assert_eq!(info.distance.as_deref(), Some("cosine"));
    assert_eq!(info.points_count, Some(3));

    backend.require("dense_search")?;
    let unknown = backend
        .require("not_a_capability")
        .expect_err("an unknown capability must be reported");
    assert_eq!(unknown.kind(), "CapabilityError");

    let health = backend.health().await?;
    assert!(
        !health.collections.is_empty(),
        "health must report configured collections"
    );
    let aliased = backend.check().await?;
    assert_eq!(
        aliased.collections.len(),
        health.collections.len(),
        "check must delegate to health"
    );

    backend.close().await?;
    backend.close().await?;

    Ok(())
}

/// Deterministic embedding stub so tests need no embedding server.
pub struct StubEmbeddings;

#[async_trait]
impl code_memory_rs::embedding::EmbeddingProvider for StubEmbeddings {
    fn model(&self) -> &str {
        "stub"
    }

    fn dimensions(&self) -> usize {
        CONFORMANCE_DIMENSIONS
    }

    async fn embed(
        &self,
        texts: &[String],
    ) -> Result<code_memory_rs::embedding::EmbeddingResult, code_memory_rs::apperror::AppError>
    {
        Ok(code_memory_rs::embedding::EmbeddingResult {
            vectors: texts.iter().map(|_| vec![0.0, 0.0, 1.0]).collect(),
            model: "stub".to_string(),
            dimensions: CONFORMANCE_DIMENSIONS,
            token_usage: None,
            metadata: serde_json::Map::new(),
        })
    }

    async fn check(
        &self,
    ) -> Result<code_memory_rs::embedding::EmbeddingCheck, code_memory_rs::apperror::AppError> {
        Ok(code_memory_rs::embedding::EmbeddingCheck {
            models_available: true,
            model_count: 1,
        })
    }

    async fn close(&self) {}
}

/// Acknowledged upserts and deletes must become visible in both directions.
///
/// Mirrors the two semantics mandated by the execution-path plan §4.6: a write
/// acknowledgement means accepted, not immediately visible, and both upsert and
/// delete visibility are eventual with no permanent invisibility or
/// resurrection. Read-after-write visibility is not required.
pub async fn visibility_conformance(
    backend: &dyn VectorStoreBackend,
    collection: &str,
) -> Result<(), String> {
    let id = Uuid::new_v4();
    let vector = vec![0.5, 0.5, 0.5];

    backend
        .delete(collection, &[id])
        .await
        .map_err(|error| error.kind().to_string())?;

    backend
        .upsert(
            collection,
            &[VectorPoint {
                id,
                vector: vector.clone(),
                payload: serde_json::json!({"scope": "visibility"})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            }],
        )
        .await
        .map_err(|error| error.kind().to_string())?;

    wait_for_searchable(backend, collection, &vector, id).await?;

    backend
        .delete(collection, &[id])
        .await
        .map_err(|error| error.kind().to_string())?;

    wait_for_absent(backend, collection, &vector, id).await?;

    Ok(())
}
