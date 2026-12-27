//! Application-layer tests (P4a).
//!
//! Two tiers:
//!
//! * Ungated tests exercise the application service and the REST transport
//!   without a database — search command validation, the transport-independent
//!   error taxonomy, and the readiness projection over a real Axum server.
//! * PostgreSQL-backed use-case orchestration and the REST success path are
//!   gated on `CODE_MEMORY_TEST_DATABASE_URL` and skipped when it is absent.
//!
//! The harness doubles (`MockBackend`, `StubEmbeddings`) come from `common`, so
//! no parallel test framework is introduced.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::{MockBackend, StubEmbeddings};
use uuid::Uuid;

use code_memory_rs::application::commands::{CreateProject, RegisterRepository};
use code_memory_rs::application::errors::{AppError, Category};
use code_memory_rs::application::queries::SearchCode;
use code_memory_rs::application::service::ApplicationService;
use code_memory_rs::config::Settings;
use code_memory_rs::errors::VectorStoreError;
use code_memory_rs::transport::rest;

fn database_url() -> Option<String> {
    std::env::var("CODE_MEMORY_TEST_DATABASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// A minimal, valid `Settings` for a given database URL.
fn test_settings(database_url: &str) -> Settings {
    let mut env = BTreeMap::new();
    env.insert("DATABASE_URL".to_string(), database_url.to_string());
    env.insert(
        "REDIS_URL".to_string(),
        "redis://127.0.0.1:6379".to_string(),
    );
    env.insert(
        "QDRANT_URL".to_string(),
        "http://127.0.0.1:6333".to_string(),
    );
    env.insert(
        "EMBEDDING_BASE_URL".to_string(),
        "http://127.0.0.1:9000".to_string(),
    );
    Settings::parse(&env).expect("settings parse")
}

/// An application service backed by a pool that cannot connect, so validation
/// paths run without a database and readiness reports PostgreSQL unavailable.
fn lazy_service() -> ApplicationService {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_secs(1))
        .connect_lazy("postgresql://code_memory@127.0.0.1:1/unused")
        .expect("lazy pool");
    ApplicationService::new(
        pool,
        Arc::new(MockBackend::new(vec!["code_chunks".to_string()])),
        Arc::new(StubEmbeddings),
        test_settings("postgresql://code_memory@127.0.0.1:1/unused"),
    )
}

/// An application service backed by the real test database.
async fn pg_service(url: &str) -> ApplicationService {
    let pool = sqlx::PgPool::connect(url).await.expect("connect");
    ApplicationService::new(
        pool,
        Arc::new(MockBackend::new(vec!["code_chunks".to_string()])),
        Arc::new(StubEmbeddings),
        test_settings(url),
    )
}

/// Serve the production REST router on an ephemeral port and return its base
/// URL. The route table under test is exactly the one `main.rs` serves.
async fn spawn_router(service: ApplicationService) -> String {
    let app = rest::router(service);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });
    format!("http://{addr}")
}

// ---------------------------------------------------------------------------
// Ungated: application command/query validation without Axum.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn search_command_validation_is_transport_independent() {
    let service = lazy_service();

    let empty = service
        .search_code(SearchCode {
            project_id: Uuid::now_v7(),
            query: String::new(),
            repository_id: None,
            branch: None,
            limit: None,
        })
        .await
        .expect_err("empty query must be rejected");
    assert_eq!(empty.code, "invalid_search_query_error");
    assert_eq!(empty.category, Category::InvalidInput);

    let blank = service
        .search_code(SearchCode {
            project_id: Uuid::now_v7(),
            query: "   ".to_string(),
            repository_id: None,
            branch: None,
            limit: None,
        })
        .await
        .expect_err("blank query must be rejected");
    assert_eq!(blank.code, "invalid_search_query_error");

    let too_long = service
        .search_code(SearchCode {
            project_id: Uuid::now_v7(),
            query: "x".repeat(2001),
            repository_id: None,
            branch: None,
            limit: None,
        })
        .await
        .expect_err("over-long query must be rejected");
    assert_eq!(too_long.code, "invalid_search_query_error");

    let limit_zero = service
        .search_code(SearchCode {
            project_id: Uuid::now_v7(),
            query: "hello".to_string(),
            repository_id: None,
            branch: None,
            limit: Some(0),
        })
        .await
        .expect_err("limit 0 must be rejected");
    assert_eq!(limit_zero.code, "invalid_search_limit_error");
    assert_eq!(limit_zero.category, Category::InvalidInput);

    let limit_over = service
        .search_code(SearchCode {
            project_id: Uuid::now_v7(),
            query: "hello".to_string(),
            repository_id: None,
            branch: None,
            limit: Some(51),
        })
        .await
        .expect_err("limit above the maximum must be rejected");
    assert_eq!(limit_over.code, "invalid_search_limit_error");
}

