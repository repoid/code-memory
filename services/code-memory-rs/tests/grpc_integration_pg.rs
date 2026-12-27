//! PostgreSQL-backed gRPC integration tests (P4c), gated tier.
//!
//! These tests are gated on `CODE_MEMORY_TEST_DATABASE_URL` and are skipped
//! when the variable is absent. They drive the production gRPC adapter over a
//! real TCP connection through the full lifecycle — project, repository,
//! indexing against a temporary git checkout, semantic search against the
//! harness backend, readiness — and pin the deterministic error projection
//! (ALREADY_EXISTS for a duplicate slug, NOT_FOUND for an unknown project)
//! with its structured `ErrorDetail`.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use common::{MockBackend, StubEmbeddings};
use uuid::Uuid;

use code_memory_rs::application::service::ApplicationService;
use code_memory_rs::config::Settings;
use code_memory_rs::contract::{Distance, VectorStoreBackend};
use code_memory_rs::transport::grpc::{self, errors, pb};

fn database_url() -> Option<String> {
    std::env::var("CODE_MEMORY_TEST_DATABASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn test_settings(database_url: &str, workspace_root: &str) -> Settings {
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
    env.insert("WORKSPACE_ROOT".to_string(), workspace_root.to_string());
    Settings::parse(&env).expect("settings parse")
}

/// Serve the production gRPC adapter against the real test database and the
/// harness backend, with the indexing collection pre-created at the harness
/// stub's dimensions. Returns the client, the workspace root, and the backend.
async fn spawn_service(
    url: &str,
    workspace_root: &str,
) -> (
    pb::code_memory_service_client::CodeMemoryServiceClient<tonic::transport::Channel>,
    Arc<MockBackend>,
) {
    let pool = sqlx::PgPool::connect(url).await.expect("connect");
    let backend = Arc::new(MockBackend::new(vec!["code_chunks".to_string()]));
    backend
        .ensure_collection("code_chunks", 3, Distance::Cosine)
        .await
        .expect("ensure collection");
    let service = ApplicationService::new(
        pool,
        backend.clone(),
        Arc::new(StubEmbeddings),
        test_settings(url, workspace_root),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let incoming = tonic::transport::server::TcpIncoming::from(listener);
    tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(grpc::service(service))
            .serve_with_incoming(incoming)
            .await
            .expect("serve");
    });
    let client =
        pb::code_memory_service_client::CodeMemoryServiceClient::connect(format!("http://{addr}"))
            .await
            .expect("connect");
    (client, backend)
}

/// Create a temporary git checkout with one committed Rust file, so the
/// indexer has a real repository to discover and index.
fn temp_git_checkout(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("code-memory-grpc-{name}-{}", Uuid::now_v7()));
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("src")).expect("checkout dirs");
    std::fs::write(
        repo.join("src").join("main.rs"),
        "fn main() {\n    println!(\"grpc integration\");\n}\n",
    )
    .expect("source file");
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["add", "."]);
    git(
        &repo,
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "init",
        ],
    );
    repo
}

