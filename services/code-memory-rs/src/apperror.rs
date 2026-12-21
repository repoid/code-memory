//! Unified application error type for the worker API.
//!
//! Mirrors the structured, secret-free error contract the Python MCP layer
//! exposes (`mcp_server._error` / `_error_code`): every error carries a stable
//! `code` and a category-safe `message`, and the HTTP layer maps the category to
//! a status. Codes reproduce the Python names exactly — an explicit `code`
//! attribute when the class declares one, otherwise the snake_case of the class
//! name — so a caller observes the same vocabulary over HTTP as over MCP.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// Failure category, mapped to an HTTP status at the API boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    /// The referenced entity does not exist in the caller's scope.
    NotFound,
    /// A uniqueness or state conflict rejected the operation.
    Conflict,
    /// The submitted input violated a field-level limit or format.
    InvalidInput,
    /// A dependency is unavailable or the schema gate failed closed.
    Unavailable,
    /// An unexpected internal failure.
    Internal,
}

impl Category {
    pub fn http_status(&self) -> StatusCode {
        match self {
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Conflict => StatusCode::CONFLICT,
            Self::InvalidInput => StatusCode::UNPROCESSABLE_ENTITY,
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

/// A structured, secret-free application error.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct AppError {
    /// Stable machine-readable code, matching the Python `error_code`.
    pub code: &'static str,
    /// Category-safe message; never carries credentials or driver text.
    pub message: String,
    /// Failure category used to choose the HTTP status.
    pub category: Category,
}

impl AppError {
    fn new(code: &'static str, message: impl Into<String>, category: Category) -> Self {
        Self {
            code,
            message: message.into(),
            category,
        }
    }

    // --- Registry errors (registry/errors.py) ---

    pub fn project_not_found(id: &str) -> Self {
        Self::new(
            "project_not_found_error",
            format!("unknown project: {id}"),
            Category::NotFound,
        )
    }

    pub fn repository_not_found(id: &str) -> Self {
        Self::new(
            "repository_not_found_error",
            format!("unknown repository: {id}"),
            Category::NotFound,
        )
    }

    pub fn branch_not_found(id: &str) -> Self {
        Self::new(
            "branch_not_found_error",
            format!("unknown branch: {id}"),
            Category::NotFound,
        )
    }

    pub fn invalid_canonical_key(reason: &str) -> Self {
        Self::new(
            "invalid_canonical_key_error",
            reason,
            Category::InvalidInput,
        )
    }

    pub fn invalid_local_path(reason: &str) -> Self {
        Self::new("invalid_local_path_error", reason, Category::InvalidInput)
    }

    pub fn invalid_registry_input(reason: &str) -> Self {
        Self::new(
            "invalid_registry_input_error",
            reason,
            Category::InvalidInput,
        )
    }

    pub fn local_only_registration() -> Self {
        Self::new(
            "local_only_registration_error",
            "local-only repository registration is not approved (OQ-9 pending); a remote_url is required",
            Category::InvalidInput,
        )
    }

    pub fn repository_identity_conflict(canonical_key: &str) -> Self {
        Self::new(
            "repository_identity_conflict",
            format!("canonical identity already registered: {canonical_key}"),
            Category::Conflict,
        )
    }

    pub fn project_slug_conflict(slug: &str) -> Self {
        Self::new(
            "project_slug_conflict_error",
            format!("project slug already registered: {slug}"),
            Category::Conflict,
        )
    }

    pub fn branch_already_exists(branch_name: &str) -> Self {
        Self::new(
            "branch_already_exists_error",
            format!("branch already exists: {branch_name}"),
            Category::Conflict,
        )
    }

    pub fn branch_default_conflict() -> Self {
        Self::new(
            "branch_default_conflict_error",
            "repository already has a default branch",
            Category::Conflict,
        )
    }

    pub fn registry_error(message: impl Into<String>) -> Self {
        Self::new("registry_error", message, Category::Internal)
    }

    // --- Indexing errors (indexing/errors.py) ---

    pub fn indexing_error(message: impl Into<String>) -> Self {
        Self::new("indexing_error", message, Category::Internal)
    }

    pub fn local_path_unavailable(reason: &str, local_path: Option<&str>) -> Self {
        let detail = match local_path {
            Some(path) => format!(" ({path})"),
            None => String::new(),
        };
        Self::new(
            "local_path_unavailable_error",
            format!("repository local checkout unavailable: {reason}{detail}"),
            Category::Unavailable,
        )
    }

    pub fn git_repository_error(reason: &str) -> Self {
        Self::new(
            "git_repository_error",
            format!("git metadata unavailable: {reason}"),
            Category::Unavailable,
        )
    }

    pub fn unsupported_branch(reason: &str) -> Self {
        Self::new(
            "unsupported_branch_error",
            format!("branch not indexable: {reason}"),
            Category::InvalidInput,
        )
    }

    pub fn branch_mismatch(requested: &str, current: &str) -> Self {
        Self::new(
            "branch_mismatch",
            format!("requested branch does not match checkout: {requested} != {current}"),
            Category::Conflict,
        )
    }

    pub fn invalid_run_input(reason: &str) -> Self {
        Self::new("invalid_run_input_error", reason, Category::InvalidInput)
    }

    pub fn run_not_found(id: &str) -> Self {
        Self::new(
            "run_not_found_error",
            format!("unknown indexing run: {id}"),
            Category::NotFound,
        )
    }

    pub fn active_run_exists(repository_id: &str, branch_id: &str) -> Self {
        Self::new(
            "active_run_exists",
            format!(
                "an active run already exists for repository {repository_id} branch {branch_id}"
            ),
            Category::Conflict,
        )
    }

    pub fn invalid_run_transition(current: &str, target: &str) -> Self {
        Self::new(
            "invalid_run_transition_error",
            format!("invalid run transition: {current} -> {target}"),
            Category::Conflict,
        )
    }

    pub fn run_not_active(id: &str, status: &str) -> Self {
        Self::new(
            "run_not_active_error",
            format!("indexing run {id} is not active: {status}"),
            Category::Conflict,
        )
    }

    pub fn chunk_not_found(id: &str) -> Self {
        Self::new(
            "chunk_not_found_error",
            format!("unknown code chunk: {id}"),
            Category::NotFound,
        )
    }

    pub fn invalid_chunk_input(reason: &str) -> Self {
        Self::new("invalid_chunk_input_error", reason, Category::InvalidInput)
    }

    pub fn chunk_conflict(reason: &str) -> Self {
        Self::new(
            "chunk_conflict",
            format!("chunk insert conflicted: {reason}"),
            Category::Conflict,
        )
    }

    // --- Retrieval errors (retrieval/errors.py) ---

    pub fn invalid_search_query(reason: &str) -> Self {
        Self::new(
            "invalid_search_query_error",
            format!("invalid search query: {reason}"),
            Category::InvalidInput,
        )
    }

    pub fn invalid_search_limit(reason: &str) -> Self {
        Self::new(
            "invalid_search_limit_error",
            format!("invalid search limit: {reason}"),
            Category::InvalidInput,
        )
    }

    pub fn search_scope(reason: &str) -> Self {
        Self::new(
            "search_scope_error",
            format!("search scope unavailable: {reason}"),
            Category::NotFound,
        )
    }

    pub fn vector_query(reason: &str) -> Self {
        Self::new(
            "vector_query_error",
            format!("vector query failed: {reason}"),
            Category::Unavailable,
        )
    }

    // --- Boundary errors (mcp_server.py, database/schema.py, embeddings) ---

    pub fn schema_incompatible(message: impl Into<String>) -> Self {
        Self::new("schema_incompatible_error", message, Category::Unavailable)
    }

    pub fn embedding(message: impl Into<String>) -> Self {
        Self::new("embedding_error", message, Category::Unavailable)
    }

    pub fn application_not_ready() -> Self {
        Self::new(
            "application_not_ready_error",
            "the service has no started dependency clients to serve this request",
            Category::Unavailable,
        )
    }

    pub fn tool_input(reason: &str) -> Self {
        Self::new("tool_input_error", reason, Category::InvalidInput)
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.category.http_status();
        let body = json!({
            "status": "error",
            "error_code": self.code,
            "message": self.message,
        });
        (status, axum::Json(body)).into_response()
    }
}

/// Convert a vector-store error into the application error vocabulary.
impl From<crate::errors::VectorStoreError> for AppError {
    fn from(error: crate::errors::VectorStoreError) -> Self {
        AppError::new(
            "vector_store_error",
            error.to_string(),
            Category::Unavailable,
        )
    }
}