// ---------------------------------------------------------------------------
// Ungated: transport-independent error taxonomy.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn error_taxonomy_carries_code_and_category_without_axum() {
    let cases: [(AppError, &str, Category); 5] = [
        (
            AppError::project_not_found("p"),
            "project_not_found_error",
            Category::NotFound,
        ),
        (
            AppError::project_slug_conflict("s"),
            "project_slug_conflict_error",
            Category::Conflict,
        ),
        (
            AppError::tool_input("bad"),
            "tool_input_error",
            Category::InvalidInput,
        ),
        (
            AppError::vector_query("down"),
            "vector_query_error",
            Category::Unavailable,
        ),
        (
            AppError::registry_error("boom"),
            "registry_error",
            Category::Internal,
        ),
    ];
    for (error, code, category) in cases {
        assert_eq!(error.code, code);
        assert_eq!(error.category, category);
        assert!(!error.message.is_empty(), "message must be category-safe");
    }

    let converted = AppError::from(VectorStoreError::backend_unavailable("refused", "dep"));
    assert_eq!(converted.code, "vector_store_error");
    assert_eq!(converted.category, Category::Unavailable);
}

// ---------------------------------------------------------------------------
// Ungated: REST transport projection over a real server.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn rest_transport_preserves_the_wire_contract() {
    let base = spawn_router(lazy_service()).await;
    let client = reqwest::Client::new();

    let live = client
        .get(format!("{base}/health/live"))
        .send()
        .await
        .unwrap();
    assert_eq!(live.status(), 200);
    let body: serde_json::Value = live.json().await.unwrap();
    assert_eq!(body, serde_json::json!({"status": "ok"}));

    // PostgreSQL is unreachable here, so readiness is 503 with the structured
    // body and three dependency checks in declaration order.
    let ready = client
        .get(format!("{base}/health/ready"))
        .send()
        .await
        .unwrap();
    assert_eq!(ready.status(), 503);
    let body: serde_json::Value = ready.json().await.unwrap();
    assert_eq!(body["status"], serde_json::json!("unavailable"));
    assert_eq!(body["ready"], serde_json::json!(false));
    let checks = body["checks"].as_array().expect("checks array");
    assert_eq!(checks.len(), 3);
    assert_eq!(checks[0]["name"], serde_json::json!("postgres"));
    assert_eq!(checks[0]["status"], serde_json::json!("unavailable"));
    assert_eq!(checks[1]["name"], serde_json::json!("mock"));
    assert_eq!(checks[1]["status"], serde_json::json!("ok"));
    assert_eq!(checks[2]["name"], serde_json::json!("embeddings"));
    assert_eq!(checks[2]["status"], serde_json::json!("ok"));
    assert_eq!(checks[2]["models_available"], serde_json::json!(true));
    assert_eq!(checks[2]["model_count"], serde_json::json!(1));

    // A well-formed body whose query fails application validation maps the
    // InvalidInput category onto 422 with the stable error body.
    let search = client
        .post(format!("{base}/projects/{}/search", Uuid::now_v7()))
        .json(&serde_json::json!({"query": ""}))
        .send()
        .await
        .unwrap();
    assert_eq!(search.status(), 422);
    let body: serde_json::Value = search.json().await.unwrap();
    assert_eq!(body["status"], serde_json::json!("error"));
    assert_eq!(
        body["error_code"],
        serde_json::json!("invalid_search_query_error")
    );
    assert!(body["message"].as_str().is_some());

    // An unparseable identifier is rejected before any use case runs.
    let bad_id = client
        .post(format!("{base}/projects/not-a-uuid/search"))
        .json(&serde_json::json!({"query": "hello"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_id.status(), 422);
    let body: serde_json::Value = bad_id.json().await.unwrap();
    assert_eq!(body["error_code"], serde_json::json!("tool_input_error"));
}

// ---------------------------------------------------------------------------
// Gated: use-case orchestration and the REST success path.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn production_router_exposes_every_route() {
    let base = spawn_router(lazy_service()).await;
    let client = reqwest::Client::new();
    let project_id = Uuid::now_v7();
    let repository_id = Uuid::now_v7();

    // Every production route, method, and path. A registered route never 404s;
    // with an unreachable database these calls fail closed with an error body
    // rather than a routing miss, so 404 is the only wrong answer here.
    let probes: [(&str, String, Option<serde_json::Value>); 10] = [
        ("GET", format!("{base}/health/live"), None),
        ("GET", format!("{base}/health/ready"), None),
        ("GET", format!("{base}/projects"), None),
        (
            "POST",
            format!("{base}/projects"),
            Some(serde_json::json!({
                "slug": "route-probe",
                "display_name": "Route Probe",
                "description": null
            })),
        ),
        ("GET", format!("{base}/projects/{project_id}"), None),
        (
            "GET",
            format!("{base}/projects/{project_id}/repositories"),
            None,
        ),
        (
            "POST",
            format!("{base}/projects/{project_id}/repositories"),
            Some(serde_json::json!({
                "remote_url": "https://github.com/example/route-probe.git"
            })),
        ),
        (
            "GET",
            format!("{base}/projects/{project_id}/repositories/{repository_id}"),
            None,
        ),
        (
            "POST",
            format!("{base}/projects/{project_id}/repositories/{repository_id}/index"),
            None,
        ),
        (
            "POST",
            format!("{base}/projects/{project_id}/search"),
            Some(serde_json::json!({"query": "probe"})),
        ),
    ];
    for (method, url, body) in probes {
        let request = match body {
            Some(body) => client
                .request(method.parse().expect("method"), &url)
                .json(&body),
            None => client.request(method.parse().expect("method"), &url),
        };
        let response = request.send().await.unwrap();
        assert_ne!(
            response.status(),
            404,
            "{method} {url} must be a registered route"
        );
    }

    // An unregistered path still 404s, so the assertions above are meaningful.
    let missing = client.get(format!("{base}/nope")).send().await.unwrap();
    assert_eq!(missing.status(), 404);
}

