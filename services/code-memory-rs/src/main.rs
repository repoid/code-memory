//! Rust Core service entry point.
//!
//! Configuration is parsed and validated, the backend is constructed and
//! qualified, collections are ensured, and the process serves health endpoints
//! until a termination signal arrives. The backend is closed exactly once, by the
//! service that owns it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::get;
use serde_json::{Value, json};
use tracing::{error, info, warn};

use code_memory_rs::config::{REQUIRED_EMBEDDING_DIMENSIONS, Settings};
use code_memory_rs::contract::{Distance, VectorStoreBackend};
use code_memory_rs::errors::VectorStoreError;
use code_memory_rs::factory::{create_backend, validate_qualification};

struct AppState {
    backend: Arc<dyn VectorStoreBackend>,
    qualified: Arc<AtomicBool>,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    if let Err(error) = run().await {
        error!(kind = error.kind(), %error, "Rust Core failed to start");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), VectorStoreError> {
    let settings = Settings::from_env()?;
    info!(
        backend = %settings.vector_backend,
        config_mode = settings.vector_config_mode.as_str(),
        listen = %settings.listen_addr(),
        "Configuration validated"
    );

    let created = create_backend(&settings)?;
    info!(
        backend = created.backend.name(),
        capabilities = ?created.backend.capabilities().mandatory(),
        "Backend constructed"
    );

    created.backend.initialize().await?;
    validate_qualification(&created.qdrant, &settings).await?;

    for collection in settings.collections() {
        let created_flag = created
            .backend
            .ensure_collection(&collection, REQUIRED_EMBEDDING_DIMENSIONS, Distance::Cosine)
            .await?;
        info!(collection = %collection, created = created_flag, "Collection ensured");
    }

    let state = Arc::new(AppState {
        backend: created.backend.clone(),
        qualified: Arc::new(AtomicBool::new(true)),
    });

    let app = Router::new()
        .route("/health/live", get(liveness))
        .route("/health/ready", get(readiness))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(settings.listen_addr())
        .await
        .map_err(|error| {
            VectorStoreError::backend_unavailable(format!("Listen failed: {}", error), "listen")
        })?;
    info!(addr = %settings.listen_addr(), "Rust Core listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|error| {
            VectorStoreError::backend_unavailable(format!("Serve failed: {}", error), "serve")
        })?;

    created.backend.close().await?;
    info!("Rust Core stopped");
    Ok(())
}

async fn liveness() -> impl IntoResponse {
    (StatusCode::OK, Json(json!({"status": "ok"})))
}

async fn readiness(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    match state.backend.health().await {
        Ok(report) => (
            StatusCode::OK,
            Json(json!({
                "status": "ok",
                "qualified": state.qualified.load(Ordering::Acquire),
                "backend": state.backend.name(),
                "collections": report.collections,
            })),
        ),
        Err(error) => {
            warn!(kind = error.kind(), %error, "Readiness check failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "status": "unavailable",
                    "qualified": state.qualified.load(Ordering::Acquire),
                    "backend": state.backend.name(),
                    "kind": error.kind(),
                    "message": error.to_string(),
                    "context": error.context(),
                })),
            )
        }
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if tokio::signal::ctrl_c().await.is_ok() {
            info!("Ctrl-C received");
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
                info!("SIGTERM received");
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>().await;

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

/// Placeholder so the unused-import lint does not fire on the value type.
#[allow(dead_code)]
fn _assert_value(_: Value) {}
