//! Semantic search over indexed code (`retrieval/search.py`, uuid-qdrant-contract.md §4).
//!
//! Search runs against the shared `code_chunks` collection with mandatory scope
//! payload filters, then resolves every returned UUID through PostgreSQL, which is
//! the tie-breaker: a point whose row is missing or belongs to another project is
//! dropped rather than served. The vector store supplies ranking and scoping;
//! PostgreSQL supplies the authoritative snippet.
//!
//! `project_id` is mandatory and never inferred: every backend filter carries it,
//! and the PostgreSQL resolution repeats the project check, so a point that leaked
//! across projects is indistinguishable from a missing row.

use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::apperror::AppError;
use crate::contract::{Filter, FilterCondition, VectorStoreBackend};
use crate::embedding::EmbeddingProvider;
use crate::registry::{
    BranchRegistryService, ProjectRegistryService, RepositoryRegistryService, map_sqlx,
};

/// Mirrors `DEFAULT_SEARCH_LIMIT` in `retrieval/search.py`.
pub const DEFAULT_SEARCH_LIMIT: i64 = 10;
/// Mirrors `MAX_SEARCH_LIMIT` in `retrieval/search.py`.
pub const MAX_SEARCH_LIMIT: i64 = 50;
/// Mirrors `MAX_QUERY_LENGTH` in `retrieval/search.py`.
pub const MAX_QUERY_LENGTH: usize = 2000;
/// Mirrors `MAX_SNIPPET_CHARS` in `retrieval/search.py`.
pub const MAX_SNIPPET_CHARS: usize = 2000;

/// Mirrors `TRUNCATED_SUFFIX` in `retrieval/search.py`.
pub const TRUNCATED_SUFFIX: &str = "\n... [truncated]";

/// One authoritative result, resolved through PostgreSQL.
#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub chunk_id: String,
    pub repository_id: String,
    pub repository_name: String,
    pub branch: String,
    pub commit_sha: String,
    pub file_path: String,
    pub start_line: i32,
    pub end_line: i32,
    pub language: Option<String>,
    pub score: f64,
    pub snippet: String,
}

/// Search result plus the count of points PostgreSQL did not confirm.
#[derive(Debug, Clone, Serialize)]
pub struct SearchOutcome {
    pub hits: Vec<SearchHit>,
    pub stale_dropped: usize,
}

/// One joined row from the authoritative resolution query.
#[derive(sqlx::FromRow)]
struct ResolvedChunk {
    id: Uuid,
    repository_id: Uuid,
    commit_sha: String,
    file_path: String,
    start_line: i32,
    end_line: i32,
    language: Option<String>,
    content: String,
    repository_name: String,
    branch_name: String,
}

/// Embed a query, filter the shared collection, resolve through PostgreSQL.
///
/// The application layer depends only on [`VectorStoreBackend`]; no provider type
/// crosses this boundary.
#[derive(Clone)]
pub struct SemanticSearchService {
    pool: PgPool,
    backend: Arc<dyn VectorStoreBackend>,
    embeddings: Arc<dyn EmbeddingProvider>,
    collection: String,
}

impl SemanticSearchService {
    pub fn new(
        pool: PgPool,
        backend: Arc<dyn VectorStoreBackend>,
        embeddings: Arc<dyn EmbeddingProvider>,
        collection: impl Into<String>,
    ) -> Self {
        Self {
            pool,
            backend,
            embeddings,
            collection: collection.into(),
        }
    }

    /// Run one search inside a project scope.
    pub async fn search(
        &self,
        project_id: Uuid,
        query: &str,
        repository_id: Option<Uuid>,
        branch: Option<&str>,
        limit: i64,
    ) -> Result<SearchOutcome, AppError> {
        validate_query(query)?;
        validate_limit(limit)?;

        ProjectRegistryService::new(&self.pool)
            .get_project(project_id)
            .await?;
        if let Some(repository_id) = repository_id {
            RepositoryRegistryService::new(&self.pool, "")
                .get_repository(project_id, repository_id)
                .await?;
        }
        let branch_ids = resolve_branch_ids(&self.pool, project_id, repository_id, branch).await?;

        let vector = self.query_vector(query).await?;
        let points = self
            .query_points(&vector, project_id, repository_id, &branch_ids, limit)
            .await?;
        let outcome = self
            .resolve(points, project_id, repository_id, &branch_ids)
            .await?;
        Ok(outcome)
    }

    async fn query_vector(&self, query: &str) -> Result<Vec<f64>, AppError> {
        let result = self.embeddings.embed(&[query.trim().to_string()]).await?;
        let mut vectors = result.vectors.into_iter();
        vectors
            .next()
            .ok_or_else(|| AppError::embedding("embedding returned no vector for the query"))
    }

