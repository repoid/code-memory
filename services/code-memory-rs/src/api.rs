//! Rust Core HTTP surface.
//!
//! The handlers are a transport binding over the domain services built earlier:
//! registry, runs, chunks, the write path, the indexer and semantic search. Each
//! handler parses identifiers, calls one service, and returns its [`Serialize`]
//! result. Errors are [`crate::apperror::AppError`], which already renders the
//! structured `{"status","error_code","message"}` body, so no handler needs to
//! format an error itself.

use std::sync::Arc;

use axum::Json as AxumJson;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::apperror::AppError;
use crate::chunker::DEFAULT_CHUNK_LINES;
use crate::config::Settings;
use crate::contract::VectorStoreBackend;
use crate::discovery::DEFAULT_MAX_FILE_BYTES;
use crate::embedding::EmbeddingProvider;
use crate::indexing::{IndexingOptions, RepositoryIndexer};
use crate::registry::{ProjectRegistryService, RepositoryRegistryService};
use crate::search::SemanticSearchService;
use crate::sync::SyncService;
use sqlx::PgPool;

/// Shared application state behind every handler.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub backend: Arc<dyn VectorStoreBackend>,
    pub embeddings: Arc<dyn EmbeddingProvider>,
    pub settings: Settings,
    pub qualified: bool,
}

impl AppState {
    pub fn new(
        pool: PgPool,
        backend: Arc<dyn VectorStoreBackend>,
        embeddings: Arc<dyn EmbeddingProvider>,
        settings: Settings,
    ) -> Self {
        Self {
            pool,
            backend,
            embeddings,
            settings,
            qualified: true,
        }
    }

    /// Write path bound to this state's backend and embeddings.
    fn sync(&self) -> SyncService {
        SyncService::new(self.backend.clone(), self.embeddings.clone())
    }
}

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

pub async fn health_live() -> Response {
    (StatusCode::OK, AxumJson(json!({"status": "ok"}))).into_response()
}

pub async fn health_ready(State(state): State<Arc<AppState>>) -> Response {
    let mut checks: Vec<Value> = Vec::new();
    let mut ready = state.qualified;

    let schema = state.pool.acquire().await;
    match schema {
        Ok(_) => checks.push(json!({"name": "postgres", "status": "ok"})),
        Err(_) => {
            ready = false;
            checks.push(json!({"name": "postgres", "status": "unavailable"}));
        }
    }

    match state.backend.health().await {
        Ok(report) => checks.push(
            json!({"name": state.backend.name(), "status": "ok", "collections": report.collections}),
        ),
        Err(error) => {
            ready = false;
            checks.push(json!({
                "name": state.backend.name(),
                "status": "unavailable",
                "kind": error.kind(),
                "message": error.to_string(),
            }));
        }
    }

    match state.embeddings.check().await {
        Ok(check) => checks.push(json!({
            "name": "embeddings",
            "status": "ok",
            "models_available": check.models_available,
            "model_count": check.model_count,
        })),
        Err(error) => {
            ready = false;
            checks.push(json!({"name": "embeddings", "status": "unavailable", "message": error.to_string()}));
        }
    }

    let status = if ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        AxumJson(json!({
            "status": if ready { "ok" } else { "unavailable" },
            "ready": ready,
            "checks": checks,
        })),
    )
        .into_response()
}

pub async fn project_create(
    State(state): State<Arc<AppState>>,
    AxumJson(body): AxumJson<ProjectCreate>,
) -> Result<Response, AppError> {
    let service = ProjectRegistryService::new(&state.pool);
    let project = service
        .create_project(&body.slug, &body.display_name, body.description.as_deref())
        .await?;
    Ok((
        StatusCode::CREATED,
        AxumJson(json!({"status": "ok", "project": project})),
    )
        .into_response())
}

pub async fn project_list(State(state): State<Arc<AppState>>) -> Result<Response, AppError> {
    let projects = ProjectRegistryService::new(&state.pool)
        .list_projects()
        .await?;
    Ok((
        StatusCode::OK,
        AxumJson(json!({"status": "ok", "projects": projects})),
    )
        .into_response())
}

