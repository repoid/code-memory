//! PostgreSQL-first write path into a vector backend (`sync/writepath.py`,
//! uuid-qdrant-contract.md §3, §7).
//!
//! Callers commit the PostgreSQL row first, then hand the record to
//! [`SyncService`], which embeds and upserts. On failure the record is marked
//! for reconciliation; PostgreSQL stays authoritative and nothing rolls back.
//! The service is backend-neutral: it depends only on [`VectorStoreBackend`],
//! so the same write path serves every supported provider.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};
use uuid::Uuid;

use crate::apperror::AppError;
use crate::contract::{VectorPoint, VectorRecord, VectorStoreBackend};
use crate::embedding::EmbeddingProvider;

/// Failure stage when embedding failed.
pub const EMBEDDING_FAILED: &str = "embedding_failed";
/// Failure stage when the backend upsert failed.
pub const UPSERT_FAILED: &str = "upsert_failed";
/// Failure stage when the mirrored delete failed.
pub const DELETE_FAILED: &str = "delete_failed";

/// One accounted failure, safe to return to a caller.
#[derive(Debug, Clone)]
pub struct SyncFailure {
    pub collection: String,
    pub record_id: Uuid,
    pub stage: &'static str,
    pub error_type: String,
}

/// Outcome of one sync attempt.
#[derive(Debug, Clone, Default)]
pub struct SyncSummary {
    pub synced: usize,
    pub skipped: usize,
    pub failed: usize,
    pub failures: Vec<SyncFailure>,
}

/// Outcome of one mirrored delete.
///
/// A failed delete is non-fatal — PostgreSQL is authoritative — but it stays
/// visible here and in [`SyncService::failures`] so it is retried by
/// [`SyncService::retry_failed`] instead of disappearing.
#[derive(Debug, Clone, Default)]
pub struct DeleteSummary {
    pub deleted: usize,
    pub failed: usize,
    pub failures: Vec<SyncFailure>,
}

#[derive(Default)]
struct FailureState {
    failures: Vec<SyncFailure>,
    failed_records: HashMap<(String, Uuid), VectorRecord>,
    pending_deletes: HashMap<String, Vec<Uuid>>,
}

/// Upserts records into a shared collection, marking failures.
///
/// Failures are kept per `(collection, record id)` so a retry never loses the
/// record that needs re-mirroring, and so a failed delete supersedes an older
/// pending failed upsert for the same id.
#[derive(Clone)]
pub struct SyncService {
    backend: Arc<dyn VectorStoreBackend>,
    embeddings: Arc<dyn EmbeddingProvider>,
    state: Arc<Mutex<FailureState>>,
}

impl SyncService {
    pub fn new(
        backend: Arc<dyn VectorStoreBackend>,
        embeddings: Arc<dyn EmbeddingProvider>,
    ) -> Self {
        Self {
            backend,
            embeddings,
            state: Arc::new(Mutex::new(FailureState::default())),
        }
    }

    /// Recorded failures across every collection, newest per record.
    pub fn failures(&self) -> Vec<SyncFailure> {
        self.state
            .lock()
            .map(|state| state.failures.clone())
            .unwrap_or_default()
    }

