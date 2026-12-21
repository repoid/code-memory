//! Reconciliation between PostgreSQL and one vector collection
//! (`sync/reconcile.py`, provider-independent-execution-path-plan.md Stage 4,
//! uuid-qdrant-contract.md §5).
//!
//! PostgreSQL is authoritative. This reconciler **scans, classifies, and
//! reports**; it never deletes. The only permitted mutation is the non-destructive
//! backfill of points that PostgreSQL owns but the backend is missing, replayed
//! through the idempotent write path.
//!
//! Two rules constrain this module:
//!
//! - A stale `content_hash` alone must never authorise deletion. Under §7.6 such a
//!   point is *updated* (re-upserted), not deleted, so a hash mismatch is reported
//!   as drift rather than acted on.
//! - A partial or best-effort scan cannot independently authorise deletion, because
//!   deletion requires the full §7.6 three-condition gate evaluated against
//!   PostgreSQL. Because this reconciler performs no deletes, the guarantee holds
//!   trivially and is not weakened.
//!
//! Destructive deletion stays deferred to Incremental Indexing Stage 1 (PD-6).

use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::apperror::AppError;
use crate::contract::{RetrievedPoint, VectorRecord, VectorStoreBackend};
use crate::sync::{SyncService, chunk_payload};

/// Mirrors `SCROLL_PAGE_SIZE` in `sync/reconcile.py`.
pub const SCROLL_PAGE_SIZE: usize = 256;

/// Classification of one backend point against the authoritative row set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PointState {
    /// The backend point matches the PostgreSQL row exactly.
    Matched,
    /// The PostgreSQL row exists but its content hash differs or is absent.
    ///
    /// Under §7.6 this point is updated, never deleted.
    Stale,
    /// The backend point has no PostgreSQL row at all.
    OrphanNoRow,
}

/// Classify one point given the hashes from both sides.
///
/// A point with no PostgreSQL row is an orphan. A point whose hash is missing on
/// either side, or which differs, is stale drift — never a deletion authority.
pub fn classify(point_hash: Option<&str>, record_hash: Option<&str>) -> PointState {
    match record_hash {
        None => PointState::OrphanNoRow,
        Some(record_hash) => {
            if point_hash == Some(record_hash) {
                PointState::Matched
            } else {
                PointState::Stale
            }
        }
    }
}

/// Outcome of one non-destructive reconciliation pass.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ReconcileSummary {
    pub collection: String,
    /// Backend points observed during the scan.
    pub scanned: usize,
    /// Authoritative rows the backend is missing.
    pub missing: usize,
    /// Points whose PostgreSQL row exists but whose hash drifted.
    pub stale: usize,
    /// Points with no PostgreSQL row.
    pub orphans: usize,
    /// Points that already agreed.
    pub matched: usize,
    /// Points re-upserted through the write path.
    pub backfilled: usize,
    /// Backfill failures carried by the write path.
    pub failed: usize,
}

/// The authoritative row set for one collection.
///
/// Implementations return every [`VectorRecord`] PostgreSQL owns for the
/// collection, in any order. The reconciler never mutates through this trait.
#[async_trait]
pub trait ReconcileSource: Send + Sync {
    async fn records(&self) -> Result<Vec<VectorRecord>, AppError>;
}

/// One joined row from the authoritative chunk set.
#[derive(sqlx::FromRow)]
struct ChunkRow {
    id: Uuid,
    project_id: Uuid,
    repository_id: Uuid,
    branch_id: Uuid,
    commit_sha: String,
    file_path: String,
    language: Option<String>,
    content_hash: String,
    start_line: i32,
    end_line: i32,
    content: String,
}

/// Reads the authoritative `code_chunks` set from PostgreSQL.
///
/// The embedded text is reconstructed exactly as the write path embeds it, so a
/// backfilled point is byte-identical to the point the indexer would have written.
pub struct PgCodeChunksSource {
    pool: PgPool,
}

impl PgCodeChunksSource {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ReconcileSource for PgCodeChunksSource {
    async fn records(&self) -> Result<Vec<VectorRecord>, AppError> {
        let rows = sqlx::query_as::<_, ChunkRow>(
            "SELECT c.id, r.project_id, c.repository_id, c.branch_id, c.commit_sha, \
             c.file_path, c.language, c.content_hash, c.start_line, c.end_line, c.content \
             FROM code_chunks c JOIN repositories r ON r.id = c.repository_id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "reconciliation source read failed");
            AppError::registry_error("reconciliation source unavailable")
        })?;

