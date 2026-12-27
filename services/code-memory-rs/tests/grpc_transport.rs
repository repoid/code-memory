//! gRPC transport tests (P4c), ungated tier.
//!
//! These tests pin the gRPC transport's behavior without any external
//! dependency: a real Tonic server serves the production adapter over TCP on
//! an ephemeral loopback port, and a generated client drives it. The
//! application service behind it is backed by a pool that cannot connect and
//! the harness doubles from `common`, so every database-dependent path fails
//! deterministically and the error projection is what gets asserted.
//!
//! The gated tier (full lifecycle against PostgreSQL and Qdrant) lives in
//! `grpc_integration_pg.rs`.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::{MockBackend, StubEmbeddings};
use uuid::Uuid;

use code_memory_rs::application::service::ApplicationService;
use code_memory_rs::config::Settings;
use code_memory_rs::transport::grpc::{self, errors, pb};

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

/// An application service backed by a pool that cannot connect, so error
/// paths run without a database. The short acquire timeout keeps probes fast.
fn lazy_service() -> ApplicationService {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_millis(250))
        .connect_lazy("postgresql://code_memory@127.0.0.1:1/unused")
        .expect("lazy pool");
    ApplicationService::new(
        pool,
        Arc::new(MockBackend::new(vec!["code_chunks".to_string()])),
        Arc::new(StubEmbeddings),
        test_settings("postgresql://code_memory@127.0.0.1:1/unused"),
    )
}

/// Serve the production gRPC adapter on an ephemeral loopback port and return
/// a connected client. The service under test is exactly the one `main.rs`
/// serves.
async fn spawn_grpc(
    service: ApplicationService,
) -> pb::code_memory_service_client::CodeMemoryServiceClient<tonic::transport::Channel> {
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
    pb::code_memory_service_client::CodeMemoryServiceClient::connect(format!("http://{addr}"))
        .await
        .expect("connect")
}

#[tokio::test]
async fn readiness_answers_ok_and_reports_the_unavailable_database_in_the_payload() {
    let mut client = spawn_grpc(lazy_service()).await;

    let response = client
        .get_readiness(pb::GetReadinessRequest {})
        .await
        .expect("readiness call");
    let report = response.into_inner();

    // GetReadiness always answers OK; readiness state travels in the payload.
    assert!(!report.ready, "an unreachable database cannot report ready");
    let postgres = report
        .checks
        .iter()
        .find(|check| check.name == "postgres")
        .expect("postgres check");
    assert!(!postgres.available);
    assert!(postgres.message.is_none());

    let embeddings = report
        .checks
        .iter()
        .find(|check| check.name == "embeddings")
        .expect("embeddings check");
    assert!(embeddings.available);
    assert_eq!(embeddings.models_available, Some(true));
    assert_eq!(embeddings.model_count, Some(1));
}

#[tokio::test]
async fn invalid_uuid_maps_to_invalid_argument_with_a_faithful_error_detail() {
    let mut client = spawn_grpc(lazy_service()).await;

    let status = client
        .get_project(pb::GetProjectRequest {
            project_id: "not-a-uuid".to_string(),
        })
        .await
        .expect_err("invalid identifier must be rejected");
    assert_eq!(status.code(), tonic::Code::InvalidArgument);

    let detail = errors::error_detail_from_status(&status).expect("ErrorDetail");
    assert_eq!(detail.error_code, "tool_input_error");
    assert_eq!(detail.message, "identifier must be a UUID");
    assert_eq!(detail.category, pb::ErrorCategory::InvalidInput as i32);
}

#[tokio::test]
async fn database_failure_projects_the_application_error_code_in_the_detail() {
    let mut client = spawn_grpc(lazy_service()).await;

    let status = client
        .get_project(pb::GetProjectRequest {
            project_id: Uuid::now_v7().to_string(),
        })
        .await
        .expect_err("unreachable database must fail the call");
    // The registry maps a failed database operation to a registry_error.
    assert_eq!(status.code(), tonic::Code::Internal);

    let detail = errors::error_detail_from_status(&status).expect("ErrorDetail");
    assert_eq!(detail.error_code, "registry_error");
    assert_eq!(detail.category, pb::ErrorCategory::Internal as i32);
}

#[tokio::test]
async fn every_rpc_is_routable_over_http2() {
    let mut client = spawn_grpc(lazy_service()).await;

    // An empty list against the unreachable database fails with a mapped
    // status, proving the request was routed and handled rather than
    // rejected by the transport.
    let status = client
        .list_projects(pb::ListProjectsRequest {})
        .await
        .expect_err("unreachable database must fail the call");
    let detail = errors::error_detail_from_status(&status).expect("ErrorDetail");
    assert_eq!(detail.error_code, "registry_error");

    let status = client
        .list_repositories(pb::ListRepositoriesRequest {
            project_id: Uuid::now_v7().to_string(),
        })
        .await
        .expect_err("unreachable database must fail the call");
    let detail = errors::error_detail_from_status(&status).expect("ErrorDetail");
    assert_eq!(detail.error_code, "registry_error");

    let status = client
        .create_project(pb::CreateProjectRequest {
            slug: "demo".to_string(),
            display_name: "Demo".to_string(),
            description: None,
        })
        .await
        .expect_err("unreachable database must fail the call");
    let detail = errors::error_detail_from_status(&status).expect("ErrorDetail");
    assert_eq!(detail.error_code, "registry_error");
}