    /// Embed and upsert `records`, marking failures instead of losing them.
    ///
    /// PostgreSQL stays authoritative: an embedding or upsert failure returns a
    /// summary and keeps the records retryable through
    /// [`SyncService::retry_failed`], so the caller can leave the run failed and
    /// let reconciliation retry later.
    pub async fn sync_records(
        &self,
        collection: &str,
        records: &[VectorRecord],
        skip_existing: bool,
    ) -> Result<SyncSummary, AppError> {
        if records.is_empty() {
            return Ok(SyncSummary::default());
        }

        let mut targets: Vec<VectorRecord> = records.to_vec();
        let mut skipped = 0usize;
        if skip_existing {
            let ids: Vec<Uuid> = records.iter().map(|record| record.id).collect();
            let existing = self
                .backend
                .existing_ids(collection, &ids)
                .await
                .map_err(AppError::from)?;
            targets.retain(|record| !existing.contains(&record.id));
            skipped = records.len() - targets.len();
            if targets.is_empty() {
                return Ok(SyncSummary {
                    synced: 0,
                    skipped,
                    failed: 0,
                    failures: Vec::new(),
                });
            }
        }

        let texts: Vec<String> = targets.iter().map(|record| record.text.clone()).collect();
        let result = match self.embeddings.embed(&texts).await {
            Ok(result) => result,
            Err(error) => {
                tracing::warn!(
                    collection,
                    records = targets.len(),
                    %error,
                    "embedding failed"
                );
                return Ok(SyncSummary {
                    synced: 0,
                    skipped,
                    failed: targets.len(),
                    failures: self.mark(collection, &targets, EMBEDDING_FAILED, "EmbeddingError"),
                });
            }
        };

        if result.vectors.len() != targets.len()
            || result
                .vectors
                .iter()
                .any(|vector| vector.len() != result.dimensions)
        {
            tracing::warn!(collection, records = targets.len(), "embedding mismatch");
            return Ok(SyncSummary {
                synced: 0,
                skipped,
                failed: targets.len(),
                failures: self.mark(collection, &targets, EMBEDDING_FAILED, "EmbeddingError"),
            });
        }

        let points: Vec<VectorPoint> = targets
            .iter()
            .zip(result.vectors.iter())
            .map(|(record, vector)| {
                let mut payload = record.payload.clone();
                payload.insert("id".to_string(), Value::String(record.id.to_string()));
                payload.insert(
                    "embedding_model".to_string(),
                    Value::String(self.embeddings.model().to_string()),
                );
                payload.insert(
                    "embedding_dimensions".to_string(),
                    Value::from(result.dimensions as i64),
                );
                VectorPoint {
                    id: record.id,
                    vector: vector.clone(),
                    payload,
                }
            })
            .collect();

        match self.backend.upsert(collection, &points).await {
            Ok(_) => {
                let ids: Vec<Uuid> = targets.iter().map(|record| record.id).collect();
                self.clear(collection, &ids);
                Ok(SyncSummary {
                    synced: targets.len(),
                    skipped,
                    failed: 0,
                    failures: Vec::new(),
                })
            }
            Err(error) => {
                tracing::warn!(
                    collection,
                    records = targets.len(),
                    kind = error.kind(),
                    "vector upsert failed"
                );
                Ok(SyncSummary {
                    synced: 0,
                    skipped,
                    failed: targets.len(),
                    failures: self.mark(collection, &targets, UPSERT_FAILED, error.kind()),
                })
            }
        }
    }

    /// Delete points by id, mirroring a PostgreSQL delete.
    ///
    /// A failed delete supersedes an older pending failed upsert for the same id,
    /// so retrying can never recreate a point whose row is gone.
    pub async fn delete_records(&self, collection: &str, ids: &[Uuid]) -> DeleteSummary {
        if ids.is_empty() {
            return DeleteSummary::default();
        }
        match self.backend.delete(collection, ids).await {
            Ok(_) => {
                self.clear(collection, ids);
                DeleteSummary {
                    deleted: ids.len(),
                    failed: 0,
                    failures: Vec::new(),
                }
            }
            Err(error) => {
                tracing::warn!(
                    collection,
                    points = ids.len(),
                    kind = error.kind(),
                    "vector delete failed"
                );
                let failures = self.mark_deletes(collection, ids, error.kind());
                DeleteSummary {
                    deleted: 0,
                    failed: ids.len(),
                    failures,
                }
            }
        }
    }

    /// Re-sync preserved records, then retry pending deletes.
    ///
    /// Failures of other collections are untouched.
    pub async fn retry_failed(&self, collection: &str) -> Result<SyncSummary, AppError> {
        let records: Vec<VectorRecord> = self
            .state
            .lock()
            .map(|state| {
                state
                    .failed_records
                    .iter()
                    .filter(|((failed_collection, _), _)| failed_collection == collection)
                    .map(|((_, _), record)| record.clone())
                    .collect()
            })
            .unwrap_or_default();

        let mut summary = if records.is_empty() {
            SyncSummary::default()
        } else {
            self.sync_records(collection, &records, false).await?
        };
        let deletes = self.retry_deletes(collection).await;
        summary.synced += deletes.deleted;
        summary.failed += deletes.failed;
        summary.failures.extend(deletes.failures);
        Ok(summary)
    }

