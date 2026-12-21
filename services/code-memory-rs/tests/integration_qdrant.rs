//! Live Qdrant integration tests.
//!
//! Gated on `CODE_MEMORY_TEST_QDRANT_URL` and `CODE_MEMORY_TEST_QDRANT_API_KEY`.
//! Without those variables every test is skipped, so the suite runs offline and
//! only the live environment exercises the provider.

mod common;

use std::collections::BTreeMap;

use reqwest::{Client, Method};
use serde_json::json;

use code_memory_rs::config::Settings;
use code_memory_rs::contract::{Distance, VectorStoreBackend};
use code_memory_rs::factory::{create_backend, validate_qualification};
use code_memory_rs::qdrant::{BACKEND, CLIENT_VERSION, QdrantBackend};
use code_memory_rs::qualification::version_in_range;

use common::{
    CONFORMANCE_COLLECTION, MockBackend, contract_conformance, poll_until, visibility_conformance,
};

fn valid_env() -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "DATABASE_URL".to_string(),
            "postgresql://user:password@localhost:5432/code_memory".to_string(),
        ),
        (
            "REDIS_URL".to_string(),
            "redis://localhost:6379/0".to_string(),
        ),
        (
            "QDRANT_URL".to_string(),
            "http://localhost:6333".to_string(),
        ),
        (
            "EMBEDDING_BASE_URL".to_string(),
            "http://localhost:8080/v1".to_string(),
        ),
    ])
}

fn qdrant_url() -> Option<String> {
    std::env::var("CODE_MEMORY_TEST_QDRANT_URL").ok()
}

fn qdrant_api_key() -> Option<String> {
    std::env::var("CODE_MEMORY_TEST_QDRANT_API_KEY")
        .ok()
        .filter(|v| !v.trim().is_empty())
}

fn test_backend(collection: &str) -> Option<QdrantBackend> {
    let url = qdrant_url()?;
    Some(
        QdrantBackend::new(
            &url,
            qdrant_api_key().as_deref(),
            vec![collection.to_string()],
        )
        .expect("adapter construction must not fail"),
    )
}

/// Remove the conformance collection so repeated runs are independent.
async fn drop_collection(url: &str, api_key: Option<&str>, name: &str) {
    let client = Client::new();
    let mut request = client.request(
        Method::DELETE,
        format!("{}/collections/{}", url.trim_end_matches('/'), name),
    );
    if let Some(api_key) = api_key {
        request = request.header("api-key", api_key);
    }
    let _ = request.send().await;
}

#[tokio::test]
async fn qdrant_satisfies_the_mandatory_contract() {
    let Some(url) = qdrant_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_QDRANT_URL is not set");
        return;
    };
    let api_key = qdrant_api_key();
    let collection = "rs_conformance_contract";
    let backend = test_backend(collection).expect("test backend");

    drop_collection(&url, api_key.as_deref(), collection).await;
    contract_conformance(&backend, collection).await.unwrap();
    backend.close().await.unwrap();
    drop_collection(&url, api_key.as_deref(), collection).await;
}

#[tokio::test]
async fn qdrant_reports_eventual_visibility_in_both_directions() {
    let Some(url) = qdrant_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_QDRANT_URL is not set");
        return;
    };
    let api_key = qdrant_api_key();
    let collection = "rs_conformance_visibility";
    let backend = test_backend(collection).expect("test backend");

    drop_collection(&url, api_key.as_deref(), collection).await;
    backend
        .ensure_collection(collection, common::CONFORMANCE_DIMENSIONS, Distance::Cosine)
        .await
        .unwrap();

    visibility_conformance(&backend, collection).await.unwrap();
    backend.close().await.unwrap();
    drop_collection(&url, api_key.as_deref(), collection).await;
}

#[tokio::test]
async fn qdrant_discovers_its_server_version() {
    let Some(_url) = qdrant_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_QDRANT_URL is not set");
        return;
    };
    let backend = test_backend(CONFORMANCE_COLLECTION).expect("test backend");

    let version = backend.discover_server_version().await.unwrap();
    assert!(
        version_in_range(&version, ">=1.0.0,<2.0.0"),
        "the live provider must be inside the qualified range, got {}",
        version
    );
    backend.close().await.unwrap();
}

