//! Batch persistence for code chunks (`indexing/chunks.py`, data-model.md §5).
//!
//! `repository_id`, `branch_id`, `run_id` and `commit_sha` are always derived
//! from the producing run, so the 4-column composite FK
//! `fk_code_chunks_run_provenance` can never disagree: the run exists, belongs to
//! the chunk's repository, belongs to the chunk's branch, and indexed the chunk's
//! exact commit. Chunk insertion is only allowed while the run is pending or
//! running. Raw database exceptions never escape this API; uniqueness violations
//! resolve to a structured `ChunkConflictError`.

use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::apperror::AppError;
use crate::pg::{CodeChunkRow, Repository};
use crate::qualification::sha256_hex;
use crate::registry::{REPOSITORY_COLUMNS, map_sqlx};

/// Mirrors `CONTENT_HASH_PATTERN` in `indexing/chunks.py`.
pub const CONTENT_HASH_PATTERN: &str = r"^[0-9a-fA-F]{64}$";

/// Mirrors `VALID_CHUNK_KINDS` in `indexing/chunks.py`.
pub const VALID_CHUNK_KINDS: [&str; 3] = ["symbol", "file", "block"];

/// Mirrors `MAX_FILE_PATH_LENGTH` in `indexing/chunks.py`.
pub const MAX_FILE_PATH_LENGTH: usize = 4096;
/// Mirrors `MAX_LANGUAGE_LENGTH` in `indexing/chunks.py`.
pub const MAX_LANGUAGE_LENGTH: usize = 64;
/// Mirrors `MAX_SYMBOL_LENGTH` in `indexing/chunks.py`.
pub const MAX_SYMBOL_LENGTH: usize = 512;

const RUN_PROVENANCE_COLUMNS: &str = "id, repository_id, branch_id, commit_sha, status";
const CHUNK_COLUMNS: &str = "id, repository_id, branch_id, run_id, ordinal, commit_sha, \
 file_path, language, symbol, chunk_kind, start_line, end_line, content, content_hash, \
 token_count, created_at";

/// The subset of `indexing_runs` that chunk provenance is derived from.
#[derive(Debug, Clone, sqlx::FromRow)]
struct RunProvenance {
    id: Uuid,
    repository_id: Uuid,
    branch_id: Uuid,
    commit_sha: String,
    status: String,
}

fn invalid(reason: impl Into<String>) -> AppError {
    AppError::invalid_chunk_input(&format!("invalid chunk input: {}", reason.into()))
}

/// One indexed code unit; provenance is always derived from the run.
///
/// `content_hash` is optional: when omitted the service computes the SHA-256 hex
/// digest of `content`. When supplied it must be a 64-character hex digest that
/// matches the computed value, so a commit SHA (40 hex) can never be mistaken
/// for a content hash (64 hex).
#[derive(Debug, Clone)]
pub struct ChunkInput {
    pub ordinal: i32,
    pub file_path: String,
    pub chunk_kind: String,
    pub start_line: i32,
    pub end_line: i32,
    pub content: String,
    pub content_hash: Option<String>,
    pub language: Option<String>,
    pub symbol: Option<String>,
    pub token_count: Option<i32>,
}

/// A prepared chunk whose hash has been computed and verified.
#[derive(Debug)]
struct PreparedChunk {
    ordinal: i32,
    file_path: String,
    chunk_kind: String,
    start_line: i32,
    end_line: i32,
    content: String,
    content_hash: String,
    language: Option<String>,
    symbol: Option<String>,
    token_count: Option<i32>,
}

/// Batch persistence for code chunks.
pub struct CodeChunkService<'a> {
    pool: &'a PgPool,
}

impl<'a> CodeChunkService<'a> {
    pub fn new(pool: &'a PgPool) -> Self {
        Self { pool }
    }