pub async fn project_get(
    State(state): State<Arc<AppState>>,
    Path(project_id): Path<String>,
) -> Result<Response, AppError> {
    let project = ProjectRegistryService::new(&state.pool)
        .get_project(parse_uuid(&project_id)?)
        .await?;
    Ok((
        StatusCode::OK,
        AxumJson(json!({"status": "ok", "project": project})),
    )
        .into_response())
}

pub async fn repository_register(
    State(state): State<Arc<AppState>>,
    Path(project_id): Path<String>,
    AxumJson(body): AxumJson<RepositoryRegister>,
) -> Result<Response, AppError> {
    let service = RepositoryRegistryService::new(&state.pool, &state.settings.workspace_root);
    let repository = service
        .register_repository(
            parse_uuid(&project_id)?,
            Some(&body.remote_url),
            body.name.as_deref(),
            body.description.as_deref(),
            body.local_path.as_deref(),
        )
        .await?;
    Ok((
        StatusCode::CREATED,
        AxumJson(json!({"status": "ok", "repository": repository})),
    )
        .into_response())
}

pub async fn repository_list(
    State(state): State<Arc<AppState>>,
    Path(project_id): Path<String>,
) -> Result<Response, AppError> {
    let repositories = RepositoryRegistryService::new(&state.pool, &state.settings.workspace_root)
        .list_repositories(parse_uuid(&project_id)?)
        .await?;
    Ok((
        StatusCode::OK,
        AxumJson(json!({"status": "ok", "repositories": repositories})),
    )
        .into_response())
}

pub async fn repository_get(
    State(state): State<Arc<AppState>>,
    Path((project_id, repository_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let repository = RepositoryRegistryService::new(&state.pool, &state.settings.workspace_root)
        .get_repository(parse_uuid(&project_id)?, parse_uuid(&repository_id)?)
        .await?;
    Ok((
        StatusCode::OK,
        AxumJson(json!({"status": "ok", "repository": repository})),
    )
        .into_response())
}

pub async fn repository_index(
    State(state): State<Arc<AppState>>,
    Path((project_id, repository_id)): Path<(String, String)>,
    AxumJson(body): AxumJson<RepositoryIndexRequest>,
) -> Result<Response, AppError> {
    let options = IndexingOptions {
        collection: state.settings.qdrant_code_collection.clone(),
        workspace_root: state.settings.workspace_root.clone(),
        chunk_lines: DEFAULT_CHUNK_LINES,
        max_file_bytes: DEFAULT_MAX_FILE_BYTES,
        batch_size: state.settings.indexing_batch_size.max(1) as usize,
        workers: state.settings.indexing_workers.max(1) as usize,
    };
    let indexer = RepositoryIndexer::new(&state.pool, Arc::new(state.sync()), options);
    let result = indexer
        .index(
            parse_uuid(&project_id)?,
            parse_uuid(&repository_id)?,
            body.branch.as_deref(),
        )
        .await?;
    Ok((
        StatusCode::OK,
        AxumJson(json!({"status": "ok", "index": result})),
    )
        .into_response())
}

pub async fn code_search(
    State(state): State<Arc<AppState>>,
    Path(project_id): Path<String>,
    AxumJson(body): AxumJson<SearchRequest>,
) -> Result<Response, AppError> {
    let service = SemanticSearchService::new(
        state.pool.clone(),
        state.backend.clone(),
        state.embeddings.clone(),
        state.settings.qdrant_code_collection.clone(),
    );
    let outcome = service
        .search(
            parse_uuid(&project_id)?,
            &body.query,
            body.repository_id.as_deref().map(parse_uuid).transpose()?,
            body.branch.as_deref(),
            body.limit.unwrap_or(crate::search::DEFAULT_SEARCH_LIMIT),
        )
        .await?;
    Ok((
        StatusCode::OK,
        AxumJson(json!({"status": "ok", "search": outcome})),
    )
        .into_response())
}

fn parse_uuid(value: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(value).map_err(|_| AppError::tool_input("identifier must be a UUID"))
}
