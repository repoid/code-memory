//! Read intents accepted by the [`ApplicationService`](super::service::ApplicationService).
//!
//! Reads with a single identifier (project or repository lookup and listing)
//! take plain [`Uuid`] parameters directly; only the search intent carries
//! enough structure to warrant a type. As with commands, no transport type
//! crosses into the application layer.

use uuid::Uuid;

/// Semantic search inside one project scope.
#[derive(Debug, Clone)]
pub struct SearchCode {
    pub project_id: Uuid,
    pub query: String,
    pub repository_id: Option<Uuid>,
    pub branch: Option<String>,
    /// Result limit; `None` applies the application default.
    pub limit: Option<i64>,
}
