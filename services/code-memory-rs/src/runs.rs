//! Indexing-run lifecycle service (`indexing/runs.py`, data-model.md §4).
//!
//! Every operation is scoped by `(project_id, repository_id)`: a run is only
//! visible and transitionable through the project that owns its repository.
//! Branch ownership is enforced by the composite FK
//! `fk_indexing_runs_repository_branch` and re-checked here so a raw FK violation
//! never escapes as an exception. At most one active run per branch is enforced
//! by `uq_indexing_runs_active`; a violation resolves to a structured
//! `ActiveRunExistsError`.

use sqlx::PgPool;
use uuid::Uuid;

use crate::apperror::AppError;
use crate::pg::{IndexingRun, Repository};
use crate::registry::{REPOSITORY_COLUMNS, is_database_error, map_sqlx, sha_re};

/// Mirrors `TERMINAL_RUN_STATUSES` in `indexing/runs.py`.
pub const TERMINAL_RUN_STATUSES: [&str; 3] = ["succeeded", "failed", "cancelled"];

/// Mirrors `ACTIVE_RUN_STATUSES` in `indexing/chunks.py`.
pub const ACTIVE_RUN_STATUSES: [&str; 2] = ["pending", "running"];

const RUN_COLUMNS: &str = "id, repository_id, branch_id, commit_sha, status, files_total, \
 files_indexed, chunks_total, error_message, started_at, finished_at, created_at, updated_at";

/// Mirrors `_ALLOWED_TRANSITIONS` in `indexing/runs.py`. Terminal statuses, and
/// any status outside the vocabulary, allow nothing.
fn allowed_transitions(status: &str) -> &'static [&'static str] {
    match status {
        "pending" => &["running", "failed", "cancelled"],
        "running" => &["succeeded", "failed", "cancelled"],
        _ => &[],
    }
}

fn is_terminal(status: &str) -> bool {
    TERMINAL_RUN_STATUSES.contains(&status)
}

/// What a lifecycle transition additionally writes to the run row.
enum RunUpdate<'a> {
    None,
    Counters {
        files_total: Option<i32>,
        files_indexed: Option<i32>,
        chunks_total: Option<i32>,
    },
    ErrorMessage(Option<&'a str>),
}

/// Lifecycle service for indexing runs.
pub struct IndexingRunService<'a> {
    pool: &'a PgPool,
}

impl<'a> IndexingRunService<'a> {
    pub fn new(pool: &'a PgPool) -> Self {
        Self { pool }
    }

