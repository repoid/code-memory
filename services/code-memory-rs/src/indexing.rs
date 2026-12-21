//! Repository indexing orchestration (`indexing/repository_indexer.py`).
//!
//! One call indexes one repository of one project into PostgreSQL and the vector
//! backend: resolve git metadata, resolve or register the branch row, open an
//! indexing run, discover and chunk files, persist chunks, then embed and upsert
//! through [`crate::sync::SyncService`]. PostgreSQL stays authoritative: chunks
//! are committed before their vectors exist, and a failed sync leaves the run
//! failed while the committed rows stay available for reconciliation.
//!
//! Per-batch flushes are dispatched behind a semaphore of `workers` permits, so
//! a caller bounds concurrent database writes and backend calls without losing
//! the PostgreSQL-first ordering inside a batch. `workers = 1` reproduces the
//! sequential Python behaviour.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use sqlx::PgPool;
use tokio::sync::{Semaphore, SemaphorePermit};
use uuid::Uuid;

use crate::apperror::AppError;
use crate::chunker::DEFAULT_CHUNK_LINES;
use crate::chunker::{CHUNK_KIND, MAX_CHUNKS_PER_FILE, chunk_file, embed_text};
use crate::chunks::{ChunkInput, CodeChunkService};
use crate::config::DEFAULT_WORKSPACE_ROOT;
use crate::contract::VectorRecord;
use crate::discovery::{
    DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_FILES, REASON_OUTSIDE_ROOT, discover_files, is_within_root,
    read_text,
};
use crate::pg::RepositoryBranch;
use crate::registry::{BranchRegistryService, RepositoryRegistryService};
use crate::runs::IndexingRunService;
use crate::sync::SyncService;

/// Mirrors `GIT_TIMEOUT_SECONDS` in `indexing/repository_indexer.py`.
pub const GIT_TIMEOUT_SECONDS: u64 = 30;

/// Mirrors `MAX_REPORTED_FAILURES` in `indexing/repository_indexer.py`.
pub const MAX_REPORTED_FAILURES: usize = 20;

/// Failure reason when a discovered file could not be read.
pub const REASON_UNREADABLE: &str = "unreadable";
/// Failure reason when a discovered file produced no chunks.
pub const REASON_NO_INDEXABLE_CONTENT: &str = "no_indexable_content";
/// Failure reason when a persisted batch failed to reach the vector backend.
pub const REASON_SYNC_FAILED: &str = "sync_failed";

/// One accounted failure or skip, safe to return to a caller.
#[derive(Debug, Clone, Serialize)]
pub struct IndexFailure {
    pub scope: &'static str,
    pub reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
}

/// Outcome of one indexing run, including every accounted failure.
#[derive(Debug, Clone, Serialize)]
pub struct IndexResult {
    pub project_id: String,
    pub repository_id: String,
    pub repository_name: String,
    pub branch: String,
    pub commit_sha: String,
    pub run_id: String,
    pub run_status: String,
    pub files_discovered: usize,
    pub files_indexed: usize,
    pub files_skipped: usize,
    pub chunks_persisted: usize,
    pub vectors_synced: usize,
    pub truncated: bool,
    pub skipped_reasons: BTreeMap<String, usize>,
    pub failures: Vec<IndexFailure>,
    pub failures_total: usize,
    pub elapsed_ms: u128,
}

/// Tuning knobs for one indexer, mirroring the Python constructor arguments.
#[derive(Debug, Clone)]
pub struct IndexingOptions {
    pub collection: String,
    pub workspace_root: String,
    pub chunk_lines: usize,
    pub max_file_bytes: u64,
    pub batch_size: usize,
    pub workers: usize,
}