    async fn retry_deletes(&self, collection: &str) -> DeleteSummary {
        let pending: Vec<Uuid> = self
            .state
            .lock()
            .map(|state| {
                state
                    .pending_deletes
                    .get(collection)
                    .cloned()
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        if pending.is_empty() {
            return DeleteSummary::default();
        }
        self.delete_records(collection, &pending).await
    }

    fn mark(
        &self,
        collection: &str,
        records: &[VectorRecord],
        stage: &'static str,
        error_type: &str,
    ) -> Vec<SyncFailure> {
        let failures: Vec<SyncFailure> = records
            .iter()
            .map(|record| SyncFailure {
                collection: collection.to_string(),
                record_id: record.id,
                stage,
                error_type: error_type.to_string(),
            })
            .collect();
        if let Ok(mut state) = self.state.lock() {
            for failure in &failures {
                replace_failure(&mut state.failures, failure);
            }
            for (record, failure) in records.iter().zip(failures.iter()) {
                state
                    .failed_records
                    .insert((failure.collection.clone(), record.id), record.clone());
            }
        }
        failures
    }

    fn mark_deletes(&self, collection: &str, ids: &[Uuid], error_type: &str) -> Vec<SyncFailure> {
        let failures: Vec<SyncFailure> = ids
            .iter()
            .map(|record_id| SyncFailure {
                collection: collection.to_string(),
                record_id: *record_id,
                stage: DELETE_FAILED,
                error_type: error_type.to_string(),
            })
            .collect();
        if let Ok(mut guard) = self.state.lock() {
            let state: &mut FailureState = &mut guard;
            let key = collection.to_string();
            let pending = state.pending_deletes.entry(key.clone()).or_default();
            let mut superseded: Vec<Uuid> = Vec::with_capacity(ids.len());
            for record_id in ids {
                if !pending.contains(record_id) {
                    pending.push(*record_id);
                }
                superseded.push(*record_id);
            }
            for record_id in superseded {
                state.failed_records.remove(&(key.clone(), record_id));
            }
            for failure in &failures {
                replace_failure(&mut state.failures, failure);
            }
        }
        failures
    }

    fn clear(&self, collection: &str, ids: &[Uuid]) {
        if let Ok(mut state) = self.state.lock() {
            let id_set: HashSet<Uuid> = ids.iter().copied().collect();
            state.failures.retain(|failure| {
                !(failure.collection == collection && id_set.contains(&failure.record_id))
            });
            for record_id in &id_set {
                state
                    .failed_records
                    .remove(&(collection.to_string(), *record_id));
            }
            if let Some(pending) = state.pending_deletes.get_mut(collection) {
                pending.retain(|record_id| !id_set.contains(record_id));
                if pending.is_empty() {
                    state.pending_deletes.remove(collection);
                }
            }
        }
    }
}

/// Keep one entry per `(collection, record id)`: the newest failure wins.
fn replace_failure(failures: &mut Vec<SyncFailure>, failure: &SyncFailure) {
    failures.retain(|existing| {
        existing.collection != failure.collection || existing.record_id != failure.record_id
    });
    failures.push(failure.clone());
}

/// Build the scope payload for one chunk record.
///
/// Mirrors the payload the indexer hands to the write path: identifiers only, no
/// credentials, so a point is self-describing without leaking driver text.
pub fn chunk_payload(
    project_id: Uuid,
    repository_id: Uuid,
    branch_id: Uuid,
    commit_sha: &str,
    file_path: &str,
    language: Option<&str>,
    content_hash: Option<&str>,
) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert(
        "project_id".to_string(),
        Value::String(project_id.to_string()),
    );
    payload.insert(
        "repository_id".to_string(),
        Value::String(repository_id.to_string()),
    );
    payload.insert(
        "branch_id".to_string(),
        Value::String(branch_id.to_string()),
    );
    payload.insert(
        "commit_sha".to_string(),
        Value::String(commit_sha.to_string()),
    );
    payload.insert(
        "file_path".to_string(),
        Value::String(file_path.to_string()),
    );
    payload.insert(
        "language".to_string(),
        Value::String(language.unwrap_or("").to_string()),
    );
    payload.insert(
        "content_hash".to_string(),
        Value::String(content_hash.unwrap_or("").to_string()),
    );
    payload
}
