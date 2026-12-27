//! Cross-transport conformance (P4d): one fixture table, two transports.
//!
//! The architecture's parity claim (§13.1) is behavioural, not byte-level: the
//! same fixtures must produce equivalent application semantics over the REST
//! transport and over the gRPC transport, while the status representation stays
//! transport-specific (§7.3, §7.4). This suite is the executable form of that
//! claim, and it drives the production adapters only — the Axum router and the
//! Tonic service that `main.rs` serves — over one shared
//! [`ApplicationService`](code_memory_rs::application::service::ApplicationService).
//!
//! Every fixture asserts three things:
//!
//! * each transport reports its own documented status projection for the
//!   fixture's category (they are expected to differ, and that difference is
//!   the point — an HTTP status and a gRPC status code are not the same wire
//!   concept);
//! * both transports report the *same* stable application error code — the REST
//!   `error_code` body field against the gRPC `ErrorDetail.error_code` status
//!   detail, which is the parity claim asserted directly rather than inferred;
//! * the gRPC `ErrorCategory` matches the application category, and the
//!   category-safe message is identical on both transports, so no transport
//!   leaks driver text the other does not.
//!
//! Two ungated tiers need no external dependency: input validation decided
//! before the database is touched, and a deterministic database failure against
//! a pool that cannot connect. The gated tier, keyed on
//! `CODE_MEMORY_TEST_DATABASE_URL`, adds the NotFound and Conflict projections
//! and the cross-transport success round-trip, which need a real database.
//!
//! The gated tier is cleanup failure-safe: every project a test creates is
//! recorded the moment it exists, and [`run_gated`] deletes exactly those rows
//! whether the body completed, returned early, or panicked.
//!
//! The harness doubles (`MockBackend`, `StubEmbeddings`) come from `common`, so
//! no parallel test framework is introduced.

mod common;

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use common::{MockBackend, StubEmbeddings};
use uuid::Uuid;

use code_memory_rs::application::errors::Category;
use code_memory_rs::application::service::ApplicationService;
use code_memory_rs::config::Settings;
use code_memory_rs::transport::grpc::{self, errors, pb};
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

/// An application service backed by a pool that cannot connect, so every
/// database-dependent path fails deterministically. The short acquire timeout
/// keeps the probes fast.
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

/// Both production transports, serving one application service.
///
/// The two listeners are bound before either server starts, so a fixture never
/// races a server that is not listening yet.
struct Harness {
    rest: String,
    grpc: pb::code_memory_service_client::CodeMemoryServiceClient<tonic::transport::Channel>,
}

async fn spawn_harness(service: ApplicationService) -> Harness {
    let rest_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind rest");
    let rest_addr = rest_listener.local_addr().expect("rest addr");
    let grpc_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind grpc");
    let grpc_addr = grpc_listener.local_addr().expect("grpc addr");

    let grpc_service = service.clone();
    tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(grpc::service(grpc_service))
            .serve_with_incoming(tonic::transport::server::TcpIncoming::from(grpc_listener))
            .await
            .expect("serve grpc");
    });
    tokio::spawn(async move {
        axum::serve(rest_listener, rest::router(service))
            .await
            .expect("serve rest");
    });

    let grpc = pb::code_memory_service_client::CodeMemoryServiceClient::connect(format!(
        "http://{grpc_addr}"
    ))
    .await
    .expect("connect");
    Harness {
        rest: format!("http://{rest_addr}"),
        grpc,
    }
}
/// One transport-neutral request.
///
/// The fixture table names a scenario, never a wire shape: the REST body and
/// the Protobuf request are built inside the two projections below, so one
/// fixture cannot drift into asserting a transport-local detail.
#[derive(Clone, Debug)]
enum Scenario {
    GetProject {
        project_id: String,
    },
    GetRepository {
        project_id: String,
        repository_id: String,
    },
    ListRepositories {
        project_id: String,
    },
    RegisterRepository {
        project_id: String,
    },
    IndexRepository {
        project_id: String,
        repository_id: String,
    },
    Search {
        project_id: String,
        query: String,
        limit: Option<i64>,
    },
    CreateProject {
        slug: String,
    },
    ListProjects,
}

