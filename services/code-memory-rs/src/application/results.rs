//! Application-layer result projections.
//!
//! Every use case returns one of these transport-independent contracts, mapped
//! from the domain result inside [`ApplicationService`](super::service). Each
//! transport projects the contract onto its own wire shape — REST renders it
//! through its handlers, and a future Tonic/Protobuf transport would map it
//! into generated messages — so neither persistence row types nor domain
//! service result types are part of any transport's public surface. The types
//! carry only `std`, `serde`, `chrono`, and `uuid` data, with no transport
//! dependency.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::indexing::{IndexFailure, IndexResult};
use crate::pg::{Project, Repository};
use crate::search::{SearchHit, SearchOutcome};

/// One dependency's contribution to the readiness report.
///
/// Each dependency populates a distinct subset of the optional fields:
///
/// * PostgreSQL (available or not) populates only `name` and `available`.
/// * The vector backend populates `collections` when available, or `kind` and
///   `message` when unavailable.
/// * The embedding provider populates `models_available` and `model_count`
///   when available, or `message` when unavailable.
#[derive(Debug, Clone, Default)]
pub struct DependencyCheck {
    pub name: String,
    pub available: bool,
    /// Vector backend, available: configured collections and their status.
    pub collections: Option<BTreeMap<String, String>>,
    /// Vector backend, unavailable: the error kind.
    pub kind: Option<String>,
    /// Vector backend or embedding provider, unavailable: the failure message.
    pub message: Option<String>,
    /// Embedding provider, available: whether models are reachable.
    pub models_available: Option<bool>,
    /// Embedding provider, available: the number of models.
    pub model_count: Option<usize>,
}

/// Readiness of the service's dependencies.
#[derive(Debug, Clone)]
pub struct ReadinessReport {
    pub ready: bool,
    pub checks: Vec<DependencyCheck>,
}

/// Application contract for one registry project.
///
/// Serialized shape matches the registry row exactly: every field is always
/// present, in declaration order, with UUID and RFC 3339 timestamp encoding.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectResult {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<Project> for ProjectResult {
    fn from(project: Project) -> Self {
        Self {
            id: project.id,
            slug: project.slug,
            display_name: project.display_name,
            description: project.description,
            created_at: project.created_at,
            updated_at: project.updated_at,
        }
    }
}

