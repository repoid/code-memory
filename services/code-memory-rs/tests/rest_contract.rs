//! REST contract tests (P4b).
//!
//! These tests pin the REST transport to the checked-in OpenAPI 3.1 document
//! and to the wire contract documented in the architecture spec. Three tiers:
//!
//! * Structural — the OpenAPI document is well-formed, every `$ref` resolves,
//!   path placeholders are declared, and the route table it describes matches
//!   the canonical route list. No server involved.
//! * Behavioral (ungated) — the production router matches the spec's route
//!   table in both directions, undocumented routes are not served, application
//!   errors render the exact `{status,error_code,message}` body, and Axum's
//!   framework rejections render their documented plain-text bodies.
//! * Gated (`CODE_MEMORY_TEST_DATABASE_URL`) — a success-path response carries
//!   exactly the keys the spec declares, in both directions.
//!
//! The harness doubles (`MockBackend`, `StubEmbeddings`) come from `common`, so
//! no parallel test framework is introduced.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use common::{MockBackend, StubEmbeddings};
use serde_json::{Value, json};
use uuid::Uuid;

use code_memory_rs::application::service::ApplicationService;
use code_memory_rs::config::Settings;
use code_memory_rs::transport::rest;

/// The OpenAPI document under test, embedded at compile time so the tests
/// validate the exact file that ships.
const SPEC: &str = include_str!("../openapi/code-memory-rest.openapi.json");

/// The canonical route table: 8 paths, 10 operations. This is the single source
/// of truth the spec is compared against and the router is probed with.
const CANONICAL_ROUTES: &[(&str, &str)] = &[
    ("GET", "/health/live"),
    ("GET", "/health/ready"),
    ("POST", "/projects"),
    ("GET", "/projects"),
    ("GET", "/projects/{project_id}"),
    ("POST", "/projects/{project_id}/repositories"),
    ("GET", "/projects/{project_id}/repositories"),
    ("GET", "/projects/{project_id}/repositories/{repository_id}"),
    (
        "POST",
        "/projects/{project_id}/repositories/{repository_id}/index",
    ),
    ("POST", "/projects/{project_id}/search"),
];

const HTTP_METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

// ---------------------------------------------------------------------------
// Harness helpers (mirrors application.rs; each integration test is its own
// crate, so the helpers are local).
// ---------------------------------------------------------------------------