/// What the REST transport reported for one scenario.
struct RestObservation {
    status: u16,
    error_code: String,
    message: String,
}

/// What the gRPC transport reported for one scenario, normalized onto the same
/// shape: the status code, the stable application code from the status detail,
/// the wire category, and the message.
struct GrpcObservation {
    code: tonic::Code,
    error_code: String,
    category: i32,
    message: String,
}

/// Drive one scenario over the production REST router.
///
/// Every fixture in this suite fails, so the error body shape is asserted
/// rather than assumed.
async fn run_rest(harness: &Harness, scenario: &Scenario) -> RestObservation {
    let client = reqwest::Client::new();
    let base = &harness.rest;
    let request = match scenario {
        Scenario::GetProject { project_id } => client.get(format!("{base}/projects/{project_id}")),
        Scenario::GetRepository {
            project_id,
            repository_id,
        } => client.get(format!(
            "{base}/projects/{project_id}/repositories/{repository_id}"
        )),
        Scenario::ListRepositories { project_id } => {
            client.get(format!("{base}/projects/{project_id}/repositories"))
        }
        Scenario::RegisterRepository { project_id } => client
            .post(format!("{base}/projects/{project_id}/repositories"))
            .json(&serde_json::json!({
                "remote_url": "https://github.com/example/conformance.git",
                "name": null,
                "description": null,
                "local_path": null,
            })),
        Scenario::IndexRepository {
            project_id,
            repository_id,
        } => client
            .post(format!(
                "{base}/projects/{project_id}/repositories/{repository_id}/index"
            ))
            .json(&serde_json::json!({"branch": null})),
        Scenario::Search {
            project_id,
            query,
            limit,
        } => client
            .post(format!("{base}/projects/{project_id}/search"))
            .json(&serde_json::json!({
                "query": query,
                "repository_id": null,
                "branch": null,
                "limit": limit,
            })),
        Scenario::CreateProject { slug } => {
            client
                .post(format!("{base}/projects"))
                .json(&serde_json::json!({
                    "slug": slug,
                    "display_name": "Conformance",
                    "description": null,
                }))
        }
        Scenario::ListProjects => client.get(format!("{base}/projects")),
    };

    let response = request.send().await.expect("rest request");
    let status = response.status().as_u16();
    let body: serde_json::Value = response.json().await.expect("json body");
    assert_eq!(
        body["status"],
        serde_json::json!("error"),
        "the REST error body keeps its status discriminator"
    );
    RestObservation {
        status,
        error_code: body["error_code"].as_str().expect("error_code").to_string(),
        message: body["message"].as_str().expect("message").to_string(),
    }
}