        Ok(rows
            .into_iter()
            .map(|row| VectorRecord {
                id: row.id,
                text: format!(
                    "{}:{}-{}\n{}",
                    row.file_path, row.start_line, row.end_line, row.content
                ),
                payload: chunk_payload(
                    row.project_id,
                    row.repository_id,
                    row.branch_id,
                    &row.commit_sha,
                    &row.file_path,
                    row.language.as_deref(),
                    Some(&row.content_hash),
                ),
            })
            .collect())
    }
}

/// Non-destructive drift scan and backfill between PostgreSQL and one collection.
pub struct Reconciler {
    backend: Arc<dyn VectorStoreBackend>,
    sync: SyncService,
    source: Arc<dyn ReconcileSource>,
}

impl Reconciler {
    pub fn new(
        backend: Arc<dyn VectorStoreBackend>,
        sync: SyncService,
        source: Arc<dyn ReconcileSource>,
    ) -> Self {
        Self {
            backend,
            sync,
            source,
        }
    }

    /// Scan one collection, classify every point, and backfill what is missing.
    ///
    /// The scan is paginated through the portable cursor contract, so no provider
    /// pagination shape leaks here. Nothing is deleted: orphans and stale points
    /// are reported, and only missing points are re-upserted.
    pub async fn run(&self, collection: &str) -> Result<ReconcileSummary, AppError> {
        let records = self.source.records().await?;
        let by_id: std::collections::HashMap<Uuid, &VectorRecord> =
            records.iter().map(|record| (record.id, record)).collect();

        let points = self.scroll(collection).await?;
        let mut summary = ReconcileSummary {
            collection: collection.to_string(),
            scanned: points.len(),
            ..ReconcileSummary::default()
        };

        let mut seen: std::collections::HashSet<Uuid> = std::collections::HashSet::new();
        let mut missing: Vec<&VectorRecord> = Vec::new();
        for point in &points {
            seen.insert(point.id);
            let record = by_id.get(&point.id).copied();
            let point_hash = point
                .payload
                .get("content_hash")
                .and_then(serde_json::Value::as_str);
            let record_hash = record.and_then(record_hash);
            match classify(point_hash, record_hash) {
                PointState::Matched => summary.matched += 1,
                PointState::Stale => summary.stale += 1,
                PointState::OrphanNoRow => summary.orphans += 1,
            }
        }

        for record in &records {
            if !seen.contains(&record.id) {
                missing.push(record);
            }
        }
        summary.missing = missing.len();

        if !missing.is_empty() {
            let owned: Vec<VectorRecord> = missing.into_iter().cloned().collect();
            let result = self.sync.sync_records(collection, &owned, true).await?;
            summary.backfilled = result.synced;
            summary.failed = result.failed;
        }

        Ok(summary)
    }

    /// Paginate the whole collection through the portable cursor contract.
    async fn scroll(&self, collection: &str) -> Result<Vec<RetrievedPoint>, AppError> {
        let mut points: Vec<RetrievedPoint> = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let (batch, next) = self
                .backend
                .scroll(collection, SCROLL_PAGE_SIZE, cursor.as_deref(), true, false)
                .await
                .map_err(AppError::from)?;
            points.extend(batch);
            match next {
                Some(next) => cursor = Some(next),
                None => return Ok(points),
            }
        }
    }
}

fn record_hash(record: &VectorRecord) -> Option<&str> {
    record
        .payload
        .get("content_hash")
        .and_then(serde_json::Value::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_without_a_row_is_an_orphan() {
        assert_eq!(classify(Some("abc"), None), PointState::OrphanNoRow);
        assert_eq!(classify(None, None), PointState::OrphanNoRow);
    }

    #[test]
    fn a_matching_hash_is_matched() {
        assert_eq!(classify(Some("abc"), Some("abc")), PointState::Matched);
    }

    #[test]
    fn a_drifted_hash_is_stale_not_an_orphan() {
        assert_eq!(classify(Some("old"), Some("new")), PointState::Stale);
        assert_eq!(classify(None, Some("new")), PointState::Stale);
    }

    #[test]
    fn a_stale_point_is_never_an_orphan_under_7_6() {
        assert_ne!(classify(Some("old"), Some("new")), PointState::OrphanNoRow);
    }
}
