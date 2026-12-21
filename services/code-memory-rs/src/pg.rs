//! PostgreSQL access: connection pool, read-only schema gate, domain types.
//!
//! Mirrors `code_memory.database` and `code_memory.db_models.registry`. Rust Core
//! never owns the schema (ADR-006): it connects to the database the Python
//! migrations created, observes the pinned revision at startup, and reports
//! compatibility without migrating, creating tables, or repairing anything. The
//! schema gate fails closed for every database-dependent operation, exactly as
//! `SchemaGate.require_compatible` does in Python.

use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

/// Pinned by the application, not by configuration (ADR-006).
pub const EXPECTED_SCHEMA_REVISION: &str = "0001_baseline";

pub const STATUS_COMPATIBLE: &str = "compatible";
pub const STATUS_INCOMPATIBLE: &str = "incompatible";
pub const STATUS_NOT_EVALUATED: &str = "not_evaluated";

pub const REASON_COMPATIBLE: &str = "compatible";
pub const REASON_MISSING_TABLE: &str = "missing_table";
pub const REASON_MISSING_REVISION: &str = "missing_revision";
pub const REASON_MISMATCH: &str = "mismatch";
pub const REASON_MULTIPLE_REVISIONS: &str = "multiple_revisions";
pub const REASON_CHECK_ERROR: &str = "check_error";

/// Safe schema compatibility result; never carries URLs, credentials or SQL errors.
#[derive(Debug, Clone, Serialize)]
pub struct SchemaDiagnostic {
    pub status: String,
    pub reason: String,
    pub expected_revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_revisions: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_type: Option<String>,
}

impl SchemaDiagnostic {
    pub fn compatible(&self) -> bool {
        self.status == STATUS_COMPATIBLE
    }

    pub fn describe(&self) -> String {
        if let Some(heads) = &self.actual_revisions {
            return format!(
                "expected {}, current heads {} ({})",
                self.expected_revision,
                heads.join(", "),
                self.reason
            );
        }
        match &self.actual_revision {
            None => format!(
                "expected {}, actual revision unavailable ({})",
                self.expected_revision, self.reason
            ),
            Some(actual) => format!(
                "expected {}, actual {} ({})",
                self.expected_revision, actual, self.reason
            ),
        }
    }
}

fn not_evaluated_diagnostic() -> SchemaDiagnostic {
    SchemaDiagnostic {
        status: STATUS_NOT_EVALUATED.to_string(),
        reason: STATUS_NOT_EVALUATED.to_string(),
        expected_revision: EXPECTED_SCHEMA_REVISION.to_string(),
        actual_revision: None,
        actual_revisions: None,
        error_type: None,
    }
}

fn incompatible(
    reason: &str,
    actual_revision: Option<String>,
    actual_revisions: Option<Vec<String>>,
    error_type: Option<String>,
) -> SchemaDiagnostic {
    SchemaDiagnostic {
        status: STATUS_INCOMPATIBLE.to_string(),
        reason: reason.to_string(),
        expected_revision: EXPECTED_SCHEMA_REVISION.to_string(),
        actual_revision,
        actual_revisions,
        error_type,
    }
}

/// Caches the startup schema compatibility result for reuse by operations.
#[derive(Debug, Clone)]
pub struct SchemaGate {
    diagnostic: Arc<Mutex<Option<SchemaDiagnostic>>>,
}

impl SchemaGate {
    pub fn new() -> Self {
        Self {
            diagnostic: Arc::new(Mutex::new(None)),
        }
    }

    /// Cached diagnostic, or an explicit not-evaluated one when never checked.
    pub fn cached(&self) -> SchemaDiagnostic {
        self.diagnostic
            .lock()
            .expect("schema gate lock")
            .clone()
            .unwrap_or_else(not_evaluated_diagnostic)
    }

    pub fn evaluated(&self) -> bool {
        self.diagnostic.lock().expect("schema gate lock").is_some()
    }

    pub fn compatible(&self) -> bool {
        self.cached().compatible()
    }