    /// Open a pending run for one branch at one commit.
    ///
    /// An existing active run on the same branch resolves to
    /// [`AppError::active_run_exists`] instead of a raw constraint violation.
    pub async fn create_run(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        branch_id: Uuid,
        commit_sha: &str,
    ) -> Result<IndexingRun, AppError> {
        if !sha_re().is_match(commit_sha) {
            return Err(AppError::invalid_run_input(
                "commit_sha must be a 40-character hex digest",
            ));
        }
        self.require_repository(project_id, repository_id).await?;
        let owner = sqlx::query_scalar::<_, Uuid>(
            "SELECT repository_id FROM repository_branches WHERE id = $1",
        )
        .bind(branch_id)
        .fetch_optional(self.pool)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "branch lookup failed");
            AppError::registry_error("branch lookup failed")
        })?;
        if owner != Some(repository_id) {
            return Err(AppError::branch_not_found(&branch_id.to_string()));
        }

        let query = format!(
            "INSERT INTO indexing_runs (id, repository_id, branch_id, commit_sha, status, \
             created_at, updated_at) \
             VALUES ($1, $2, $3, $4, 'pending', now(), now()) RETURNING {RUN_COLUMNS}"
        );
        let created = sqlx::query_as::<_, IndexingRun>(&query)
            .bind(Uuid::now_v7())
            .bind(repository_id)
            .bind(branch_id)
            .bind(commit_sha)
            .fetch_one(self.pool)
            .await;
        match created {
            Ok(run) => Ok(run),
            Err(error) if is_database_error(&error) => {
                self.resolve_create_conflict(repository_id, branch_id).await
            }
            Err(error) => {
                tracing::warn!(%error, "indexing run insert failed");
                Err(AppError::indexing_error(
                    "indexing run insert violated a constraint",
                ))
            }
        }
    }

    pub async fn start_run(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        run_id: Uuid,
    ) -> Result<IndexingRun, AppError> {
        self.transition(
            project_id,
            repository_id,
            run_id,
            "running",
            RunUpdate::None,
        )
        .await
    }

    /// Close a run as succeeded, optionally recording its counters.
    pub async fn succeed_run(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        run_id: Uuid,
        files_total: Option<i32>,
        files_indexed: Option<i32>,
        chunks_total: Option<i32>,
    ) -> Result<IndexingRun, AppError> {
        for (name, value) in [
            ("files_total", files_total),
            ("files_indexed", files_indexed),
            ("chunks_total", chunks_total),
        ] {
            if value.is_some_and(|value| value < 0) {
                return Err(AppError::invalid_run_input(&format!(
                    "{name} must be a non-negative integer"
                )));
            }
        }
        self.transition(
            project_id,
            repository_id,
            run_id,
            "succeeded",
            RunUpdate::Counters {
                files_total,
                files_indexed,
                chunks_total,
            },
        )
        .await
    }

    pub async fn fail_run(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        run_id: Uuid,
        error_message: Option<&str>,
    ) -> Result<IndexingRun, AppError> {
        self.transition(
            project_id,
            repository_id,
            run_id,
            "failed",
            RunUpdate::ErrorMessage(error_message),
        )
        .await
    }

    pub async fn cancel_run(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        run_id: Uuid,
    ) -> Result<IndexingRun, AppError> {
        self.transition(
            project_id,
            repository_id,
            run_id,
            "cancelled",
            RunUpdate::None,
        )
        .await
    }

    pub async fn get_run(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        run_id: Uuid,
    ) -> Result<IndexingRun, AppError> {
        self.require_run(project_id, repository_id, run_id).await
    }

    pub async fn list_runs(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
    ) -> Result<Vec<IndexingRun>, AppError> {
        self.require_repository(project_id, repository_id).await?;
        let query = format!(
            "SELECT {RUN_COLUMNS} FROM indexing_runs WHERE repository_id = $1 \
             ORDER BY created_at DESC, id"
        );
        map_sqlx(
            "run listing",
            sqlx::query_as::<_, IndexingRun>(&query)
                .bind(repository_id)
                .fetch_all(self.pool)
                .await,
        )
    }

    async fn transition(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        run_id: Uuid,
        target: &str,
        update: RunUpdate<'_>,
    ) -> Result<IndexingRun, AppError> {
        let run = self.require_run(project_id, repository_id, run_id).await?;
        if !allowed_transitions(&run.status).contains(&target) {
            return Err(AppError::invalid_run_transition(&run.status, target));
        }

        let mut assignments = vec!["status = $3".to_string(), "updated_at = now()".to_string()];
        if target == "running" {
            assignments.push("started_at = now()".to_string());
        }
        if is_terminal(target) {
            assignments.push("finished_at = now()".to_string());
        }

        let mut counter_binds: Vec<i32> = Vec::new();
        let mut message_bind: Option<&str> = None;
        match update {
            RunUpdate::Counters {
                files_total,
                files_indexed,
                chunks_total,
            } => {
                let mut next = assignments.len() as i64;
                for (column, value) in [
                    ("files_total", files_total),
                    ("files_indexed", files_indexed),
                    ("chunks_total", chunks_total),
                ] {
                    if let Some(value) = value {
                        next += 1;
                        assignments.push(format!("{column} = ${next}"));
                        counter_binds.push(value);
                    }
                }
            }
            RunUpdate::ErrorMessage(message) => {
                let next = assignments.len() as i64 + 1;
                assignments.push(format!("error_message = ${next}"));
                message_bind = message;
            }
            RunUpdate::None => {}
        }

        let query = format!(
            "UPDATE indexing_runs SET {} WHERE id = $1 AND repository_id = $2 \
             RETURNING {RUN_COLUMNS}",
            assignments.join(", ")
        );
        let mut query = sqlx::query_as::<_, IndexingRun>(&query)
            .bind(run_id)
            .bind(repository_id)
            .bind(target);
        for value in counter_binds {
            query = query.bind(value);
        }
        if let Some(message) = message_bind {
            query = query.bind(message);
        }

        let updated = map_sqlx("run transition", query.fetch_optional(self.pool).await)?;
        updated.ok_or_else(|| AppError::run_not_found(&run_id.to_string()))
    }

    /// Resolve an insert conflict: an active run on the branch is the only
    /// expected cause, anything else is an internal inconsistency.
    async fn resolve_create_conflict(
        &self,
        repository_id: Uuid,
        branch_id: Uuid,
    ) -> Result<IndexingRun, AppError> {
        let query = format!(
            "SELECT {RUN_COLUMNS} FROM indexing_runs WHERE repository_id = $1 AND branch_id = $2 \
             AND status IN ('pending', 'running') LIMIT 1"
        );
        let active = map_sqlx(
            "active run lookup",
            sqlx::query_as::<_, IndexingRun>(&query)
                .bind(repository_id)
                .bind(branch_id)
                .fetch_optional(self.pool)
                .await,
        )?;
        match active {
            Some(_) => Err(AppError::active_run_exists(
                &repository_id.to_string(),
                &branch_id.to_string(),
            )),
            None => Err(AppError::indexing_error(
                "indexing run insert violated a constraint",
            )),
        }
    }

    async fn require_repository(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
    ) -> Result<Repository, AppError> {
        let query = format!("SELECT {REPOSITORY_COLUMNS} FROM repositories WHERE id = $1");
        let repository = map_sqlx(
            "repository lookup",
            sqlx::query_as::<_, Repository>(&query)
                .bind(repository_id)
                .fetch_optional(self.pool)
                .await,
        )?;
        match repository {
            Some(repository) if repository.project_id == project_id => Ok(repository),
            _ => Err(AppError::repository_not_found(&repository_id.to_string())),
        }
    }

    async fn require_run(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        run_id: Uuid,
    ) -> Result<IndexingRun, AppError> {
        self.require_repository(project_id, repository_id).await?;
        let query = format!("SELECT {RUN_COLUMNS} FROM indexing_runs WHERE id = $1");
        let run = map_sqlx(
            "run lookup",
            sqlx::query_as::<_, IndexingRun>(&query)
                .bind(run_id)
                .fetch_optional(self.pool)
                .await,
        )?;
        match run {
            Some(run) if run.repository_id == repository_id => Ok(run),
            _ => Err(AppError::run_not_found(&run_id.to_string())),
        }
    }
}
