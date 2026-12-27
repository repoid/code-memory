//! Write intents accepted by the [`ApplicationService`](super::service::ApplicationService).
//!
//! Commands are the application layer's own types: transports convert their
//! wire bodies into these, and no transport type (no Axum extractor, HTTP
//! status, or serde DTO) crosses into the application layer.

use uuid::Uuid;

/// Create a project.
#[derive(Debug, Clone)]
pub struct CreateProject {
    pub slug: String,
    pub display_name: String,
    pub description: Option<String>,
}

/// Register a repository under a project.
#[derive(Debug, Clone)]
pub struct RegisterRepository {
    pub project_id: Uuid,
    pub remote_url: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub local_path: Option<String>,
}

/// Index one repository checkout on a branch.
#[derive(Debug, Clone)]
pub struct IndexRepository {
    pub project_id: Uuid,
    pub repository_id: Uuid,
    pub branch: Option<String>,
}
