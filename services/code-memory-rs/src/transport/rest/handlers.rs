//! Thin REST handlers: parse, delegate to the application service, render.
//!
//! No handler constructs a domain service or applies business rules; each one
//! converts wire input into application types, calls one
//! [`ApplicationService`] use case, and renders the result. Identifier parsing
//! and the readiness projection are the only transport-local logic, and both
//! preserve the pre-extraction wire behavior exactly.

use std::sync::Arc;

use axum::Json as AxumJson;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::application::commands::{CreateProject, IndexRepository, RegisterRepository};
use crate::application::errors::AppError;
use crate::application::queries::SearchCode;
use crate::application::results::DependencyCheck;
use crate::application::service::ApplicationService;
use crate::transport::rest::dto::{
    ProjectCreate, RepositoryIndexRequest, RepositoryRegister, SearchRequest,
};

pub async fn health_live() -> Response {
    (StatusCode::OK, AxumJson(json!({"status": "ok"}))).into_response()
}

pub async fn health_ready(State(state): State<Arc<ApplicationService>>) -> Response {
    let report = state.readiness().await;
    let checks: Vec<Value> = report.checks.iter().map(check_json).collect();
    let status = if report.ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        AxumJson(json!({
            "status": if report.ready { "ok" } else { "unavailable" },
            "ready": report.ready,
            "checks": checks,
        })),
    )
        .into_response()
}

pub async fn project_create(
    State(state): State<Arc<ApplicationService>>,
    AxumJson(body): AxumJson<ProjectCreate>,
) -> Result<Response, AppError> {
    let project = state
        .create_project(CreateProject {
            slug: body.slug,
            display_name: body.display_name,
            description: body.description,
        })
        .await?;
    Ok((
        StatusCode::CREATED,
        AxumJson(json!({"status": "ok", "project": project})),
    )
        .into_response())
}

pub async fn project_list(
    State(state): State<Arc<ApplicationService>>,
) -> Result<Response, AppError> {
    let projects = state.list_projects().await?;
    Ok((
        StatusCode::OK,
        AxumJson(json!({"status": "ok", "projects": projects})),
    )
        .into_response())
}

pub async fn project_get(
    State(state): State<Arc<ApplicationService>>,
    Path(project_id): Path<String>,
) -> Result<Response, AppError> {
    let project = state.get_project(parse_uuid(&project_id)?).await?;
    Ok((
        StatusCode::OK,
        AxumJson(json!({"status": "ok", "project": project})),
    )
        .into_response())
}

pub async fn repository_register(
    State(state): State<Arc<ApplicationService>>,
    Path(project_id): Path<String>,
    AxumJson(body): AxumJson<RepositoryRegister>,
) -> Result<Response, AppError> {
    let repository = state
        .register_repository(RegisterRepository {
            project_id: parse_uuid(&project_id)?,
            remote_url: body.remote_url,
            name: body.name,
            description: body.description,
            local_path: body.local_path,
        })
        .await?;
    Ok((
        StatusCode::CREATED,
        AxumJson(json!({"status": "ok", "repository": repository})),
    )
        .into_response())
}

pub async fn repository_list(
    State(state): State<Arc<ApplicationService>>,
    Path(project_id): Path<String>,
) -> Result<Response, AppError> {
    let repositories = state.list_repositories(parse_uuid(&project_id)?).await?;
    Ok((
        StatusCode::OK,
        AxumJson(json!({"status": "ok", "repositories": repositories})),
    )
        .into_response())
}