    /// Fail closed for database-dependent operations before any SQL executes.
    /// An unverified gate rejects too, mirroring `SchemaGate.require_compatible`.
    pub fn require_compatible(&self) -> Result<SchemaDiagnostic, crate::apperror::AppError> {
        let diagnostic = self.cached();
        if !diagnostic.compatible() {
            return Err(crate::apperror::AppError::schema_incompatible(format!(
                "schema_incompatible: {}",
                diagnostic.describe()
            )));
        }
        Ok(diagnostic)
    }

    /// Read the database revision once and cache the comparison result.
    pub async fn evaluate(&self, pool: &PgPool) -> SchemaDiagnostic {
        let diagnostic = read_diagnostic(pool).await;
        *self.diagnostic.lock().expect("schema gate lock") = Some(diagnostic.clone());
        tracing::info!("Schema compatibility check: {}", diagnostic.describe());
        diagnostic
    }

    pub fn reset(&self) {
        *self.diagnostic.lock().expect("schema gate lock") = None;
    }
}

impl Default for SchemaGate {
    fn default() -> Self {
        Self::new()
    }
}

async fn read_diagnostic(pool: &PgPool) -> SchemaDiagnostic {
    let table_exists: Option<String> =
        sqlx::query_scalar("SELECT to_regclass('public.alembic_version')::text")
            .fetch_one(pool)
            .await
            .unwrap_or(None);
    if table_exists.is_none() {
        return incompatible(REASON_MISSING_TABLE, None, None, None);
    }
    let revisions: Vec<String> =
        sqlx::query_scalar("SELECT version_num FROM alembic_version ORDER BY version_num")
            .fetch_all(pool)
            .await
            .unwrap_or_default();
    let revisions: Vec<String> = revisions.into_iter().filter(|r| !r.is_empty()).collect();
    if revisions.is_empty() {
        return incompatible(REASON_MISSING_REVISION, None, None, None);
    }
    if revisions.len() > 1 {
        return incompatible(REASON_MULTIPLE_REVISIONS, None, Some(revisions), None);
    }
    let actual = revisions[0].clone();
    if actual == EXPECTED_SCHEMA_REVISION {
        SchemaDiagnostic {
            status: STATUS_COMPATIBLE.to_string(),
            reason: REASON_COMPATIBLE.to_string(),
            expected_revision: EXPECTED_SCHEMA_REVISION.to_string(),
            actual_revision: Some(actual),
            actual_revisions: None,
            error_type: None,
        }
    } else {
        incompatible(REASON_MISMATCH, Some(actual), None, None)
    }
}

// ---------------------------------------------------------------------------
// Domain types (db_models/registry.py), read-only via sqlx FromRow.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Project {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Repository {
    pub id: Uuid,
    pub project_id: Uuid,
    pub canonical_key: String,
    pub remote_url: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub local_path: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct RepositoryBranch {
    pub id: Uuid,
    pub repository_id: Uuid,
    pub branch_name: String,
    pub head_commit_sha: String,
    pub is_default: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct IndexingRun {
    pub id: Uuid,
    pub repository_id: Uuid,
    pub branch_id: Uuid,
    pub commit_sha: String,
    pub status: String,
    pub files_total: Option<i32>,
    pub files_indexed: Option<i32>,
    pub chunks_total: Option<i32>,
    pub error_message: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct CodeChunkRow {
    pub id: Uuid,
    pub repository_id: Uuid,
    pub branch_id: Uuid,
    pub run_id: Uuid,
    pub ordinal: i32,
    pub commit_sha: String,
    pub file_path: String,
    pub language: Option<String>,
    pub symbol: Option<String>,
    pub chunk_kind: String,
    pub start_line: i32,
    pub end_line: i32,
    pub content: String,
    pub content_hash: String,
    pub token_count: Option<i32>,
    pub created_at: DateTime<Utc>,
}

/// PostgreSQL connection plus the cached schema gate.
#[derive(Debug, Clone)]
pub struct PgStore {
    pool: PgPool,
    schema: SchemaGate,
}

impl PgStore {
    /// Connect to the database and evaluate the schema gate once.
    pub async fn connect(database_url: &str) -> Result<Self, sqlx::Error> {
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .acquire_timeout(std::time::Duration::from_secs(10))
            .connect(database_url)
            .await?;
        let schema = SchemaGate::new();
        schema.evaluate(&pool).await;
        Ok(Self { pool, schema })
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub fn schema(&self) -> &SchemaGate {
        &self.schema
    }
}