#[tokio::test]
async fn project_and_repository_use_cases_round_trip() {
    let Some(url) = database_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_DATABASE_URL is not set");
        return;
    };
    let service = pg_service(&url).await;
    let slug = format!("app-{}", Uuid::now_v7().simple());

    let project = service
        .create_project(CreateProject {
            slug: slug.clone(),
            display_name: "Application Test".to_string(),
            description: None,
        })
        .await
        .expect("create project");
    assert_eq!(project.slug, slug);

    let fetched = service.get_project(project.id).await.expect("get project");
    assert_eq!(fetched.id, project.id);

    let projects = service.list_projects().await.expect("list projects");
    assert!(projects.iter().any(|row| row.id == project.id));

    let repository = service
        .register_repository(RegisterRepository {
            project_id: project.id,
            remote_url: format!("https://github.com/example/{slug}.git"),
            name: Some("application-test".to_string()),
            description: None,
            local_path: None,
        })
        .await
        .expect("register repository");
    assert_eq!(repository.project_id, project.id);

    let fetched_repo = service
        .get_repository(project.id, repository.id)
        .await
        .expect("get repository");
    assert_eq!(fetched_repo.id, repository.id);

    let repos = service
        .list_repositories(project.id)
        .await
        .expect("list repositories");
    assert!(repos.iter().any(|row| row.id == repository.id));

    let missing = service
        .get_project(Uuid::now_v7())
        .await
        .expect_err("unknown project");
    assert_eq!(missing.code, "project_not_found_error");
    assert_eq!(missing.category, Category::NotFound);

    let cleanup = sqlx::PgPool::connect(&url).await.expect("cleanup pool");
    sqlx::query("DELETE FROM repositories WHERE id = $1")
        .bind(repository.id)
        .execute(&cleanup)
        .await
        .expect("repository cleaned up");
    sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(project.id)
        .execute(&cleanup)
        .await
        .expect("project cleaned up");
}

#[tokio::test]
async fn readiness_reports_healthy_dependencies() {
    let Some(url) = database_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_DATABASE_URL is not set");
        return;
    };
    let service = pg_service(&url).await;

    let report = service.readiness().await;
    assert!(report.ready, "all dependencies are healthy");
    assert_eq!(report.checks.len(), 3);
    for check in &report.checks {
        assert!(check.available, "{} must be available", check.name);
    }
    assert_eq!(report.checks[0].name, "postgres");
    assert!(report.checks[1].collections.is_some());
    assert_eq!(report.checks[2].name, "embeddings");
    assert_eq!(report.checks[2].models_available, Some(true));
    assert_eq!(report.checks[2].model_count, Some(1));
}

#[tokio::test]
async fn rest_transport_create_and_get_project() {
    let Some(url) = database_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_DATABASE_URL is not set");
        return;
    };
    let base = spawn_router(pg_service(&url).await).await;
    let client = reqwest::Client::new();
    let slug = format!("rest-{}", Uuid::now_v7().simple());

    let created = client
        .post(format!("{base}/projects"))
        .json(&serde_json::json!({
            "slug": slug,
            "display_name": "REST Test",
            "description": null
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 201);
    let body: serde_json::Value = created.json().await.unwrap();
    assert_eq!(body["status"], serde_json::json!("ok"));
    let project_id = body["project"]["id"]
        .as_str()
        .expect("project id")
        .to_string();
    assert_eq!(body["project"]["slug"], serde_json::json!(slug));

    let fetched = client
        .get(format!("{base}/projects/{project_id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(fetched.status(), 200);
    let body: serde_json::Value = fetched.json().await.unwrap();
    assert_eq!(body["project"]["id"], serde_json::json!(project_id));

    let cleanup = sqlx::PgPool::connect(&url).await.expect("cleanup pool");
    sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(Uuid::parse_str(&project_id).expect("uuid"))
        .execute(&cleanup)
        .await
        .expect("project cleaned up");
}