fn database_url() -> Option<String> {
    std::env::var("CODE_MEMORY_TEST_DATABASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
}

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
/// paths run without a database. The short acquire timeout keeps the
/// DB-touching parity probes fast.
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

fn spec() -> Value {
    serde_json::from_str(SPEC).expect("the OpenAPI document must parse as JSON")
}

// ---------------------------------------------------------------------------
// Spec navigation helpers.
// ---------------------------------------------------------------------------

fn collect_refs(node: &Value, out: &mut Vec<String>) {
    match node {
        Value::Object(map) => {
            for (key, value) in map {
                if key == "$ref" {
                    if let Some(reference) = value.as_str() {
                        out.push(reference.to_string());
                    }
                } else {
                    collect_refs(value, out);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_refs(item, out);
            }
        }
        _ => {}
    }
}

fn resolve_pointer(spec: &Value, reference: &str) -> Option<Value> {
    let pointer = reference.strip_prefix('#')?;
    spec.pointer(pointer).cloned()
}

/// Follow `$ref` chains to the final node. Returns an owned value for test
/// ergonomics; the chain depth is bounded to avoid pathological documents.
fn deref(spec: &Value, node: &Value) -> Value {
    let mut current = node.clone();
    for _ in 0..20 {
        let Some(reference) = current.get("$ref").and_then(|value| value.as_str()) else {
            break;
        };
        match resolve_pointer(spec, reference) {
            Some(resolved) => current = resolved,
            None => break,
        }
    }
    current
}

fn placeholders(path: &str) -> BTreeSet<String> {
    path.split('/')
        .filter(|segment| segment.starts_with('{') && segment.ends_with('}'))
        .map(|segment| segment[1..segment.len() - 1].to_string())
        .collect()
}

fn routes_from_spec(spec: &Value) -> BTreeSet<(String, String)> {
    let mut routes = BTreeSet::new();
    if let Some(paths) = spec["paths"].as_object() {
        for (path, item) in paths {
            if let Some(item) = item.as_object() {
                for method in HTTP_METHODS {
                    if item.get(method).is_some() {
                        routes.insert((method.to_uppercase(), path.clone()));
                    }
                }
            }
        }
    }
    routes
}

// ---------------------------------------------------------------------------
// Structural: the OpenAPI document itself.
// ---------------------------------------------------------------------------

#[test]
fn openapi_document_is_well_formed() {
    let spec = spec();
    assert_eq!(spec["openapi"], json!("3.1.0"), "must target OpenAPI 3.1");
    assert!(
        spec["info"]["title"].as_str().is_some(),
        "info.title is required"
    );
    assert!(
        spec["info"]["version"].as_str().is_some(),
        "info.version is required"
    );

    let paths = spec["paths"].as_object().expect("paths must be an object");
    assert!(!paths.is_empty(), "the route table must not be empty");

    let mut operation_ids = BTreeSet::new();
    for (path, item) in paths {
        let item = item
            .as_object()
            .unwrap_or_else(|| panic!("path {path} must be an object"));
        for method in HTTP_METHODS {
            let Some(op) = item.get(method) else {
                continue;
            };
            let op = op
                .as_object()
                .unwrap_or_else(|| panic!("{method} {path} must be an object"));
            let id = op["operationId"]
                .as_str()
                .unwrap_or_else(|| panic!("{method} {path} must declare an operationId"));
            assert!(
                operation_ids.insert(id.to_string()),
                "operationId {id} must be unique"
            );
            assert!(
                op["responses"].as_object().is_some_and(|r| !r.is_empty()),
                "{method} {path} must declare responses"
            );
            assert!(
                op["tags"].as_array().is_some_and(|t| !t.is_empty()),
                "{method} {path} must declare tags"
            );
        }
    }
    assert_eq!(
        operation_ids.len(),
        CANONICAL_ROUTES.len(),
        "operation count must match the canonical route table"
    );
}

#[test]
fn every_ref_in_the_spec_resolves() {
    let spec = spec();
    let mut refs = Vec::new();
    collect_refs(&spec, &mut refs);
    assert!(!refs.is_empty(), "the spec should contain $refs");
    for reference in &refs {
        assert!(
            resolve_pointer(&spec, reference).is_some(),
            "unresolved $ref: {reference}"
        );
    }
}

#[test]
fn path_parameters_are_declared_for_every_placeholder() {
    let spec = spec();
    let paths = spec["paths"].as_object().expect("paths");
    for (path, item) in paths {
        let used = placeholders(path);
        let mut declared = BTreeSet::new();
        if let Some(params) = item.get("parameters").and_then(|v| v.as_array()) {
            for param in params {
                let resolved = match param.get("$ref").and_then(|v| v.as_str()) {
                    Some(reference) => resolve_pointer(&spec, reference)
                        .unwrap_or_else(|| panic!("parameter $ref {reference} must resolve")),
                    None => param.clone(),
                };
                assert_eq!(
                    resolved["in"],
                    json!("path"),
                    "parameter on {path} must be a path parameter"
                );
                assert_eq!(
                    resolved["required"],
                    json!(true),
                    "path parameter on {path} must be required"
                );
                let name = resolved["name"].as_str().expect("parameter name");
                declared.insert(name.to_string());
            }
        }
        assert_eq!(
            used, declared,
            "path {path}: placeholders must match the declared path parameters"
        );
    }
}

#[test]
fn spec_route_table_matches_the_canonical_route_table() {
    let spec = spec();
    let documented = routes_from_spec(&spec);
    let canonical: BTreeSet<(String, String)> = CANONICAL_ROUTES
        .iter()
        .map(|(method, path)| ((*method).to_string(), (*path).to_string()))
        .collect();
    assert_eq!(
        documented, canonical,
        "the spec's paths and methods must match the canonical route table exactly"
    );
}

// ---------------------------------------------------------------------------
// Behavioral (ungated): the production router against the spec.
// ---------------------------------------------------------------------------

fn substitute(path: &str) -> String {
    path.replace("{project_id}", "not-a-uuid")
        .replace("{repository_id}", "not-a-uuid")
}

/// A request body that reaches the handler and fails fast on validation, so the
/// probe proves the route is registered without depending on a database.
fn probe_body(method: &str, path: &str) -> Option<Value> {
    match (method, path) {
        ("POST", "/projects") => Some(json!({"slug": "X", "display_name": "x"})),
        ("POST", "/projects/{project_id}/repositories") => {
            Some(json!({"remote_url": "https://example.com/x.git"}))
        }
        ("POST", "/projects/{project_id}/repositories/{repository_id}/index") => Some(json!({})),
        ("POST", "/projects/{project_id}/search") => Some(json!({"query": "hello"})),
        _ => None,
    }
}

#[tokio::test]
async fn production_router_matches_the_spec_route_table() {
    let base = spawn_router(lazy_service()).await;
    let client = reqwest::Client::new();

    for &(method, path) in CANONICAL_ROUTES {
        let url = format!("{}{}", base, substitute(path));
        let request = match method {
            "GET" => client.get(&url),
            "POST" => client.post(&url),
            other => unreachable!("canonical routes only use GET and POST, got {other}"),
        };
        let request = match probe_body(method, path) {
            Some(body) => request.json(&body),
            None => request,
        };
        let response = request.send().await.unwrap();
        assert_ne!(
            response.status(),
            reqwest::StatusCode::NOT_FOUND,
            "{method} {path} must be a registered route, not a routing miss"
        );
    }
}

#[tokio::test]
async fn undocumented_routes_are_not_served() {
    let base = spawn_router(lazy_service()).await;
    let client = reqwest::Client::new();

    // A path that is not in the route table is a routing miss.
    let missing = client
        .get(format!("{base}/nope"))
        .send()
        .await
        .expect("request");
    assert_eq!(
        missing.status(),
        reqwest::StatusCode::NOT_FOUND,
        "an unregistered path must be a routing miss"
    );

    // A registered path with an undocumented method is not allowed.
    let wrong_method = client
        .post(format!("{base}/health/live"))
        .send()
        .await
        .expect("request");
    assert_eq!(
        wrong_method.status(),
        reqwest::StatusCode::METHOD_NOT_ALLOWED,
        "POST on a GET-only route must be rejected"
    );
}

fn assert_error_body(body: &Value, expected_code: &str) {
    let keys: BTreeSet<String> = body
        .as_object()
        .expect("error body must be an object")
        .keys()
        .cloned()
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from([
            "status".to_string(),
            "error_code".to_string(),
            "message".to_string()
        ]),
        "the error body must carry exactly status, error_code, and message"
    );
    assert_eq!(body["status"], json!("error"));
    assert_eq!(body["error_code"], json!(expected_code));
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty()),
        "the error message must be present and non-empty"
    );
}