fn git(repo: &Path, arguments: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(arguments)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {arguments:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn cleanup(url: &str, project_id: &str) {
    let pool = sqlx::PgPool::connect(url).await.expect("cleanup pool");
    let project_id = Uuid::parse_str(project_id).expect("uuid");
    for statement in [
        "DELETE FROM code_chunks WHERE repository_id IN (SELECT id FROM repositories WHERE project_id = $1)",
        "DELETE FROM indexing_runs WHERE repository_id IN (SELECT id FROM repositories WHERE project_id = $1)",
        "DELETE FROM repository_branches WHERE repository_id IN (SELECT id FROM repositories WHERE project_id = $1)",
        "DELETE FROM repositories WHERE project_id = $1",
        "DELETE FROM projects WHERE id = $1",
    ] {
        sqlx::query(statement)
            .bind(project_id)
            .execute(&pool)
            .await
            .expect("cleanup");
    }
}

#[tokio::test]
async fn grpc_lifecycle_round_trips_over_http2() {
    let Some(url) = database_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_DATABASE_URL is not set");
        return;
    };
    let workspace = temp_git_checkout("lifecycle");
    let (mut client, _backend) = spawn_service(&url, workspace.to_str().expect("utf-8 path")).await;
    let slug = format!("grpc-{}", Uuid::now_v7().simple());

    // CreateProject -> GetProject -> ListProjects.
    let project = client
        .create_project(pb::CreateProjectRequest {
            slug: slug.clone(),
            display_name: "gRPC Integration".to_string(),
            description: Some("lifecycle test".to_string()),
        })
        .await
        .expect("create project")
        .into_inner();
    assert_eq!(project.slug, slug);
    assert!(Uuid::parse_str(&project.id).is_ok());
    assert!(project.created_at.ends_with('Z'));

    let fetched = client
        .get_project(pb::GetProjectRequest {
            project_id: project.id.clone(),
        })
        .await
        .expect("get project")
        .into_inner();
    assert_eq!(fetched.id, project.id);

    let listed = client
        .list_projects(pb::ListProjectsRequest {})
        .await
        .expect("list projects")
        .into_inner();
    assert!(listed.projects.iter().any(|row| row.id == project.id));

    // RegisterRepository -> GetRepository -> ListRepositories.
    let repository = client
        .register_repository(pb::RegisterRepositoryRequest {
            project_id: project.id.clone(),
            remote_url: format!("https://github.com/example/{slug}.git"),
            name: Some("grpc-integration".to_string()),
            description: None,
            local_path: Some(workspace.to_str().expect("utf-8 path").to_string()),
        })
        .await
        .expect("register repository")
        .into_inner();
    assert_eq!(repository.project_id, project.id);

    let fetched_repo = client
        .get_repository(pb::GetRepositoryRequest {
            project_id: project.id.clone(),
            repository_id: repository.id.clone(),
        })
        .await
        .expect("get repository")
        .into_inner();
    assert_eq!(fetched_repo.id, repository.id);

    let repos = client
        .list_repositories(pb::ListRepositoriesRequest {
            project_id: project.id.clone(),
        })
        .await
        .expect("list repositories")
        .into_inner();
    assert!(repos.repositories.iter().any(|row| row.id == repository.id));

    // IndexRepository against the temporary checkout.
    let run = client
        .index_repository(pb::IndexRepositoryRequest {
            project_id: project.id.clone(),
            repository_id: repository.id.clone(),
            branch: Some("main".to_string()),
        })
        .await
        .expect("index repository")
        .into_inner();
    assert_eq!(run.run_status, "succeeded");
    assert!(run.files_indexed >= 1, "the committed file must be indexed");
    assert!(run.chunks_persisted >= 1);
    assert_eq!(run.vectors_synced, run.chunks_persisted);

    // SearchCode resolves through PostgreSQL against the harness backend.
    let results = client
        .search_code(pb::SearchCodeRequest {
            project_id: project.id.clone(),
            query: "grpc integration".to_string(),
            repository_id: Some(repository.id.clone()),
            branch: Some("main".to_string()),
            limit: Some(5),
        })
        .await
        .expect("search")
        .into_inner();
    assert!(!results.hits.is_empty(), "the indexed chunk must be found");
    assert_eq!(results.hits[0].repository_id, repository.id);
    assert!(results.hits[0].file_path.ends_with("main.rs"));

    // GetReadiness reports the healthy dependencies in the payload.
    let report = client
        .get_readiness(pb::GetReadinessRequest {})
        .await
        .expect("readiness")
        .into_inner();
    assert!(report.ready);
    assert_eq!(report.checks.len(), 3);
    for check in &report.checks {
        assert!(check.available, "{} must be available", check.name);
    }

    cleanup(&url, &project.id).await;
    let _ = std::fs::remove_dir_all(&workspace);
}

#[tokio::test]
async fn grpc_conflict_and_not_found_carry_their_stable_error_codes() {
    let Some(url) = database_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_DATABASE_URL is not set");
        return;
    };
    let workspace = temp_git_checkout("errors");
    let (mut client, _backend) = spawn_service(&url, workspace.to_str().expect("utf-8 path")).await;
    let slug = format!("grpc-err-{}", Uuid::now_v7().simple());

    client
        .create_project(pb::CreateProjectRequest {
            slug: slug.clone(),
            display_name: "gRPC Error Test".to_string(),
            description: None,
        })
        .await
        .expect("create project");

    // A duplicate slug is a uniqueness conflict: ALREADY_EXISTS.
    let conflict = client
        .create_project(pb::CreateProjectRequest {
            slug: slug.clone(),
            display_name: "Duplicate".to_string(),
            description: None,
        })
        .await
        .expect_err("duplicate slug must be rejected");
    assert_eq!(conflict.code(), tonic::Code::AlreadyExists);
    let detail = errors::error_detail_from_status(&conflict).expect("ErrorDetail");
    assert_eq!(detail.error_code, "project_slug_conflict_error");
    assert_eq!(detail.category, pb::ErrorCategory::Conflict as i32);

    // An unknown project is NOT_FOUND with the same stable code as REST.
    let missing = client
        .get_project(pb::GetProjectRequest {
            project_id: Uuid::now_v7().to_string(),
        })
        .await
        .expect_err("unknown project must be rejected");
    assert_eq!(missing.code(), tonic::Code::NotFound);
    let detail = errors::error_detail_from_status(&missing).expect("ErrorDetail");
    assert_eq!(detail.error_code, "project_not_found_error");
    assert_eq!(detail.category, pb::ErrorCategory::NotFound as i32);

    let cleanup_pool = sqlx::PgPool::connect(&url).await.expect("cleanup pool");
    sqlx::query("DELETE FROM projects WHERE slug = $1")
        .bind(&slug)
        .execute(&cleanup_pool)
        .await
        .expect("cleanup");
    let _ = std::fs::remove_dir_all(&workspace);
}