/// Drive one scenario over the production gRPC adapter.
///
/// Each call is normalized to `Result<(), tonic::Status>` so every RPC shares
/// one decoding path; the status detail is decoded with the same helper a
/// client would use.
async fn run_grpc(harness: &mut Harness, scenario: &Scenario) -> GrpcObservation {
    let outcome = match scenario {
        Scenario::GetProject { project_id } => harness
            .grpc
            .get_project(pb::GetProjectRequest {
                project_id: project_id.clone(),
            })
            .await
            .map(|_| ()),
        Scenario::GetRepository {
            project_id,
            repository_id,
        } => harness
            .grpc
            .get_repository(pb::GetRepositoryRequest {
                project_id: project_id.clone(),
                repository_id: repository_id.clone(),
            })
            .await
            .map(|_| ()),
        Scenario::ListRepositories { project_id } => harness
            .grpc
            .list_repositories(pb::ListRepositoriesRequest {
                project_id: project_id.clone(),
            })
            .await
            .map(|_| ()),
        Scenario::RegisterRepository { project_id } => harness
            .grpc
            .register_repository(pb::RegisterRepositoryRequest {
                project_id: project_id.clone(),
                remote_url: "https://github.com/example/conformance.git".to_string(),
                name: None,
                description: None,
                local_path: None,
            })
            .await
            .map(|_| ()),
        Scenario::IndexRepository {
            project_id,
            repository_id,
        } => harness
            .grpc
            .index_repository(pb::IndexRepositoryRequest {
                project_id: project_id.clone(),
                repository_id: repository_id.clone(),
                branch: None,
            })
            .await
            .map(|_| ()),
        Scenario::Search {
            project_id,
            query,
            limit,
        } => harness
            .grpc
            .search_code(pb::SearchCodeRequest {
                project_id: project_id.clone(),
                query: query.clone(),
                repository_id: None,
                branch: None,
                limit: *limit,
            })
            .await
            .map(|_| ()),
        Scenario::CreateProject { slug } => harness
            .grpc
            .create_project(pb::CreateProjectRequest {
                slug: slug.clone(),
                display_name: "Conformance".to_string(),
                description: None,
            })
            .await
            .map(|_| ()),
        Scenario::ListProjects => harness
            .grpc
            .list_projects(pb::ListProjectsRequest {})
            .await
            .map(|_| ()),
    };

    let status = outcome.expect_err("every conformance fixture fails");
    let detail = errors::error_detail_from_status(&status).expect("ErrorDetail");
    GrpcObservation {
        code: status.code(),
        error_code: detail.error_code,
        category: detail.category,
        message: detail.message,
    }
}

/// One shared fixture: a transport-neutral request, the stable application
/// error code it must produce, and the status each transport is expected to
/// report for it.
struct Fixture {
    name: &'static str,
    scenario: Scenario,
    code: &'static str,
    category: Category,
    rest_status: u16,
    grpc_code: tonic::Code,
}

/// The `ErrorCategory` enum value a category projects to on the gRPC wire.
fn category_value(category: Category) -> i32 {
    match category {
        Category::NotFound => pb::ErrorCategory::NotFound as i32,
        Category::Conflict => pb::ErrorCategory::Conflict as i32,
        Category::InvalidInput => pb::ErrorCategory::InvalidInput as i32,
        Category::Unavailable => pb::ErrorCategory::Unavailable as i32,
        Category::Internal => pb::ErrorCategory::Internal as i32,
    }
}

/// Drive one fixture through both transports and assert the parity claim.
///
/// The two status assertions are deliberately *different* values: §7.3 and
/// §7.4 keep the status representation transport-specific, so the conformance
/// claim is about the application semantics underneath, not about the status
/// wire format.
async fn assert_parity(harness: &mut Harness, fixture: &Fixture) {
    let rest = run_rest(harness, &fixture.scenario).await;
    let grpc = run_grpc(harness, &fixture.scenario).await;

    assert_eq!(
        rest.status, fixture.rest_status,
        "REST status for {}",
        fixture.name
    );
    assert_eq!(
        grpc.code, fixture.grpc_code,
        "gRPC status for {}",
        fixture.name
    );
    assert_eq!(
        rest.error_code, fixture.code,
        "REST error code for {}",
        fixture.name
    );
    assert_eq!(
        grpc.error_code, fixture.code,
        "gRPC error code for {}",
        fixture.name
    );
    // The parity claim itself (§13.1): the same failure reports the same
    // stable application code over both transports.
    assert_eq!(
        rest.error_code, grpc.error_code,
        "error code parity for {}",
        fixture.name
    );
    assert_eq!(
        grpc.category,
        category_value(fixture.category),
        "gRPC category for {}",
        fixture.name
    );
    // Neither transport leaks driver text the other does not carry.
    assert_eq!(
        rest.message, grpc.message,
        "message parity for {}",
        fixture.name
    );
}