impl Default for IndexingOptions {
    fn default() -> Self {
        Self {
            collection: crate::config::DEFAULT_QDRANT_CODE_COLLECTION.to_string(),
            workspace_root: DEFAULT_WORKSPACE_ROOT.to_string(),
            chunk_lines: DEFAULT_CHUNK_LINES,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            batch_size: crate::config::DEFAULT_INDEXING_BATCH_SIZE.max(1) as usize,
            workers: crate::config::DEFAULT_INDEXING_WORKERS.max(1) as usize,
        }
    }
}

/// Index one repository checkout into the shared `code_chunks` collection.
///
/// The indexer owns no state beyond its configuration, so a caller may build one
/// per request. Every step is scoped by `(project_id, repository_id)` and
/// delegates persistence to the registry, run, chunk and write-path services,
/// which never surface raw driver exceptions.
pub struct RepositoryIndexer<'a> {
    pool: &'a PgPool,
    sync: Arc<SyncService>,
    options: IndexingOptions,
}

impl<'a> RepositoryIndexer<'a> {
    pub fn new(pool: &'a PgPool, sync: Arc<SyncService>, options: IndexingOptions) -> Self {
        Self {
            pool,
            sync,
            options,
        }
    }

    /// Index the current checkout of one repository.
    ///
    /// A handled failure still leaves the run terminated: when the checkout walk
    /// raises, the run is failed before the error propagates, so no handled
    /// failure can leave a permanently active run.
    pub async fn index(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        branch: Option<&str>,
    ) -> Result<IndexResult, AppError> {
        let started = std::time::Instant::now();
        let repositories = RepositoryRegistryService::new(self.pool, &self.options.workspace_root);
        let repository = repositories
            .get_repository(project_id, repository_id)
            .await?;
        let root = checkout_root(repository.local_path.as_deref())?;
        let commit_sha = head_commit(&root).await?;
        let branch_name = resolve_branch_name(&root, branch).await?;
        let branch_row = self
            .resolve_branch(project_id, repository_id, &branch_name, &commit_sha)
            .await?;

        let runs = IndexingRunService::new(self.pool);
        let run = runs
            .create_run(project_id, repository_id, branch_row.id, &commit_sha)
            .await?;
        runs.start_run(project_id, repository_id, run.id).await?;

        let outcome = match self
            .index_checkout(project_id, repository_id, run.id, &root)
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => {
                self.fail_best_effort(project_id, repository_id, run.id)
                    .await;
                return Err(error);
            }
        };

        let failures_total = outcome.failures.len();
        let sync_failures = outcome
            .failures
            .iter()
            .filter(|failure| failure.scope == "sync")
            .count();
        let status = if outcome.failures.is_empty() && !outcome.truncated {
            "succeeded"
        } else {
            "failed"
        };
        if status == "succeeded" {
            runs.succeed_run(
                project_id,
                repository_id,
                run.id,
                Some(outcome.files_discovered as i32),
                Some(outcome.files_indexed as i32),
                Some(outcome.chunks_persisted as i32),
            )
            .await?;
        } else {
            runs.fail_run(
                project_id,
                repository_id,
                run.id,
                Some(&incomplete_summary(
                    outcome.discovery_truncated,
                    outcome.truncated_files,
                    failures_total,
                    sync_failures,
                )),
            )
            .await?;
        }