#[tokio::test]
async fn the_factory_qualifies_the_default_configuration() {
    let Some(url) = qdrant_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_QDRANT_URL is not set");
        return;
    };

    let mut env = valid_env();
    env.insert("QDRANT_URL".to_string(), url.clone());
    if let Some(api_key) = qdrant_api_key() {
        env.insert("QDRANT_API_KEY".to_string(), api_key);
    }
    let settings = Settings::parse(&env).unwrap();

    let created = create_backend(&settings).unwrap();
    assert_eq!(created.backend.name(), BACKEND);
    assert_eq!(created.qdrant.client_version(), CLIENT_VERSION);
    assert!(
        created
            .backend
            .capabilities()
            .missing_mandatory()
            .is_empty()
    );
    assert!(
        !created.tuning_report.applied,
        "compatibility mode must not claim applied tuning"
    );

    validate_qualification(&created.qdrant, &settings)
        .await
        .unwrap();

    created.backend.close().await.unwrap();
}

#[tokio::test]
async fn client_lifecycle_ownership_is_respected() {
    let Some(url) = qdrant_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_QDRANT_URL is not set");
        return;
    };
    let api_key = qdrant_api_key();

    let owned = test_backend(CONFORMANCE_COLLECTION).expect("owned backend");
    assert!(
        owned.owns_client(),
        "an owned adapter must report ownership"
    );
    owned.initialize().await.unwrap();
    owned.close().await.unwrap();
    owned.close().await.unwrap();
    assert_eq!(
        owned.close_count(),
        1,
        "an owned client must be closed exactly once"
    );

    let borrowed = QdrantBackend::with_client(
        Client::new(),
        &url,
        api_key.as_deref(),
        vec![CONFORMANCE_COLLECTION.to_string()],
    );
    assert!(
        !borrowed.owns_client(),
        "a borrowed adapter must not own its client"
    );
    borrowed.initialize().await.unwrap();
    borrowed.close().await.unwrap();
    assert_eq!(
        borrowed.close_count(),
        0,
        "close must not close a caller-owned client"
    );

    let wrapped = QdrantBackend::as_backend(
        Client::new(),
        &url,
        vec![CONFORMANCE_COLLECTION.to_string()],
    );
    assert_eq!(wrapped.name(), BACKEND);
    wrapped.close().await.unwrap();
}

#[tokio::test]
async fn the_scroll_cursor_is_opaque_to_callers() {
    let Some(url) = qdrant_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_QDRANT_URL is not set");
        return;
    };
    let api_key = qdrant_api_key();
    let collection = "rs_conformance_cursor";
    let backend = test_backend(collection).expect("test backend");

    drop_collection(&url, api_key.as_deref(), collection).await;
    backend
        .ensure_collection(collection, common::CONFORMANCE_DIMENSIONS, Distance::Cosine)
        .await
        .unwrap();

    let points: Vec<code_memory_rs::contract::VectorPoint> = (0..3)
        .map(|index| code_memory_rs::contract::VectorPoint {
            id: uuid::Uuid::new_v4(),
            vector: vec![index as f64, 0.0, 0.0],
            payload: serde_json::json!({"scope": "cursor"})
                .as_object()
                .cloned()
                .unwrap_or_default(),
        })
        .collect();
    backend.upsert(collection, &points).await.unwrap();

    // Plan §4.6: acknowledgement does not imply immediate visibility, so wait
    // for the upserted points to appear before scanning cursors.
    poll_until(|| async {
        let (page, _) = backend
            .scroll(collection, 1, None, false, false)
            .await
            .map_err(|error| error.kind().to_string())?;
        Ok((!page.is_empty()).then_some(()))
    })
    .await
    .expect("upserted points must become visible within the bounded window");

    let (page, cursor) = backend
        .scroll(collection, 1, None, false, false)
        .await
        .unwrap();
    assert_eq!(page.len(), 1);
    let Some(cursor) = cursor else {
        panic!("a non-exhausted scroll must return a continuation cursor");
    };
    assert!(
        !cursor.trim().is_empty(),
        "the cursor must be opaque but present"
    );

    let (second, _) = backend
        .scroll(collection, 1, Some(&cursor), false, false)
        .await
        .unwrap();
    assert_ne!(
        second.first().map(|point| point.id),
        page.first().map(|point| point.id),
        "the cursor must advance the scan"
    );

    backend.close().await.unwrap();
    drop_collection(&url, api_key.as_deref(), collection).await;
}

#[tokio::test]
async fn the_in_memory_reference_backend_still_conforms() {
    let backend = MockBackend::new(vec![CONFORMANCE_COLLECTION.to_string()]);
    contract_conformance(&backend, CONFORMANCE_COLLECTION)
        .await
        .unwrap();
    let _ = json!({"status": "ok"});
}