pub async fn repository_get(
    State(state): State<Arc<ApplicationService>>,
    Path((project_id, repository_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let repository = state
        .get_repository(parse_uuid(&project_id)?, parse_uuid(&repository_id)?)
        .await?;
    Ok((
        StatusCode::OK,
        AxumJson(json!({"status": "ok", "repository": repository})),
    )
        .into_response())
}

pub async fn repository_index(
    State(state): State<Arc<ApplicationService>>,
    Path((project_id, repository_id)): Path<(String, String)>,
    AxumJson(body): AxumJson<RepositoryIndexRequest>,
) -> Result<Response, AppError> {
    let result = state
        .index_repository(IndexRepository {
            project_id: parse_uuid(&project_id)?,
            repository_id: parse_uuid(&repository_id)?,
            branch: body.branch,
        })
        .await?;
    Ok((
        StatusCode::OK,
        AxumJson(json!({"status": "ok", "index": result})),
    )
        .into_response())
}

pub async fn code_search(
    State(state): State<Arc<ApplicationService>>,
    Path(project_id): Path<String>,
    AxumJson(body): AxumJson<SearchRequest>,
) -> Result<Response, AppError> {
    let outcome = state
        .search_code(SearchCode {
            project_id: parse_uuid(&project_id)?,
            query: body.query,
            repository_id: body.repository_id.as_deref().map(parse_uuid).transpose()?,
            branch: body.branch,
            limit: body.limit,
        })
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

/// Project one dependency check onto the REST wire shape.
///
/// The result is built through a `serde_json::Map`, which is a `BTreeMap`
/// without the `preserve_order` feature, so keys serialize sorted — the same
/// wire shape the pre-extraction `json!` literals produced.
fn check_json(check: &DependencyCheck) -> Value {
    let mut value = Map::new();
    value.insert("name".to_string(), json!(check.name.clone()));
    value.insert(
        "status".to_string(),
        json!(if check.available { "ok" } else { "unavailable" }),
    );
    if let Some(collections) = &check.collections {
        value.insert("collections".to_string(), json!(collections.clone()));
    }
    if let Some(kind) = &check.kind {
        value.insert("kind".to_string(), json!(kind.clone()));
    }
    if let Some(message) = &check.message {
        value.insert("message".to_string(), json!(message.clone()));
    }
    if let Some(models_available) = check.models_available {
        value.insert("models_available".to_string(), json!(models_available));
    }
    if let Some(model_count) = check.model_count {
        value.insert("model_count".to_string(), json!(model_count));
    }
    Value::Object(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn dependency_checks_project_onto_the_rest_wire_shape() {
        let postgres_ok = DependencyCheck {
            name: "postgres".to_string(),
            available: true,
            ..DependencyCheck::default()
        };
        assert_eq!(
            check_json(&postgres_ok),
            json!({"name": "postgres", "status": "ok"})
        );

        let postgres_down = DependencyCheck {
            name: "postgres".to_string(),
            available: false,
            ..DependencyCheck::default()
        };
        assert_eq!(
            check_json(&postgres_down),
            json!({"name": "postgres", "status": "unavailable"})
        );

        let mut collections = BTreeMap::new();
        collections.insert("code_chunks".to_string(), "present".to_string());
        let backend_ok = DependencyCheck {
            name: "qdrant".to_string(),
            available: true,
            collections: Some(collections.clone()),
            ..DependencyCheck::default()
        };
        assert_eq!(
            check_json(&backend_ok),
            json!({
                "name": "qdrant",
                "status": "ok",
                "collections": collections
            })
        );

        let backend_down = DependencyCheck {
            name: "qdrant".to_string(),
            available: false,
            kind: Some("BackendUnavailable".to_string()),
            message: Some("connection refused".to_string()),
            ..DependencyCheck::default()
        };
        assert_eq!(
            check_json(&backend_down),
            json!({
                "name": "qdrant",
                "status": "unavailable",
                "kind": "BackendUnavailable",
                "message": "connection refused"
            })
        );

        let embeddings_ok = DependencyCheck {
            name: "embeddings".to_string(),
            available: true,
            models_available: Some(true),
            model_count: Some(1),
            ..DependencyCheck::default()
        };
        assert_eq!(
            check_json(&embeddings_ok),
            json!({
                "name": "embeddings",
                "status": "ok",
                "models_available": true,
                "model_count": 1
            })
        );

        let embeddings_down = DependencyCheck {
            name: "embeddings".to_string(),
            available: false,
            message: Some("embedding service unreachable".to_string()),
            ..DependencyCheck::default()
        };
        assert_eq!(
            check_json(&embeddings_down),
            json!({
                "name": "embeddings",
                "status": "unavailable",
                "message": "embedding service unreachable"
            })
        );
    }
}