    /// Insert one batch of chunks, deriving all provenance from `run_id`.
    ///
    /// The batch is written in a single transaction, so a rejected chunk leaves
    /// no partial rows behind, matching the Python flush semantics.
    pub async fn insert_chunks(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        run_id: Uuid,
        chunks: &[ChunkInput],
    ) -> Result<Vec<CodeChunkRow>, AppError> {
        if chunks.is_empty() {
            return Ok(Vec::new());
        }
        let mut prepared: Vec<PreparedChunk> = Vec::with_capacity(chunks.len());
        let mut seen_ordinals: std::collections::HashSet<i32> = std::collections::HashSet::new();
        for chunk in chunks {
            let item = prepare(chunk)?;
            if !seen_ordinals.insert(item.ordinal) {
                return Err(invalid(format!("duplicate ordinal {}", item.ordinal)));
            }
            prepared.push(item);
        }

        let mut tx: Transaction<'_, Postgres> = self.pool.begin().await.map_err(|error| {
            tracing::warn!(%error, "chunk transaction begin failed");
            AppError::registry_error("chunk transaction failed")
        })?;

        let repository = sqlx::query_as::<_, Repository>(&format!(
            "SELECT {REPOSITORY_COLUMNS} FROM repositories WHERE id = $1"
        ))
        .bind(repository_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "repository lookup failed");
            AppError::registry_error("repository lookup failed")
        })?;
        if repository.is_none_or(|repository| repository.project_id != project_id) {
            return Err(AppError::repository_not_found(&repository_id.to_string()));
        }

        let run = sqlx::query_as::<_, RunProvenance>(&format!(
            "SELECT {RUN_PROVENANCE_COLUMNS} FROM indexing_runs WHERE id = $1"
        ))
        .bind(run_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "run lookup failed");
            AppError::registry_error("run lookup failed")
        })?;
        let run = match run {
            Some(run) if run.repository_id == repository_id => run,
            _ => return Err(AppError::run_not_found(&run_id.to_string())),
        };
        if !crate::runs::ACTIVE_RUN_STATUSES.contains(&run.status.as_str()) {
            return Err(AppError::run_not_active(&run_id.to_string(), &run.status));
        }

        let insert =
            "INSERT INTO code_chunks (id, repository_id, branch_id, run_id, commit_sha, ordinal, \
         file_path, language, symbol, chunk_kind, start_line, end_line, content, \
         content_hash, token_count, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, now())"
                .to_string();
        let mut created: Vec<CodeChunkRow> = Vec::with_capacity(prepared.len());
        for item in &prepared {
            let id = Uuid::now_v7();
            sqlx::query(&insert)
                .bind(id)
                .bind(run.repository_id)
                .bind(run.branch_id)
                .bind(run.id)
                .bind(&run.commit_sha)
                .bind(item.ordinal)
                .bind(&item.file_path)
                .bind(item.language.as_deref())
                .bind(item.symbol.as_deref())
                .bind(&item.chunk_kind)
                .bind(item.start_line)
                .bind(item.end_line)
                .bind(&item.content)
                .bind(&item.content_hash)
                .bind(item.token_count)
                .execute(&mut *tx)
                .await
                .map_err(|error| {
                    if crate::registry::is_database_error(&error) {
                        return AppError::chunk_conflict(
                            "duplicate ordinal or provenance constraint violation",
                        );
                    }
                    tracing::warn!(%error, "chunk insert failed");
                    AppError::registry_error("chunk insert failed")
                })?;
            created.push(CodeChunkRow {
                id,
                repository_id: run.repository_id,
                branch_id: run.branch_id,
                run_id: run.id,
                ordinal: item.ordinal,
                commit_sha: run.commit_sha.clone(),
                file_path: item.file_path.clone(),
                language: item.language.clone(),
                symbol: item.symbol.clone(),
                chunk_kind: item.chunk_kind.clone(),
                start_line: item.start_line,
                end_line: item.end_line,
                content: item.content.clone(),
                content_hash: item.content_hash.clone(),
                token_count: item.token_count,
                created_at: chrono::Utc::now(),
            });
        }
        tx.commit().await.map_err(|error| {
            tracing::warn!(%error, "chunk transaction commit failed");
            AppError::registry_error("chunk transaction failed")
        })?;
        Ok(created)
    }

    /// List chunks in a repository, optionally narrowed to one branch or commit.
    pub async fn list_chunks(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        branch_id: Option<Uuid>,
        commit_sha: Option<&str>,
    ) -> Result<Vec<CodeChunkRow>, AppError> {
        self.require_repository(project_id, repository_id).await?;
        let mut statement =
            format!("SELECT {CHUNK_COLUMNS} FROM code_chunks WHERE repository_id = $1");
        if branch_id.is_some() {
            statement.push_str(" AND branch_id = $2");
        }
        if commit_sha.is_some() {
            let index = if branch_id.is_some() { "$3" } else { "$2" };
            statement.push_str(&format!(" AND commit_sha = {index}"));
        }
        statement.push_str(" ORDER BY run_id, ordinal");

        let mut query = sqlx::query_as::<_, CodeChunkRow>(&statement).bind(repository_id);
        if let Some(branch_id) = branch_id {
            query = query.bind(branch_id);
        }
        if let Some(commit_sha) = commit_sha {
            query = query.bind(commit_sha);
        }
        map_sqlx("chunk listing", query.fetch_all(self.pool).await)
    }

    /// Read one chunk, scoped to its repository.
    pub async fn get_chunk(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        chunk_id: Uuid,
    ) -> Result<CodeChunkRow, AppError> {
        self.require_repository(project_id, repository_id).await?;
        let query = format!("SELECT {CHUNK_COLUMNS} FROM code_chunks WHERE id = $1");
        let chunk = map_sqlx(
            "chunk lookup",
            sqlx::query_as::<_, CodeChunkRow>(&query)
                .bind(chunk_id)
                .fetch_optional(self.pool)
                .await,
        )?;
        match chunk {
            Some(chunk) if chunk.repository_id == repository_id => Ok(chunk),
            _ => Err(AppError::chunk_not_found(&chunk_id.to_string())),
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
}

/// Validate one chunk input and compute or verify its content hash.
///
/// Mirrors `CodeChunkService._prepare`. A supplied `content_hash` must equal the
/// computed digest, so a commit SHA can never pass for a content hash.
fn prepare(chunk: &ChunkInput) -> Result<PreparedChunk, AppError> {
    if chunk.ordinal < 0 {
        return Err(invalid("ordinal must be non-negative"));
    }
    if chunk.file_path.is_empty() {
        return Err(invalid("file_path must be a non-empty string"));
    }
    if chunk.file_path.chars().count() > MAX_FILE_PATH_LENGTH {
        return Err(invalid("file_path has an invalid length"));
    }
    if let Some(language) = &chunk.language
        && language.chars().count() > MAX_LANGUAGE_LENGTH
    {
        return Err(invalid("language has an invalid length"));
    }
    if let Some(symbol) = &chunk.symbol
        && symbol.chars().count() > MAX_SYMBOL_LENGTH
    {
        return Err(invalid("symbol has an invalid length"));
    }
    if !VALID_CHUNK_KINDS.contains(&chunk.chunk_kind.as_str()) {
        return Err(invalid(format!("unknown chunk_kind: {}", chunk.chunk_kind)));
    }
    for (name, value) in [
        ("start_line", chunk.start_line),
        ("end_line", chunk.end_line),
    ] {
        if value < 1 {
            return Err(invalid(format!("{name} must be a positive integer")));
        }
    }
    if chunk.end_line < chunk.start_line {
        return Err(invalid(
            "end_line must be greater than or equal to start_line",
        ));
    }
    if chunk.content.is_empty() {
        return Err(invalid("content must be a non-empty string"));
    }
    if chunk.token_count.is_some_and(|count| count < 0) {
        return Err(invalid("token_count must be a non-negative integer"));
    }

    let computed_hash = sha256_hex(chunk.content.as_bytes());
    let content_hash = match &chunk.content_hash {
        None => computed_hash,
        Some(supplied) => {
            if supplied.len() != 64 || !supplied.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(invalid("content_hash must be a 64-character hex digest"));
            }
            if *supplied != computed_hash {
                return Err(invalid("content_hash does not match content"));
            }
            computed_hash
        }
    };

    Ok(PreparedChunk {
        ordinal: chunk.ordinal,
        file_path: chunk.file_path.clone(),
        chunk_kind: chunk.chunk_kind.clone(),
        start_line: chunk.start_line,
        end_line: chunk.end_line,
        content: chunk.content.clone(),
        content_hash,
        language: chunk.language.clone(),
        symbol: chunk.symbol.clone(),
        token_count: chunk.token_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> ChunkInput {
        ChunkInput {
            ordinal: 0,
            file_path: "src/main.rs".to_string(),
            chunk_kind: "file".to_string(),
            start_line: 1,
            end_line: 1,
            content: "fn main() {}".to_string(),
            content_hash: None,
            language: Some("rust".to_string()),
            symbol: None,
            token_count: None,
        }
    }

    #[test]
    fn computes_content_hash_when_omitted() {
        let prepared = prepare(&base()).expect("input is valid");
        assert_eq!(prepared.content_hash, sha256_hex(b"fn main() {}"));
    }

    #[test]
    fn accepts_a_matching_content_hash() {
        let mut chunk = base();
        chunk.content_hash = Some(sha256_hex(b"fn main() {}"));
        let prepared = prepare(&chunk).expect("matching hash is accepted");
        assert_eq!(prepared.content_hash, sha256_hex(b"fn main() {}"));
    }

    #[test]
    fn rejects_a_commit_sha_as_content_hash() {
        let mut chunk = base();
        chunk.content_hash = Some("a".repeat(40));
        let error = prepare(&chunk).expect_err("40 hex is not a content hash");
        assert_eq!(error.code, "invalid_chunk_input_error");
        assert_eq!(
            error.message,
            "invalid chunk input: content_hash must be a 64-character hex digest"
        );
    }

    #[test]
    fn rejects_a_mismatched_content_hash() {
        let mut chunk = base();
        chunk.content_hash = Some(sha256_hex(b"other"));
        let error = prepare(&chunk).expect_err("digest must match content");
        assert_eq!(
            error.message,
            "invalid chunk input: content_hash does not match content"
        );
    }

    #[test]
    fn rejects_unknown_chunk_kind() {
        let mut chunk = base();
        chunk.chunk_kind = "snippet".to_string();
        let error = prepare(&chunk).expect_err("kind must be known");
        assert_eq!(
            error.message,
            "invalid chunk input: unknown chunk_kind: snippet"
        );
    }

    #[test]
    fn rejects_reversed_line_window() {
        let mut chunk = base();
        chunk.start_line = 5;
        chunk.end_line = 4;
        let error = prepare(&chunk).expect_err("end_line must not precede start_line");
        assert_eq!(
            error.message,
            "invalid chunk input: end_line must be greater than or equal to start_line"
        );
    }

    #[test]
    fn rejects_empty_content() {
        let mut chunk = base();
        chunk.content = String::new();
        let error = prepare(&chunk).expect_err("content must not be empty");
        assert_eq!(
            error.message,
            "invalid chunk input: content must be a non-empty string"
        );
    }

    #[test]
    fn rejects_negative_ordinal() {
        let mut chunk = base();
        chunk.ordinal = -1;
        let error = prepare(&chunk).expect_err("ordinal must be non-negative");
        assert_eq!(
            error.message,
            "invalid chunk input: ordinal must be non-negative"
        );
    }

    #[test]
    fn enforces_field_length_limits() {
        let mut chunk = base();
        chunk.file_path = "a".repeat(MAX_FILE_PATH_LENGTH + 1);
        assert_eq!(
            prepare(&chunk).expect_err("path is too long").message,
            "invalid chunk input: file_path has an invalid length"
        );

        let mut chunk = base();
        chunk.language = Some("a".repeat(MAX_LANGUAGE_LENGTH + 1));
        assert_eq!(
            prepare(&chunk).expect_err("language is too long").message,
            "invalid chunk input: language has an invalid length"
        );

        let mut chunk = base();
        chunk.symbol = Some("a".repeat(MAX_SYMBOL_LENGTH + 1));
        assert_eq!(
            prepare(&chunk).expect_err("symbol is too long").message,
            "invalid chunk input: symbol has an invalid length"
        );
    }
}