/// Fixtures whose failure is decided before the database is touched: a
/// malformed identifier or an out-of-bounds search field. Both transports must
/// report the same stable code under the InvalidInput projection.
fn invalid_input_fixtures() -> Vec<Fixture> {
    let malformed = "not-a-uuid".to_string();
    let project = Uuid::now_v7().to_string();
    let repository = Uuid::now_v7().to_string();
    vec![
        Fixture {
            name: "get project with a malformed identifier",
            scenario: Scenario::GetProject {
                project_id: malformed.clone(),
            },
            code: "tool_input_error",
            category: Category::InvalidInput,
            rest_status: 422,
            grpc_code: tonic::Code::InvalidArgument,
        },
        Fixture {
            name: "get repository with a malformed project identifier",
            scenario: Scenario::GetRepository {
                project_id: malformed.clone(),
                repository_id: repository.clone(),
            },
            code: "tool_input_error",
            category: Category::InvalidInput,
            rest_status: 422,
            grpc_code: tonic::Code::InvalidArgument,
        },
        Fixture {
            name: "list repositories with a malformed project identifier",
            scenario: Scenario::ListRepositories {
                project_id: malformed.clone(),
            },
            code: "tool_input_error",
            category: Category::InvalidInput,
            rest_status: 422,
            grpc_code: tonic::Code::InvalidArgument,
        },
        Fixture {
            name: "register repository with a malformed project identifier",
            scenario: Scenario::RegisterRepository {
                project_id: malformed.clone(),
            },
            code: "tool_input_error",
            category: Category::InvalidInput,
            rest_status: 422,
            grpc_code: tonic::Code::InvalidArgument,
        },
        Fixture {
            name: "index repository with a malformed repository identifier",
            scenario: Scenario::IndexRepository {
                project_id: project.clone(),
                repository_id: malformed.clone(),
            },
            code: "tool_input_error",
            category: Category::InvalidInput,
            rest_status: 422,
            grpc_code: tonic::Code::InvalidArgument,
        },
        Fixture {
            name: "search with an empty query",
            scenario: Scenario::Search {
                project_id: project.clone(),
                query: String::new(),
                limit: None,
            },
            code: "invalid_search_query_error",
            category: Category::InvalidInput,
            rest_status: 422,
            grpc_code: tonic::Code::InvalidArgument,
        },
        Fixture {
            name: "search with a limit below the minimum",
            scenario: Scenario::Search {
                project_id: project.clone(),
                query: "hello".to_string(),
                limit: Some(0),
            },
            code: "invalid_search_limit_error",
            category: Category::InvalidInput,
            rest_status: 422,
            grpc_code: tonic::Code::InvalidArgument,
        },
        Fixture {
            name: "search with a limit above the maximum",
            scenario: Scenario::Search {
                project_id: project,
                query: "hello".to_string(),
                limit: Some(51),
            },
            code: "invalid_search_limit_error",
            category: Category::InvalidInput,
            rest_status: 422,
            grpc_code: tonic::Code::InvalidArgument,
        },
    ]
}

