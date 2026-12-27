//! REST request bodies.
//!
//! Wire shapes only: handlers convert these into application commands and
//! queries, so no serde DTO crosses into the application layer.

use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct ProjectCreate {
    pub slug: String,
    pub display_name: String,
    pub description: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RepositoryRegister {
    pub remote_url: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub local_path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RepositoryIndexRequest {
    pub branch: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SearchRequest {
    pub query: String,
    pub repository_id: Option<String>,
    pub branch: Option<String>,
    pub limit: Option<i64>,
}