    async fn query_points(
        &self,
        vector: &[f64],
        project_id: Uuid,
        repository_id: Option<Uuid>,
        branch_ids: &[Uuid],
        limit: i64,
    ) -> Result<Vec<crate::contract::SearchHit>, AppError> {
        let filter = build_filter(project_id, repository_id, branch_ids)?;
        self.backend
            .search(&self.collection, vector, &filter, limit as usize, false)
            .await
            .map_err(|_| AppError::vector_query("query rejected"))
    }

    /// Resolve every point through PostgreSQL, rechecking the full scope.
    ///
    /// PostgreSQL is the tie-breaker: a point whose row is missing, belongs to
    /// another project, to another repository, or to a branch outside the
    /// requested scope is dropped rather than served, so a stale or out-of-scope
    /// vector can never become a hit. Ranking order is preserved.
    async fn resolve(
        &self,
        points: Vec<crate::contract::SearchHit>,
        project_id: Uuid,
        repository_id: Option<Uuid>,
        branch_ids: &[Uuid],
    ) -> Result<SearchOutcome, AppError> {
        if points.is_empty() {
            return Ok(SearchOutcome {
                hits: Vec::new(),
                stale_dropped: 0,
            });
        }
        let ordered: Vec<Uuid> = points.iter().map(|point| point.id).collect();
        let scores: std::collections::HashMap<Uuid, f64> =
            points.iter().map(|point| (point.id, point.score)).collect();

        let mut statement = String::from(
            "SELECT c.id, c.repository_id, c.commit_sha, c.file_path, c.start_line, c.end_line, \
             c.language, c.content, r.name AS repository_name, b.branch_name AS branch_name \
             FROM code_chunks c \
             JOIN repositories r ON r.id = c.repository_id \
             JOIN repository_branches b ON b.repository_id = c.repository_id \
              AND b.id = c.branch_id \
             WHERE c.id = ANY($1) AND r.project_id = $2",
        );
        let mut next = 3;
        if repository_id.is_some() {
            statement.push_str(&format!(" AND c.repository_id = ${next}"));
            next += 1;
        }
        if !branch_ids.is_empty() {
            statement.push_str(&format!(" AND c.branch_id = ANY(${next})"));
        }

        let mut query = sqlx::query_as::<_, ResolvedChunk>(&statement)
            .bind(ordered.as_slice())
            .bind(project_id);
        if let Some(repository_id) = repository_id {
            query = query.bind(repository_id);
        }
        if !branch_ids.is_empty() {
            query = query.bind(branch_ids);
        }

        let rows = map_sqlx("search resolution", query.fetch_all(&self.pool).await)?;
        let by_id: std::collections::HashMap<Uuid, ResolvedChunk> =
            rows.into_iter().map(|row| (row.id, row)).collect();

        let mut hits = Vec::new();
        for chunk_id in &ordered {
            let Some(resolved) = by_id.get(chunk_id) else {
                continue;
            };
            hits.push(SearchHit {
                chunk_id: resolved.id.to_string(),
                repository_id: resolved.repository_id.to_string(),
                repository_name: resolved.repository_name.clone(),
                branch: resolved.branch_name.clone(),
                commit_sha: resolved.commit_sha.clone(),
                file_path: resolved.file_path.clone(),
                start_line: resolved.start_line,
                end_line: resolved.end_line,
                language: resolved.language.clone(),
                score: scores.get(chunk_id).copied().unwrap_or(0.0),
                snippet: snippet(&resolved.content),
            });
        }
        let stale_dropped = ordered.len() - hits.len();
        Ok(SearchOutcome {
            hits,
            stale_dropped,
        })
    }
}

/// Resolve a branch name to the branch ids that may satisfy the query.
///
/// Without a repository the same branch name may exist on several repositories of
/// the project, so every match is returned; with one, the branch must exist there.
pub async fn resolve_branch_ids(
    pool: &PgPool,
    project_id: Uuid,
    repository_id: Option<Uuid>,
    branch: Option<&str>,
) -> Result<Vec<Uuid>, AppError> {
    let Some(branch) = branch else {
        return Ok(Vec::new());
    };
    if let Some(repository_id) = repository_id {
        let branches = BranchRegistryService::new(pool)
            .list_branches(project_id, repository_id)
            .await?;
        for existing in branches {
            if existing.branch_name == branch {
                return Ok(vec![existing.id]);
            }
        }
        return Err(AppError::search_scope(&format!(
            "unknown branch in repository: {branch}"
        )));
    }

    let ids = map_sqlx(
        "branch resolution",
        sqlx::query_scalar::<_, Uuid>(
            "SELECT b.id FROM repository_branches b \
             JOIN repositories r ON r.id = b.repository_id \
             WHERE r.project_id = $1 AND b.branch_name = $2 \
             ORDER BY b.id",
        )
        .bind(project_id)
        .bind(branch)
        .fetch_all(pool)
        .await,
    )?;
    if ids.is_empty() {
        return Err(AppError::search_scope(&format!(
            "unknown branch in project: {branch}"
        )));
    }
    Ok(ids)
}