/// Fixtures whose failure is a deterministic database failure. The registry
/// maps a failed database operation to a fixed "{stage} failed" message, so the
/// message carries no driver text and is identical on both transports even
/// though the pool cannot connect.
fn database_failure_fixtures() -> Vec<Fixture> {
    let project = Uuid::now_v7().to_string();
    let repository = Uuid::now_v7().to_string();
    // A slug that satisfies the registry pattern, so the failure is the
    // database rather than field validation.
    let slug = format!("conformance-{}", Uuid::now_v7().simple());
    vec![
        Fixture {
            name: "get project against an unreachable database",
            scenario: Scenario::GetProject {
                project_id: project.clone(),
            },
            code: "registry_error",
            category: Category::Internal,
            rest_status: 500,
            grpc_code: tonic::Code::Internal,
        },
        Fixture {
            name: "create project against an unreachable database",
            scenario: Scenario::CreateProject { slug: slug.clone() },
            code: "registry_error",
            category: Category::Internal,
            rest_status: 500,
            grpc_code: tonic::Code::Internal,
        },
        Fixture {
            name: "list projects against an unreachable database",
            scenario: Scenario::ListProjects,
            code: "registry_error",
            category: Category::Internal,
            rest_status: 500,
            grpc_code: tonic::Code::Internal,
        },
        Fixture {
            name: "list repositories against an unreachable database",
            scenario: Scenario::ListRepositories {
                project_id: project.clone(),
            },
            code: "registry_error",
            category: Category::Internal,
            rest_status: 500,
            grpc_code: tonic::Code::Internal,
        },
        Fixture {
            name: "get repository against an unreachable database",
            scenario: Scenario::GetRepository {
                project_id: project.clone(),
                repository_id: repository.clone(),
            },
            code: "registry_error",
            category: Category::Internal,
            rest_status: 500,
            grpc_code: tonic::Code::Internal,
        },
        Fixture {
            name: "register repository against an unreachable database",
            scenario: Scenario::RegisterRepository {
                project_id: project.clone(),
            },
            code: "registry_error",
            category: Category::Internal,
            rest_status: 500,
            grpc_code: tonic::Code::Internal,
        },
        Fixture {
            name: "index repository against an unreachable database",
            scenario: Scenario::IndexRepository {
                project_id: project.clone(),
                repository_id: repository.clone(),
            },
            code: "registry_error",
            category: Category::Internal,
            rest_status: 500,
            grpc_code: tonic::Code::Internal,
        },
        Fixture {
            name: "search against an unreachable database",
            scenario: Scenario::Search {
                project_id: project,
                query: "hello".to_string(),
                limit: None,
            },
            code: "registry_error",
            category: Category::Internal,
            rest_status: 500,
            grpc_code: tonic::Code::Internal,
        },
    ]
}

// ---------------------------------------------------------------------------
// Ungated: equivalent application semantics without any external dependency.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_invalid_input_fixture_reports_the_same_code_over_both_transports() {
    let mut harness = spawn_harness(lazy_service()).await;
    for fixture in invalid_input_fixtures() {
        assert_parity(&mut harness, &fixture).await;
    }
}

#[tokio::test]
async fn every_database_failure_fixture_reports_the_same_code_over_both_transports() {
    let mut harness = spawn_harness(lazy_service()).await;
    for fixture in database_failure_fixtures() {
        assert_parity(&mut harness, &fixture).await;
    }
}

#[tokio::test]
async fn readiness_reports_equivalent_semantics_with_transport_specific_status() {
    let mut harness = spawn_harness(lazy_service()).await;
    let client = reqwest::Client::new();

    // REST projects "not ready" onto 503 with a structured body; the status is
    // the transport's own representation, not part of the parity claim.
    let rest = client
        .get(format!("{}/health/ready", harness.rest))
        .send()
        .await
        .expect("rest readiness");
    assert_eq!(rest.status(), 503);
    let body: serde_json::Value = rest.json().await.expect("json body");
    assert_eq!(body["status"], serde_json::json!("unavailable"));
    assert_eq!(body["ready"], serde_json::json!(false));
    let rest_checks = body["checks"].as_array().expect("checks array");

    // gRPC always answers OK and carries the same report in the payload,
    // because a 503 would lose the structured per-check detail (§7.4).
    let report = harness
        .grpc
        .get_readiness(pb::GetReadinessRequest {})
        .await
        .expect("readiness call")
        .into_inner();
    assert!(!report.ready, "an unreachable database cannot report ready");

    // Equivalent application semantics: the same checks, in the same order,
    // with the same availability.
    assert_eq!(report.checks.len(), rest_checks.len());
    for (check, rest_check) in report.checks.iter().zip(rest_checks) {
        let rest_available = rest_check["status"] == serde_json::json!("ok");
        assert_eq!(check.name, rest_check["name"].as_str().expect("name"));
        assert_eq!(check.available, rest_available, "{}", check.name);
    }

    // PostgreSQL is the dependency that is down in both projections.
    let postgres = report
        .checks
        .iter()
        .find(|check| check.name == "postgres")
        .expect("postgres check");
    assert!(!postgres.available);
    assert_eq!(rest_checks[0]["name"], serde_json::json!("postgres"));
    assert_eq!(rest_checks[0]["status"], serde_json::json!("unavailable"));
}

