//! Rust Core service entry point.
//!
//! Configuration is parsed and validated, the vector backend is constructed and
//! qualified, the three collections are ensured, PostgreSQL is connected and its
//! schema gate evaluated, and the process serves the application surface until a
//! termination signal arrives. The backend is closed exactly once, by the service
//! that owns it.
//!
//! Redis is check-only here, mirroring `database/redis.py`: it is constructed,
//! pinged, and closed. Rust Core never reads or writes it.

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use tracing::{error, info, warn};

use code_memory_rs::application::ApplicationService;
use code_memory_rs::config::{REQUIRED_EMBEDDING_DIMENSIONS, Settings};
use code_memory_rs::contract::Distance;
use code_memory_rs::embedding::OpenAiEmbeddingProvider;
use code_memory_rs::errors::VectorStoreError;
use code_memory_rs::factory::{create_backend, validate_qualification};
use code_memory_rs::pg::PgStore;
use code_memory_rs::transport::rest::handlers;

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

    let store = PgStore::connect(&settings.database_url)
        .await
        .map_err(|error| {
            VectorStoreError::backend_unavailable(format!("Database: {}", error), "database")
        })?;
    let diagnostic = store.schema().cached();
    if !diagnostic.compatible() {
        return Err(VectorStoreError::config(diagnostic.describe(), "schema"));
    }
    info!(revision = ?diagnostic.actual_revision, "Schema gate compatible");

    check_redis(&settings).await?;

    let embeddings = Arc::new(
        OpenAiEmbeddingProvider::new(
            &settings.embedding_base_url,
            &settings.embedding_model,
            settings.embedding_api_key.as_deref(),
            settings.embedding_dimensions,
        )
        .map_err(|error| VectorStoreError::backend_unavailable(error.to_string(), "embedding"))?,
    );
    info!(model = %settings.embedding_model, "Embedding provider constructed");

    let state = Arc::new(ApplicationService::new(
        store.pool().clone(),
        created.backend.clone(),
        embeddings,
        settings.clone(),
    ));

    let app = Router::new()
        .route("/health/live", get(handlers::health_live))
        .route("/health/ready", get(handlers::health_ready))
        .route(
            "/projects",
            post(handlers::project_create).get(handlers::project_list),
        )
        .route("/projects/{project_id}", get(handlers::project_get))
        .route(
            "/projects/{project_id}/repositories",
            post(handlers::repository_register).get(handlers::repository_list),
        )
        .route(
            "/projects/{project_id}/repositories/{repository_id}",
            get(handlers::repository_get),
        )
        .route(
            "/projects/{project_id}/repositories/{repository_id}/index",
            post(handlers::repository_index),
        )
        .route("/projects/{project_id}/search", post(handlers::code_search))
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

/// Redis is a liveness dependency only. It is checked and closed, never used.
async fn check_redis(settings: &Settings) -> Result<(), VectorStoreError> {
    match tokio::net::TcpStream::connect(redis_addr(&settings.redis_url)).await {
        Ok(_) => {
            info!("Redis reachable");
            Ok(())
        }
        Err(error) => {
            warn!(%error, "Redis unreachable; it is check-only and non-fatal");
            Ok(())
        }
    }
}

fn redis_addr(url: &str) -> &str {
    url.trim_start_matches("redis://")
        .trim_start_matches("rediss://")
        .split('/')
        .next()
        .unwrap_or(url)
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