        let skipped_total: usize = outcome.skipped_reasons.values().sum();
        Ok(IndexResult {
            project_id: project_id.to_string(),
            repository_id: repository_id.to_string(),
            repository_name: repository.name.clone(),
            branch: branch_row.branch_name.clone(),
            commit_sha: commit_sha.clone(),
            run_id: run.id.to_string(),
            run_status: status.to_string(),
            files_discovered: outcome.files_discovered,
            files_indexed: outcome.files_indexed,
            files_skipped: skipped_total,
            chunks_persisted: outcome.chunks_persisted,
            vectors_synced: outcome.vectors_synced,
            truncated: outcome.truncated,
            skipped_reasons: outcome.skipped_reasons,
            failures: bounded(outcome.failures, MAX_REPORTED_FAILURES),
            failures_total,
            elapsed_ms: started.elapsed().as_millis(),
        })
    }

    async fn index_checkout(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        run_id: Uuid,
        root: &Path,
    ) -> Result<CheckoutOutcome, AppError> {
        let discovery = discover_files(root, self.options.max_file_bytes, DEFAULT_MAX_FILES);
        let mut skipped_reasons: BTreeMap<String, usize> = BTreeMap::new();
        for skipped in &discovery.skipped {
            *skipped_reasons
                .entry(skipped.reason.to_string())
                .or_insert(0) += 1;
        }

        let mut failures: Vec<IndexFailure> = Vec::new();
        let permits = Arc::new(Semaphore::new(self.options.workers.max(1)));
        let mut pending: Vec<(ChunkInput, String)> = Vec::new();
        let mut ordinal: i32 = 0;
        let mut files_indexed = 0usize;
        let mut truncated_files = 0usize;
        let mut flushes: Vec<tokio::task::JoinHandle<Result<FlushOutcome, AppError>>> = Vec::new();

        for item in &discovery.files {
            let target = root.join(&item.path);
            if !is_within_root(root, &target) {
                failures.push(IndexFailure {
                    scope: "file",
                    reason: REASON_OUTSIDE_ROOT,
                    path: Some(item.path.clone()),
                    record_id: None,
                    stage: None,
                });
                continue;
            }
            let content = match read_text(&target) {
                Some(content) => content,
                None => {
                    failures.push(IndexFailure {
                        scope: "file",
                        reason: REASON_UNREADABLE,
                        path: Some(item.path.clone()),
                        record_id: None,
                        stage: None,
                    });
                    continue;
                }
            };
            let result = chunk_file(
                &content,
                &item.path,
                &item.language,
                self.options.chunk_lines,
                MAX_CHUNKS_PER_FILE,
            )?;
            if result.drafts.is_empty() {
                *skipped_reasons
                    .entry(REASON_NO_INDEXABLE_CONTENT.to_string())
                    .or_insert(0) += 1;
                continue;
            }
            if result.truncated {
                truncated_files += 1;
            }
            files_indexed += 1;
            for draft in result.drafts {
                pending.push((
                    ChunkInput {
                        ordinal,
                        file_path: draft.file_path.clone(),
                        chunk_kind: CHUNK_KIND.to_string(),
                        start_line: draft.start_line as i32,
                        end_line: draft.end_line as i32,
                        content: draft.content.clone(),
                        content_hash: None,
                        language: Some(draft.language.clone()),
                        symbol: None,
                        token_count: None,
                    },
                    embed_text(&draft),
                ));
                ordinal += 1;
                if pending.len() >= self.options.batch_size {
                    let batch = std::mem::take(&mut pending);
                    flushes.push(self.dispatch(
                        project_id,
                        repository_id,
                        run_id,
                        batch,
                        Arc::clone(&permits),
                    ));
                }
            }
        }
        if !pending.is_empty() {
            let batch = std::mem::take(&mut pending);
            flushes.push(self.dispatch(
                project_id,
                repository_id,
                run_id,
                batch,
                Arc::clone(&permits),
            ));
        }

        let mut chunks_persisted = 0usize;
        let mut vectors_synced = 0usize;
        for flush in flushes {
            let outcome = flush
                .await
                .map_err(|error| {
                    tracing::warn!(%error, "indexing flush task failed");
                    AppError::indexing_error("indexing flush task failed")
                })?
                .map_err(|error| {
                    tracing::warn!(%error, "indexing flush failed");
                    error
                })?;
            chunks_persisted += outcome.persisted;
            vectors_synced += outcome.synced;
            failures.extend(outcome.failures);
        }

        Ok(CheckoutOutcome {
            files_discovered: discovery.files.len(),
            files_indexed,
            chunks_persisted,
            vectors_synced,
            truncated: discovery.truncated || truncated_files > 0,
            truncated_files,
            discovery_truncated: discovery.truncated,
            skipped_reasons,
            failures,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        run_id: Uuid,
        batch: Vec<(ChunkInput, String)>,
        permits: Arc<Semaphore>,
    ) -> tokio::task::JoinHandle<Result<FlushOutcome, AppError>> {
        let pool = self.pool.clone();
        let sync = Arc::clone(&self.sync);
        let options = self.options.clone();
        tokio::spawn(async move {
            let _permit: SemaphorePermit<'_> = permits
                .acquire()
                .await
                .map_err(|_| AppError::indexing_error("indexing worker permits closed"))?;
            flush(
                &pool,
                &sync,
                &options.collection,
                project_id,
                repository_id,
                run_id,
                batch,
            )
            .await
        })
    }

    /// Resolve the branch row for this checkout, keeping its head commit current.
    ///
    /// An existing branch keeps its ID, name and default flag; only its recorded
    /// head commit advances to the checkout's current HEAD, so re-indexing never
    /// duplicates or renames the branch and historical runs stay untouched.
    async fn resolve_branch(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        branch_name: &str,
        commit_sha: &str,
    ) -> Result<RepositoryBranch, AppError> {
        let branches = BranchRegistryService::new(self.pool);
        let existing = branches.list_branches(project_id, repository_id).await?;
        if let Some(branch) = existing
            .iter()
            .find(|branch| branch.branch_name == branch_name)
        {
            return branches
                .update_head_commit(project_id, repository_id, branch.id, commit_sha)
                .await;
        }
        branches
            .create_branch(
                project_id,
                repository_id,
                branch_name,
                commit_sha,
                existing.is_empty(),
            )
            .await
    }

    async fn fail_best_effort(&self, project_id: Uuid, repository_id: Uuid, run_id: Uuid) {
        let runs = IndexingRunService::new(self.pool);
        if let Err(error) = runs
            .fail_run(
                project_id,
                repository_id,
                run_id,
                Some("indexing interrupted"),
            )
            .await
        {
            tracing::warn!(%run_id, %error, "could not mark run failed");
        }
    }
}

struct CheckoutOutcome {
    files_discovered: usize,
    files_indexed: usize,
    chunks_persisted: usize,
    vectors_synced: usize,
    truncated: bool,
    truncated_files: usize,
    discovery_truncated: bool,
    skipped_reasons: BTreeMap<String, usize>,
    failures: Vec<IndexFailure>,
}

struct FlushOutcome {
    persisted: usize,
    synced: usize,
    failures: Vec<IndexFailure>,
}

/// Commit chunks, then embed and upsert them (contract §3, PostgreSQL first).
///
/// A sync failure never rolls the committed chunks back; it is reported so the
/// caller can mark the run failed and leave reconciliation the retry.
async fn flush(
    pool: &PgPool,
    sync: &SyncService,
    collection: &str,
    project_id: Uuid,
    repository_id: Uuid,
    run_id: Uuid,
    batch: Vec<(ChunkInput, String)>,
) -> Result<FlushOutcome, AppError> {
    let inputs: Vec<ChunkInput> = batch.iter().map(|(chunk, _)| chunk.clone()).collect();
    let chunks = CodeChunkService::new(pool);
    let created = chunks
        .insert_chunks(project_id, repository_id, run_id, &inputs)
        .await?;
    let records: Vec<VectorRecord> = created
        .iter()
        .zip(batch.iter())
        .map(|(chunk, (_, text))| VectorRecord {
            id: chunk.id,
            text: text.clone(),
            payload: crate::sync::chunk_payload(
                project_id,
                repository_id,
                chunk.branch_id,
                &chunk.commit_sha,
                &chunk.file_path,
                chunk.language.as_deref(),
                Some(&chunk.content_hash),
            ),
        })
        .collect();
    let summary = sync.sync_records(collection, &records, false).await?;
    let failures = summary
        .failures
        .iter()
        .map(|failure| IndexFailure {
            scope: "sync",
            reason: REASON_SYNC_FAILED,
            path: None,
            record_id: Some(failure.record_id.to_string()),
            stage: Some(failure.stage.to_string()),
        })
        .collect();
    Ok(FlushOutcome {
        persisted: created.len(),
        synced: summary.synced,
        failures,
    })
}

fn checkout_root(local_path: Option<&str>) -> Result<PathBuf, AppError> {
    match local_path.filter(|path| !path.is_empty()) {
        None => Err(AppError::local_path_unavailable(
            "no local_path registered",
            local_path,
        )),
        Some(path) => {
            let root = PathBuf::from(path);
            if !root.is_dir() {
                return Err(AppError::local_path_unavailable(
                    "local_path is not a directory",
                    local_path,
                ));
            }
            Ok(root)
        }
    }
}

async fn head_commit(root: &Path) -> Result<String, AppError> {
    run_git(root, &["rev-parse", "HEAD"]).await
}

/// Validate `requested` against the checkout, returning the recorded name.
///
/// Provenance is decided before any run is created: a detached HEAD cannot carry
/// a named branch, and a named branch must be the checkout's current branch. Only
/// branch names travel in the error, never a remote URL.
async fn resolve_branch_name(root: &Path, requested: Option<&str>) -> Result<String, AppError> {
    let current = run_git(root, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    let detached = current.is_empty() || current == "HEAD";
    let name = match requested {
        None if detached => {
            return Err(AppError::unsupported_branch(
                "detached HEAD requires an explicit branch",
            ));
        }
        None => current.clone(),
        Some(requested) if detached => {
            return Err(AppError::unsupported_branch(&format!(
                "detached HEAD cannot be indexed under branch: {requested}"
            )));
        }
        Some(requested) => requested.to_string(),
    };
    if name != current {
        return Err(AppError::branch_mismatch(&name, &current));
    }
    Ok(current)
}

async fn run_git(root: &Path, arguments: &[&str]) -> Result<String, AppError> {
    let mut command = tokio::process::Command::new("git");
    command.arg("-C").arg(root).args(arguments);
    let output = match tokio::time::timeout(
        Duration::from_secs(GIT_TIMEOUT_SECONDS),
        command.output(),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            return Err(AppError::git_repository_error(&format!("{error}")));
        }
        Err(_) => return Err(AppError::git_repository_error("git timed out")),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        return Err(AppError::git_repository_error(&git_reason(
            &stderr,
            output.status.code(),
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn git_reason(stderr: &str, returncode: Option<i32>) -> String {
    let message: Vec<&str> = stderr.trim().lines().collect();
    let detail = message
        .first()
        .map(|line| line.chars().take(200).collect::<String>())
        .unwrap_or_default();
    let code = returncode
        .map(|code| code.to_string())
        .unwrap_or("None".to_string());
    if detail.is_empty() {
        format!("exit {code}")
    } else {
        format!("{detail} (exit {code})")
    }
}

/// Build a credential-free reason for a failed run, naming every gap.
fn incomplete_summary(
    discovery_truncated: bool,
    truncated_files: usize,
    total: usize,
    sync_failures: usize,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if discovery_truncated {
        parts.push("discovery truncated at the max-files limit".to_string());
    }
    if truncated_files > 0 {
        parts.push(format!(
            "{truncated_files} file(s) exceeded the per-file chunk limit"
        ));
    }
    if total > 0 {
        parts.push(format!("{total} failure(s)"));
    }
    if sync_failures > 0 {
        parts.push(format!("{sync_failures} vector sync failure(s)"));
    }
    format!("indexing incomplete: {}", parts.join("; "))
}

fn bounded(failures: Vec<IndexFailure>, limit: usize) -> Vec<IndexFailure> {
    failures.into_iter().take(limit).collect()
}