// ---------------------------------------------------------------------------
// Gated: the projections that need a real database.
// ---------------------------------------------------------------------------

/// The projects one gated test created, and the pool that removes them.
///
/// Cleanup is driven by [`run_gated`] rather than by `Drop`, so it can await:
/// every id is recorded the moment its project is created, and the wrapper
/// deletes exactly those rows whether the body completed, returned early, or
/// panicked. Cloning shares the recorded ids, so the body can own a tracker
/// while the wrapper keeps the authoritative one.
#[derive(Clone)]
struct ProjectTracker {
    url: String,
    pool: sqlx::PgPool,
    created: Arc<Mutex<Vec<Uuid>>>,
}

impl ProjectTracker {
    async fn connect(url: &str) -> Self {
        Self {
            url: url.to_string(),
            pool: sqlx::PgPool::connect(url).await.expect("cleanup pool"),
            created: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Record a project this test created, so cleanup can remove it.
    fn track(&self, id: Uuid) {
        self.created.lock().expect("created lock").push(id);
    }

    /// Delete only the projects this test created.
    ///
    /// Failures are returned rather than raised: a cleanup problem must never
    /// replace the test's own result.
    async fn cleanup(&self) -> Vec<String> {
        let ids: Vec<Uuid> = self.created.lock().expect("created lock").clone();
        let mut failures = Vec::new();
        for id in ids {
            if let Err(error) = sqlx::query("DELETE FROM projects WHERE id = $1")
                .bind(id)
                .execute(&self.pool)
                .await
            {
                failures.push(format!("project {id}: {error}"));
            }
        }
        failures
    }
}

/// Run one gated conformance body, then delete every project it created.
///
/// The body runs as a task so an assertion failure inside it surfaces as a
/// `JoinError` instead of unwinding past the cleanup. Cleanup then runs
/// unconditionally; cleanup failures are reported and only fail the test when
/// the body itself passed, so they never mask the original failure.
async fn run_gated<B, Fut>(body: B)
where
    B: FnOnce(ProjectTracker) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    let Some(url) = database_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_DATABASE_URL is not set");
        return;
    };
    let tracker = ProjectTracker::connect(&url).await;
    let outcome = tokio::spawn(body(tracker.clone())).await;
    let failures = tracker.cleanup().await;
    for failure in &failures {
        eprintln!("conformance cleanup failed: {failure}");
    }
    if let Err(error) = outcome {
        match error.try_into_panic() {
            Ok(payload) => std::panic::resume_unwind(payload),
            Err(error) => panic!("conformance body failed: {error}"),
        }
    }
    assert!(
        failures.is_empty(),
        "conformance cleanup failed: {}",
        failures.join("; ")
    );
}

#[tokio::test]
async fn not_found_and_conflict_failures_project_equivalently_over_both_transports() {
    run_gated(not_found_and_conflict_failures).await;
}

async fn not_found_and_conflict_failures(tracker: ProjectTracker) {
    let mut harness = spawn_harness(pg_service(&tracker.url).await).await;
    let client = reqwest::Client::new();

    // NotFound is the one category whose projection is unambiguous on both
    // transports; Conflict is the one the gRPC transport splits by code.
    let missing = Fixture {
        name: "unknown project",
        scenario: Scenario::GetProject {
            project_id: Uuid::now_v7().to_string(),
        },
        code: "project_not_found_error",
        category: Category::NotFound,
        rest_status: 404,
        grpc_code: tonic::Code::NotFound,
    };
    assert_parity(&mut harness, &missing).await;

    let slug = format!("conformance-{}", Uuid::now_v7().simple());
    let created = client
        .post(format!("{}/projects", harness.rest))
        .json(&serde_json::json!({
            "slug": slug,
            "display_name": "Conformance",
            "description": null,
        }))
        .send()
        .await
        .expect("create project");
    assert_eq!(created.status(), 201);
    let body: serde_json::Value = created.json().await.expect("json body");
    let project_id =
        Uuid::parse_str(body["project"]["id"].as_str().expect("project id")).expect("project uuid");
    tracker.track(project_id);

    // Registering the same slug again is a uniqueness conflict: 409 over REST,
    // ALREADY_EXISTS over gRPC, and the same stable code on both.
    let conflict = Fixture {
        name: "duplicate project slug",
        scenario: Scenario::CreateProject { slug: slug.clone() },
        code: "project_slug_conflict_error",
        category: Category::Conflict,
        rest_status: 409,
        grpc_code: tonic::Code::AlreadyExists,
    };
    assert_parity(&mut harness, &conflict).await;
}

