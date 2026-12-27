//! Rust Core service entry point.
//!
//! Configuration is parsed and validated, the vector backend is constructed and
//! qualified, the three collections are ensured, PostgreSQL is connected and its
//! schema gate evaluated, and the process serves the application surface over
//! both transports — the REST transport (HTTP/1.1) and the gRPC transport
//! (HTTP/2) — until a termination signal arrives or either transport exits
//! unexpectedly, which gracefully shuts the other down. The backend is closed
//! exactly once, by the service that owns it, including on the failure path.
//!
//! Route and RPC registration belong to the transports
//! ([`code_memory_rs::transport::rest::router`] and
//! [`code_memory_rs::transport::grpc::service`]); this entry point owns only
//! process startup, dependency composition, binding, serving, and graceful
//! shutdown.
//!
//! Redis is check-only here, mirroring `database/redis.py`: it is constructed,
//! pinged, and closed. Rust Core never reads or writes it.

use std::sync::Arc;

use tracing::{error, info, warn};

use code_memory_rs::application::ApplicationService;
use code_memory_rs::config::{REQUIRED_EMBEDDING_DIMENSIONS, Settings};
use code_memory_rs::contract::Distance;
use code_memory_rs::embedding::OpenAiEmbeddingProvider;
use code_memory_rs::errors::VectorStoreError;
use code_memory_rs::factory::{create_backend, validate_qualification};
use code_memory_rs::pg::PgStore;
use code_memory_rs::transport::{grpc, lifecycle, rest};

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
        grpc_listen = %settings.grpc_listen_addr(),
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

    let service = ApplicationService::new(
        store.pool().clone(),
        created.backend.clone(),
        embeddings,
        settings.clone(),
    );

    let app = rest::router(service.clone());
    let grpc_router = tonic::transport::Server::builder().add_service(grpc::service(service));

    // Both listeners bind before either serves, so a failed bind is fatal and
    // neither transport is half-exposed.
    let rest_listener = tokio::net::TcpListener::bind(settings.listen_addr())
        .await
        .map_err(|error| {
            VectorStoreError::backend_unavailable(format!("Listen failed: {}", error), "listen")
        })?;
    let grpc_incoming = tonic::transport::server::TcpIncoming::from(
        tokio::net::TcpListener::bind(settings.grpc_listen_addr())
            .await
            .map_err(|error| {
                VectorStoreError::backend_unavailable(
                    format!("gRPC listen failed: {}", error),
                    "listen",
                )
            })?,
    );
    info!(
        addr = %settings.listen_addr(),
        grpc_addr = %settings.grpc_listen_addr(),
        "Rust Core listening"
    );

    // One shutdown signal drives both servers so neither is dropped mid-flight
    // while the other is still draining; an unexpected exit or serving error
    // from either transport triggers the same shutdown for the other.
    let lifecycle = Arc::new(lifecycle::TransportLifecycle::new());
    let mut rest_shutdown = lifecycle.subscribe();
    let mut grpc_shutdown = lifecycle.subscribe();
    let signal = {
        let lifecycle = lifecycle.clone();
        tokio::spawn(async move {
            shutdown_signal().await;
            lifecycle.trigger();
        })
    };

    let rest_serve = async {
        axum::serve(rest_listener, app)
            .with_graceful_shutdown(async move {
                let _ = rest_shutdown.recv().await;
            })
            .await
    };
    let grpc_serve = async {
        grpc_router
            .serve_with_incoming_shutdown(grpc_incoming, async move {
                let _ = grpc_shutdown.recv().await;
            })
            .await
    };

    // Both completion paths are awaited; an unexpected exit from either
    // transport has already triggered the other's shutdown. The outcome
    // records which transport completed first so failure precedence follows
    // completion order, not argument position.
    let outcome = lifecycle.join(rest_serve, grpc_serve).await;
    // The signal task has fired or is no longer needed; never leak it.
    signal.abort();
    if let (Err(rest_error), Err(grpc_error)) = (&outcome.rest, &outcome.grpc) {
        warn!(%rest_error, %grpc_error, "Both transports failed");
    }

    // Backend cleanup runs exactly once, including when a server failed; the
    // first serving failure in completion order stays observable.
    let first_failure = outcome.first_failure(
        |error| VectorStoreError::backend_unavailable(format!("Serve failed: {}", error), "serve"),
        |error| {
            VectorStoreError::backend_unavailable(format!("gRPC serve failed: {}", error), "serve")
        },
    );
    lifecycle::finish(first_failure, created.backend.close()).await?;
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