/// Application contract for one registry repository.
///
/// Serialized shape matches the registry row exactly: every field is always
/// present, in declaration order, with optional strings serialized as `null`.
#[derive(Debug, Clone, Serialize)]
pub struct RepositoryResult {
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

impl From<Repository> for RepositoryResult {
    fn from(repository: Repository) -> Self {
        Self {
            id: repository.id,
            project_id: repository.project_id,
            canonical_key: repository.canonical_key,
            remote_url: repository.remote_url,
            name: repository.name,
            description: repository.description,
            local_path: repository.local_path,
            created_at: repository.created_at,
            updated_at: repository.updated_at,
        }
    }
}

/// Application contract for one accounted indexing failure or skip.
#[derive(Debug, Clone, Serialize)]
pub struct IndexFailureResult {
    pub scope: &'static str,
    pub reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
}

impl From<IndexFailure> for IndexFailureResult {
    fn from(failure: IndexFailure) -> Self {
        Self {
            scope: failure.scope,
            reason: failure.reason,
            path: failure.path,
            record_id: failure.record_id,
            stage: failure.stage,
        }
    }
}

/// Application contract for one indexing run outcome, including every
/// accounted failure. Optional failure attributes are omitted from the
/// serialization when absent, exactly as the domain result serializes them.
#[derive(Debug, Clone, Serialize)]
pub struct IndexRunResult {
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
    pub failures: Vec<IndexFailureResult>,
    pub failures_total: usize,
    pub elapsed_ms: u128,
}

impl From<IndexResult> for IndexRunResult {
    fn from(result: IndexResult) -> Self {
        Self {
            project_id: result.project_id,
            repository_id: result.repository_id,
            repository_name: result.repository_name,
            branch: result.branch,
            commit_sha: result.commit_sha,
            run_id: result.run_id,
            run_status: result.run_status,
            files_discovered: result.files_discovered,
            files_indexed: result.files_indexed,
            files_skipped: result.files_skipped,
            chunks_persisted: result.chunks_persisted,
            vectors_synced: result.vectors_synced,
            truncated: result.truncated,
            skipped_reasons: result.skipped_reasons,
            failures: result.failures.into_iter().map(Into::into).collect(),
            failures_total: result.failures_total,
            elapsed_ms: result.elapsed_ms,
        }
    }
}

/// Application contract for one search hit, resolved through PostgreSQL.
#[derive(Debug, Clone, Serialize)]
pub struct SearchResultHit {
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

impl From<SearchHit> for SearchResultHit {
    fn from(hit: SearchHit) -> Self {
        Self {
            chunk_id: hit.chunk_id,
            repository_id: hit.repository_id,
            repository_name: hit.repository_name,
            branch: hit.branch,
            commit_sha: hit.commit_sha,
            file_path: hit.file_path,
            start_line: hit.start_line,
            end_line: hit.end_line,
            language: hit.language,
            score: hit.score,
            snippet: hit.snippet,
        }
    }
}

/// Application contract for one semantic search: the authoritative hits plus
/// the count of points the vector backend returned but PostgreSQL did not
/// confirm.
#[derive(Debug, Clone, Serialize)]
pub struct SearchResult {
    pub hits: Vec<SearchResultHit>,
    pub stale_dropped: usize,
}

impl From<SearchOutcome> for SearchResult {
    fn from(outcome: SearchOutcome) -> Self {
        Self {
            hits: outcome.hits.into_iter().map(Into::into).collect(),
            stale_dropped: outcome.stale_dropped,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn value(source: &impl serde::Serialize) -> Value {
        serde_json::to_value(source).expect("serialize")
    }

    fn timestamp() -> DateTime<Utc> {
        DateTime::from_timestamp(1_700_000_060, 0).expect("valid timestamp")
    }

    #[test]
    fn project_result_preserves_the_registry_row_wire_shape() {
        let now = timestamp();
        let populated = Project {
            id: Uuid::now_v7(),
            slug: "demo".to_string(),
            display_name: "Demo".to_string(),
            description: Some("A demo project".to_string()),
            created_at: now,
            updated_at: now,
        };
        let projected = ProjectResult::from(populated.clone());
        assert_eq!(value(&projected), value(&populated));
        assert_eq!(
            value(&projected),
            json!({
                "id": populated.id.to_string(),
                "slug": "demo",
                "display_name": "Demo",
                "description": "A demo project",
                "created_at": "2023-11-14T22:14:20Z",
                "updated_at": "2023-11-14T22:14:20Z"
            })
        );

        let without_description = Project {
            description: None,
            ..populated
        };
        let projected = ProjectResult::from(without_description.clone());
        assert_eq!(value(&projected), value(&without_description));
        assert_eq!(value(&projected)["description"], serde_json::Value::Null);
    }

    #[test]
    fn repository_result_preserves_the_registry_row_wire_shape() {
        let now = timestamp();
        let repository = Repository {
            id: Uuid::now_v7(),
            project_id: Uuid::now_v7(),
            canonical_key: "github.com/example/demo".to_string(),
            remote_url: Some("https://github.com/example/demo.git".to_string()),
            name: "demo".to_string(),
            description: None,
            local_path: Some("/work/demo".to_string()),
            created_at: now,
            updated_at: now,
        };
        let projected = RepositoryResult::from(repository.clone());
        assert_eq!(value(&projected), value(&repository));

        let without_optional = Repository {
            remote_url: None,
            local_path: None,
            ..repository
        };
        let projected = RepositoryResult::from(without_optional.clone());
        assert_eq!(value(&projected), value(&without_optional));
        assert_eq!(value(&projected)["remote_url"], serde_json::Value::Null);
    }

    #[test]
    fn index_run_result_preserves_the_domain_wire_shape() {
        let result = IndexResult {
            project_id: Uuid::now_v7().to_string(),
            repository_id: Uuid::now_v7().to_string(),
            repository_name: "demo".to_string(),
            branch: "main".to_string(),
            commit_sha: "0".repeat(40),
            run_id: Uuid::now_v7().to_string(),
            run_status: "completed".to_string(),
            files_discovered: 3,
            files_indexed: 2,
            files_skipped: 1,
            chunks_persisted: 10,
            vectors_synced: 10,
            truncated: false,
            skipped_reasons: BTreeMap::from([("no_indexable_content".to_string(), 1usize)]),
            failures: vec![
                IndexFailure {
                    scope: "file",
                    reason: "unreadable",
                    path: Some("src/main.rs".to_string()),
                    record_id: None,
                    stage: Some("discover".to_string()),
                },
                IndexFailure {
                    scope: "batch",
                    reason: "sync_failed",
                    path: None,
                    record_id: None,
                    stage: None,
                },
            ],
            failures_total: 2,
            elapsed_ms: 1234,
        };
        let projected = IndexRunResult::from(result.clone());
        assert_eq!(value(&projected), value(&result));
        // Optional failure attributes are omitted, not nulled.
        let serialized = value(&projected);
        let failures = serialized["failures"].as_array().expect("failures array");
        assert_eq!(failures[0]["path"], json!("src/main.rs"));
        assert_eq!(failures[0].get("record_id"), None);
        assert_eq!(failures[0]["stage"], json!("discover"));
        assert_eq!(failures[1].get("path"), None);
        assert_eq!(failures[1].get("stage"), None);
    }

    #[test]
    fn search_result_preserves_the_domain_wire_shape() {
        let outcome = SearchOutcome {
            hits: vec![
                SearchHit {
                    chunk_id: Uuid::now_v7().to_string(),
                    repository_id: Uuid::now_v7().to_string(),
                    repository_name: "demo".to_string(),
                    branch: "main".to_string(),
                    commit_sha: "0".repeat(40),
                    file_path: "src/main.rs".to_string(),
                    start_line: 1,
                    end_line: 10,
                    language: Some("Rust".to_string()),
                    score: 0.5,
                    snippet: "fn main() {}".to_string(),
                },
                SearchHit {
                    language: None,
                    ..outcome_hits_template()
                },
            ],
            stale_dropped: 1,
        };
        let projected = SearchResult::from(outcome.clone());
        assert_eq!(value(&projected), value(&outcome));
        let serialized = value(&projected);
        let hits = serialized["hits"].as_array().expect("hits array");
        assert_eq!(hits[0]["language"], json!("Rust"));
        assert_eq!(hits[1]["language"], Value::Null);
        assert_eq!(serialized["stale_dropped"], json!(1));
    }

    fn outcome_hits_template() -> SearchHit {
        SearchHit {
            chunk_id: Uuid::now_v7().to_string(),
            repository_id: Uuid::now_v7().to_string(),
            repository_name: "demo".to_string(),
            branch: "main".to_string(),
            commit_sha: "0".repeat(40),
            file_path: "src/lib.rs".to_string(),
            start_line: 1,
            end_line: 5,
            language: None,
            score: 0.25,
            snippet: "pub fn lib() {}".to_string(),
        }
    }
}