#[tokio::test]
async fn a_project_created_over_one_transport_is_readable_over_the_other() {
    run_gated(cross_transport_round_trip).await;
}

async fn cross_transport_round_trip(tracker: ProjectTracker) {
    let mut harness = spawn_harness(pg_service(&tracker.url).await).await;
    let client = reqwest::Client::new();

    // Created over gRPC, read back over REST.
    let grpc_slug = format!("conformance-grpc-{}", Uuid::now_v7().simple());
    let created = harness
        .grpc
        .create_project(pb::CreateProjectRequest {
            slug: grpc_slug.clone(),
            display_name: "gRPC Conformance".to_string(),
            description: None,
        })
        .await
        .expect("create over grpc")
        .into_inner();
    tracker.track(Uuid::parse_str(&created.id).expect("project uuid"));
    assert_eq!(created.slug, grpc_slug);

    let fetched = client
        .get(format!("{}/projects/{}", harness.rest, created.id))
        .send()
        .await
        .expect("rest get");
    assert_eq!(fetched.status(), 200);
    let body: serde_json::Value = fetched.json().await.expect("json body");
    assert_eq!(body["project"]["id"], serde_json::json!(created.id));
    assert_eq!(body["project"]["slug"], serde_json::json!(grpc_slug));

    // Created over REST, read back over gRPC.
    let rest_slug = format!("conformance-rest-{}", Uuid::now_v7().simple());
    let created_rest = client
        .post(format!("{}/projects", harness.rest))
        .json(&serde_json::json!({
            "slug": rest_slug,
            "display_name": "REST Conformance",
            "description": null,
        }))
        .send()
        .await
        .expect("rest create");
    assert_eq!(created_rest.status(), 201);
    let body: serde_json::Value = created_rest.json().await.expect("json body");
    let rest_project_id = body["project"]["id"]
        .as_str()
        .expect("project id")
        .to_string();
    tracker.track(Uuid::parse_str(&rest_project_id).expect("project uuid"));

    let fetched_grpc = harness
        .grpc
        .get_project(pb::GetProjectRequest {
            project_id: rest_project_id.clone(),
        })
        .await
        .expect("grpc get")
        .into_inner();
    assert_eq!(fetched_grpc.id, rest_project_id);
    assert_eq!(fetched_grpc.slug, rest_slug);

    // Both list projections carry both projects: the same application state,
    // projected onto two wire shapes.
    let listed = client
        .get(format!("{}/projects", harness.rest))
        .send()
        .await
        .expect("rest list")
        .json::<serde_json::Value>()
        .await
        .expect("json body");
    let projects = listed["projects"].as_array().expect("projects array");
    assert!(
        projects
            .iter()
            .any(|project| project["id"] == serde_json::json!(created.id)),
        "the gRPC-created project must appear in the REST listing"
    );
    assert!(
        projects
            .iter()
            .any(|project| project["id"] == serde_json::json!(rest_project_id)),
        "the REST-created project must appear in the REST listing"
    );

    let grpc_list = harness
        .grpc
        .list_projects(pb::ListProjectsRequest {})
        .await
        .expect("grpc list")
        .into_inner();
    assert!(
        grpc_list
            .projects
            .iter()
            .any(|project| project.id == created.id),
        "the gRPC-created project must appear in the gRPC listing"
    );
    assert!(
        grpc_list
            .projects
            .iter()
            .any(|project| project.id == rest_project_id),
        "the REST-created project must appear in the gRPC listing"
    );
}