#[tokio::test]
async fn application_errors_render_the_structured_body() {
    let base = spawn_router(lazy_service()).await;
    let client = reqwest::Client::new();

    // An application validation failure renders the exact error body contract.
    let search = client
        .post(format!("{base}/projects/{}/search", Uuid::now_v7()))
        .json(&json!({"query": ""}))
        .send()
        .await
        .expect("request");
    assert_eq!(search.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
    let body: Value = search.json().await.expect("json body");
    assert_error_body(&body, "invalid_search_query_error");

    // An unparseable identifier is rejected before any use case runs.
    let bad_id = client
        .post(format!("{base}/projects/not-a-uuid/search"))
        .json(&json!({"query": "hello"}))
        .send()
        .await
        .expect("request");
    assert_eq!(bad_id.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
    let body: Value = bad_id.json().await.expect("json body");
    assert_error_body(&body, "tool_input_error");
}

#[tokio::test]
async fn framework_rejections_render_their_documented_bodies() {
    let base = spawn_router(lazy_service()).await;
    let client = reqwest::Client::new();

    // 400: the body is not syntactically valid JSON.
    let syntax = client
        .post(format!("{base}/projects"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body("{not valid json")
        .send()
        .await
        .expect("request");
    assert_eq!(syntax.status(), reqwest::StatusCode::BAD_REQUEST);
    let text = syntax.text().await.expect("text body");
    assert!(
        text.starts_with("Failed to parse the request body as JSON: "),
        "unexpected 400 body: {text:?}"
    );

    // 422: the body is valid JSON but does not fit the target type.
    let data = client
        .post(format!("{base}/projects"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body("{}")
        .send()
        .await
        .expect("request");
    assert_eq!(data.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
    let text = data.text().await.expect("text body");
    assert!(
        text.starts_with("Failed to deserialize the JSON body into the target type: "),
        "unexpected 422 body: {text:?}"
    );

    // 415: the request does not carry a JSON content type.
    let missing = client
        .post(format!("{base}/projects"))
        .header(reqwest::header::CONTENT_TYPE, "text/plain")
        .body("{}")
        .send()
        .await
        .expect("request");
    assert_eq!(
        missing.status(),
        reqwest::StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    let text = missing.text().await.expect("text body");
    assert_eq!(
        text, "Expected request with `Content-Type: application/json`",
        "the 415 body is a fixed string"
    );
}

/// An operation is body-bearing exactly when it declares a `400` or `415`
/// response: those statuses can only be produced by Axum parsing the request
/// body, so an operation that declares them must accept a JSON body. This is
/// the same set the behavioral probes below exercise.
const BODY_BEARING_OPERATIONS: &[(&str, &str)] = &[
    ("post", "/projects"),
    ("post", "/projects/{project_id}/repositories"),
    (
        "post",
        "/projects/{project_id}/repositories/{repository_id}/index",
    ),
    ("post", "/projects/{project_id}/search"),
];

#[test]
fn framework_rejection_responses_declare_their_media_types() {
    let spec = spec();
    let paths = spec["paths"].as_object().expect("paths");

    let mut body_bearing: BTreeSet<String> = BTreeSet::new();
    let mut checked_400 = 0;
    let mut checked_415 = 0;
    let mut checked_422_body = 0;
    let mut checked_422_without_body = 0;

    for (path, item) in paths {
        let item = item.as_object().unwrap_or_else(|| panic!("path {path}"));
        for method in HTTP_METHODS {
            let Some(op) = item.get(method) else {
                continue;
            };
            let responses = op["responses"]
                .as_object()
                .unwrap_or_else(|| panic!("{method} {path} responses"));
            let is_body_bearing = responses.contains_key("400") || responses.contains_key("415");
            if is_body_bearing {
                body_bearing.insert(format!("{method} {path}"));
            }

            // 400 and 415 are framework rejections: they must declare exactly
            // one media type, `text/plain`, whose schema is a plain string.
            for status in ["400", "415"] {
                let Some(response) = responses.get(status) else {
                    continue;
                };
                let resolved = deref(&spec, response);
                let label = format!("{status} {method} {path}");
                let content = resolved["content"]
                    .as_object()
                    .unwrap_or_else(|| panic!("{label} must declare content"));
                assert_eq!(
                    content.len(),
                    1,
                    "{label} must declare only text/plain, got {:?}",
                    content.keys().collect::<Vec<_>>()
                );
                let plain = content
                    .get("text/plain")
                    .unwrap_or_else(|| panic!("{label} must declare text/plain"));
                let schema = deref(&spec, &plain["schema"]);
                assert_eq!(
                    schema["type"],
                    json!("string"),
                    "{label} schema must be a plain string"
                );
                if status == "400" {
                    assert!(
                        schema["pattern"].as_str().is_some(),
                        "the 400 string schema must constrain the rejection prefix"
                    );
                    checked_400 += 1;
                } else {
                    assert!(
                        schema["enum"]
                            .as_array()
                            .is_some_and(|values| !values.is_empty()),
                        "the 415 string schema must pin the fixed rejection string"
                    );
                    checked_415 += 1;
                }
            }

            // 422 is the application JSON error on every operation; a
            // body-bearing operation additionally declares the plain-text Axum
            // `JsonDataError` body. An operation without a request body cannot
            // produce that plain-text 422, so it declares JSON only.
            if let Some(response) = responses.get("422") {
                let resolved = deref(&spec, response);
                let label = format!("422 {method} {path}");
                let content = resolved["content"]
                    .as_object()
                    .unwrap_or_else(|| panic!("{label} must declare content"));
                assert!(
                    content.contains_key("application/json"),
                    "{label} must declare application/json"
                );
                if is_body_bearing {
                    let plain = content.get("text/plain").unwrap_or_else(|| {
                        panic!("body-bearing {label} must also declare text/plain")
                    });
                    let schema = deref(&spec, &plain["schema"]);
                    assert_eq!(
                        schema["type"],
                        json!("string"),
                        "the {label} text/plain schema must be a plain string"
                    );
                    checked_422_body += 1;
                } else {
                    assert!(
                        !content.contains_key("text/plain"),
                        "an operation without a request body must not declare a text/plain 422"
                    );
                    checked_422_without_body += 1;
                }
            }
        }
    }

    let expected_body_bearing: BTreeSet<String> = BODY_BEARING_OPERATIONS
        .iter()
        .map(|(method, path)| format!("{method} {path}"))
        .collect();
    assert_eq!(
        body_bearing, expected_body_bearing,
        "the body-bearing operation set must be exactly the four POST endpoints"
    );
    assert_eq!(checked_400, 4, "expected four 400 responses");
    assert_eq!(checked_415, 4, "expected four 415 responses");
    assert_eq!(
        checked_422_body, 4,
        "expected four body-bearing 422 responses"
    );
    assert_eq!(
        checked_422_without_body, 3,
        "expected three body-less 422 responses"
    );
}

fn assert_plain_text_content_type(response: &reqwest::Response, label: &str) {
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_else(|| panic!("{label} must declare a Content-Type"));
    assert!(
        content_type.starts_with("text/plain"),
        "{label} must render plain text, got {content_type:?}"
    );
}

#[tokio::test]
async fn framework_rejections_carry_their_documented_content_type() {
    let base = spawn_router(lazy_service()).await;
    let client = reqwest::Client::new();

    for &(_, path) in BODY_BEARING_OPERATIONS {
        let url = format!("{}{}", base, substitute(path));

        // 400: malformed JSON sent with a JSON content type. Axum's
        // `JsonSyntaxError` renders plain text, matching the spec declaration.
        let syntax = client
            .post(&url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body("{not valid json")
            .send()
            .await
            .expect("request");
        assert_eq!(
            syntax.status(),
            reqwest::StatusCode::BAD_REQUEST,
            "POST {path} with malformed JSON must be a 400"
        );
        assert_plain_text_content_type(&syntax, &format!("400 POST {path}"));
        let text = syntax.text().await.expect("text body");
        assert!(
            text.starts_with("Failed to parse the request body as JSON: "),
            "unexpected 400 body for POST {path}: {text:?}"
        );

        // 415: a non-JSON content type. Axum's `MissingJsonContentType` renders
        // plain text with a fixed string, matching the spec declaration.
        let missing = client
            .post(&url)
            .header(reqwest::header::CONTENT_TYPE, "text/plain")
            .body("{}")
            .send()
            .await
            .expect("request");
        assert_eq!(
            missing.status(),
            reqwest::StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "POST {path} with a non-JSON content type must be a 415"
        );
        assert_plain_text_content_type(&missing, &format!("415 POST {path}"));
        let text = missing.text().await.expect("text body");
        assert_eq!(
            text, "Expected request with `Content-Type: application/json`",
            "the 415 body is a fixed string for POST {path}"
        );
    }
}

// ---------------------------------------------------------------------------
// Gated: success-path responses against the spec's declared key sets.
// ---------------------------------------------------------------------------

fn assert_key_set_matches(value: &Value, schema: &Value) {
    let properties = schema["properties"]
        .as_object()
        .expect("schema must declare properties");
    let declared: BTreeSet<String> = properties.keys().cloned().collect();
    let actual: BTreeSet<String> = value
        .as_object()
        .expect("response value must be an object")
        .keys()
        .cloned()
        .collect();
    assert_eq!(
        actual, declared,
        "response keys must match the schema properties in both directions"
    );
    if let Some(required) = schema["required"].as_array() {
        for key in required {
            let key = key.as_str().expect("required key must be a string");
            assert!(
                actual.contains(key),
                "required key {key} must be present in the response"
            );
        }
    }
}

#[tokio::test]
async fn success_responses_carry_exactly_the_documented_keys() {
    let Some(url) = database_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_DATABASE_URL is not set");
        return;
    };
    let base = spawn_router(pg_service(&url).await).await;
    let client = reqwest::Client::new();
    let slug = format!("contract-{}", Uuid::now_v7().simple());

    let created = client
        .post(format!("{base}/projects"))
        .json(&json!({
            "slug": slug,
            "display_name": "Contract Test",
            "description": null
        }))
        .send()
        .await
        .expect("request");
    assert_eq!(created.status(), reqwest::StatusCode::CREATED);
    let body: Value = created.json().await.expect("json body");

    let spec = spec();
    let envelope =
        resolve_pointer(&spec, "#/components/schemas/ProjectEnvelope").expect("ProjectEnvelope");
    assert_key_set_matches(&body, &envelope);

    let project = body["project"]
        .as_object()
        .cloned()
        .map(Value::Object)
        .expect("project object");
    let project_schema = resolve_pointer(&spec, "#/components/schemas/Project").expect("Project");
    assert_key_set_matches(&project, &project_schema);

    let project_id = body["project"]["id"]
        .as_str()
        .expect("project id")
        .to_string();
    let cleanup = sqlx::PgPool::connect(&url).await.expect("cleanup pool");
    sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(Uuid::parse_str(&project_id).expect("uuid"))
        .execute(&cleanup)
        .await
        .expect("project cleaned up");
}