/// Build the mandatory scope filter for one query.
pub fn build_filter(
    project_id: Uuid,
    repository_id: Option<Uuid>,
    branch_ids: &[Uuid],
) -> Result<Filter, AppError> {
    let mut must = vec![FilterCondition::exact(
        "project_id",
        Value::String(project_id.to_string()),
    )?];
    if let Some(repository_id) = repository_id {
        must.push(FilterCondition::exact(
            "repository_id",
            Value::String(repository_id.to_string()),
        )?);
    }
    if !branch_ids.is_empty() {
        must.push(FilterCondition::any_of(
            "branch_id",
            branch_ids
                .iter()
                .map(|branch_id| Value::String(branch_id.to_string()))
                .collect(),
        )?);
    }
    Ok(Filter { must })
}

fn validate_query(query: &str) -> Result<(), AppError> {
    if query.trim().is_empty() {
        return Err(AppError::invalid_search_query(
            "query must be a non-empty string",
        ));
    }
    if query.chars().count() > MAX_QUERY_LENGTH {
        return Err(AppError::invalid_search_query("query is too long"));
    }
    Ok(())
}

fn validate_limit(limit: i64) -> Result<(), AppError> {
    if !(1..=MAX_SEARCH_LIMIT).contains(&limit) {
        return Err(AppError::invalid_search_limit(&format!(
            "limit must be between 1 and {MAX_SEARCH_LIMIT}"
        )));
    }
    Ok(())
}

fn snippet(content: &str) -> String {
    if content.chars().count() <= MAX_SNIPPET_CHARS {
        return content.to_string();
    }
    let mut truncated: String = content.chars().take(MAX_SNIPPET_CHARS).collect();
    truncated.push_str(TRUNCATED_SUFFIX);
    truncated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_query_is_rejected() {
        let error = validate_query("   ").unwrap_err();
        assert_eq!(error.code, "invalid_search_query_error");
        assert!(error.message.contains("non-empty string"));
    }

    #[test]
    fn an_oversized_query_is_rejected() {
        let query = "a".repeat(MAX_QUERY_LENGTH + 1);
        let error = validate_query(&query).unwrap_err();
        assert!(error.message.contains("too long"));
    }

    #[test]
    fn a_query_at_the_limit_is_accepted() {
        validate_query(&"a".repeat(MAX_QUERY_LENGTH)).unwrap();
    }

    #[test]
    fn an_out_of_range_limit_is_rejected() {
        assert_eq!(
            validate_limit(0).unwrap_err().code,
            "invalid_search_limit_error"
        );
        assert_eq!(
            validate_limit(MAX_SEARCH_LIMIT + 1).unwrap_err().code,
            "invalid_search_limit_error"
        );
        validate_limit(DEFAULT_SEARCH_LIMIT).unwrap();
        validate_limit(MAX_SEARCH_LIMIT).unwrap();
    }

    #[test]
    fn a_long_content_is_truncated_with_the_contract_suffix() {
        let content = "x".repeat(MAX_SNIPPET_CHARS + 10);
        let result = snippet(&content);
        assert_eq!(
            result.chars().count(),
            MAX_SNIPPET_CHARS + TRUNCATED_SUFFIX.chars().count()
        );
        assert!(result.ends_with(TRUNCATED_SUFFIX));
    }

    #[test]
    fn a_short_content_is_not_truncated() {
        assert_eq!(snippet("hello"), "hello");
    }

    #[test]
    fn the_scope_filter_always_carries_the_project() {
        let project_id = Uuid::now_v7();
        let filter = build_filter(project_id, None, &[]).unwrap();
        assert_eq!(filter.must.len(), 1);
        assert_eq!(filter.must[0].key, "project_id");
        assert_eq!(
            filter.must[0].value,
            Some(Value::String(project_id.to_string()))
        );
    }

    #[test]
    fn repository_and_branch_narrowings_are_appended() {
        let project_id = Uuid::now_v7();
        let repository_id = Uuid::now_v7();
        let branch_id = Uuid::now_v7();
        let filter = build_filter(project_id, Some(repository_id), &[branch_id]).unwrap();
        assert_eq!(filter.must.len(), 3);
        assert_eq!(filter.must[1].key, "repository_id");
        assert_eq!(filter.must[2].key, "branch_id");
        assert_eq!(filter.must[2].values.len(), 1);
    }
}
