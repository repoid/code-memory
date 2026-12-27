//! Lifecycle tests for the shared transport shutdown coordination.
//!
//! These tests are deterministic and require no network services: the
//! "servers" are futures driven by the lifecycle's own shutdown signal, and
//! the backend "cleanup" is a counting closure. Failure precedence follows
//! the transport that completed first, never argument position.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use code_memory_rs::errors::VectorStoreError;
use code_memory_rs::transport::lifecycle::{FirstTransport, TransportLifecycle, finish};

fn serve_error(message: &str) -> VectorStoreError {
    VectorStoreError::backend_unavailable(message.to_string(), "serve")
}

fn identity(error: VectorStoreError) -> VectorStoreError {
    error
}

/// A stand-in transport server that completes when shutdown is initiated.
async fn wait_for_shutdown(
    mut receiver: tokio::sync::broadcast::Receiver<()>,
) -> Result<(), VectorStoreError> {
    let _ = receiver.recv().await;
    Ok(())
}

/// A stand-in transport server that fails only after being shut down.
async fn fail_after_shutdown(
    mut receiver: tokio::sync::broadcast::Receiver<()>,
    message: &str,
) -> Result<(), VectorStoreError> {
    let _ = receiver.recv().await;
    Err(serve_error(message))
}

/// A counting backend-cleanup future.
fn counting_close(
    closes: &Arc<AtomicUsize>,
) -> impl std::future::Future<Output = Result<(), VectorStoreError>> {
    let counter = closes.clone();
    async move {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn normal_shutdown_stops_both_transports() {
    let lifecycle = TransportLifecycle::new();
    let rest = wait_for_shutdown(lifecycle.subscribe());
    let grpc = wait_for_shutdown(lifecycle.subscribe());

    // Subscribers exist before the signal fires, so both servers observe it.
    lifecycle.trigger();

    let outcome = lifecycle.join(rest, grpc).await;
    assert!(outcome.rest.is_ok());
    assert!(outcome.grpc.is_ok());
    assert!(outcome.first_failure(identity, identity).is_none());
}

#[tokio::test]
async fn unexpected_rest_termination_triggers_grpc_shutdown() {
    let lifecycle = TransportLifecycle::new();
    let grpc = wait_for_shutdown(lifecycle.subscribe());
    let grpc_completed = Arc::new(AtomicUsize::new(0));
    let counter = grpc_completed.clone();
    let grpc = async move {
        let result = grpc.await;
        counter.fetch_add(1, Ordering::SeqCst);
        result
    };
    let rest = async { Err::<(), VectorStoreError>(serve_error("rest listener died")) };

    let outcome = lifecycle.join(rest, grpc).await;

    // The REST failure stays observable and is never reported as success.
    assert_eq!(outcome.first, FirstTransport::Rest);
    assert_eq!(outcome.rest.unwrap_err().to_string(), "rest listener died");
    // The gRPC server was shut down and its completion path awaited.
    assert!(outcome.grpc.is_ok());
    assert_eq!(grpc_completed.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn unexpected_grpc_termination_triggers_rest_shutdown() {
    let lifecycle = TransportLifecycle::new();
    let rest = wait_for_shutdown(lifecycle.subscribe());
    let rest_completed = Arc::new(AtomicUsize::new(0));
    let counter = rest_completed.clone();
    let rest = async move {
        let result = rest.await;
        counter.fetch_add(1, Ordering::SeqCst);
        result
    };
    let grpc = async { Err::<(), VectorStoreError>(serve_error("grpc listener died")) };

    let outcome = lifecycle.join(rest, grpc).await;

    assert_eq!(outcome.first, FirstTransport::Grpc);
    assert_eq!(outcome.grpc.unwrap_err().to_string(), "grpc listener died");
    assert!(outcome.rest.is_ok());
    assert_eq!(rest_completed.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn both_server_completion_paths_are_awaited() {
    let lifecycle = TransportLifecycle::new();
    let completed = Arc::new(AtomicUsize::new(0));

    // One transport fails immediately; the other only completes after being
    // shut down. join must not return until both completion paths finished.
    let failing = async { Err::<(), VectorStoreError>(serve_error("failed first")) };
    let receiver = lifecycle.subscribe();
    let counter = completed.clone();
    let draining = async move {
        let result = wait_for_shutdown(receiver).await;
        counter.fetch_add(1, Ordering::SeqCst);
        result
    };

    let outcome = lifecycle.join(failing, draining).await;

    assert_eq!(outcome.first, FirstTransport::Rest);
    assert_eq!(outcome.rest.unwrap_err().to_string(), "failed first");
    assert!(outcome.grpc.is_ok());
    assert_eq!(completed.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn rest_fails_first_then_grpc_shutdown_failure_reports_rest_error() {
    let lifecycle = TransportLifecycle::new();
    let closes = Arc::new(AtomicUsize::new(0));

    // REST fails immediately; gRPC only fails once it is shut down. The
    // earlier REST failure must not be hidden by the later gRPC failure.
    let rest = async { Err::<(), VectorStoreError>(serve_error("rest failed first")) };
    let grpc = fail_after_shutdown(lifecycle.subscribe(), "grpc failed during shutdown");

    let outcome = lifecycle.join(rest, grpc).await;
    assert_eq!(outcome.first, FirstTransport::Rest);

    let first_failure = outcome.first_failure(identity, identity);
    assert_eq!(
        first_failure.as_ref().unwrap().to_string(),
        "rest failed first"
    );

    let result = finish(first_failure, counting_close(&closes)).await;
    assert_eq!(result.unwrap_err().to_string(), "rest failed first");
    assert_eq!(closes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn grpc_fails_first_then_rest_shutdown_failure_reports_grpc_error() {
    let lifecycle = TransportLifecycle::new();
    let closes = Arc::new(AtomicUsize::new(0));

    // gRPC fails immediately; REST only fails once it is shut down. The
    // earlier gRPC failure must not be hidden by the later REST failure.
    let grpc = async { Err::<(), VectorStoreError>(serve_error("grpc failed first")) };
    let rest = fail_after_shutdown(lifecycle.subscribe(), "rest failed during shutdown");

    let outcome = lifecycle.join(rest, grpc).await;
    assert_eq!(outcome.first, FirstTransport::Grpc);

    let first_failure = outcome.first_failure(identity, identity);
    assert_eq!(
        first_failure.as_ref().unwrap().to_string(),
        "grpc failed first"
    );

    let result = finish(first_failure, counting_close(&closes)).await;
    assert_eq!(result.unwrap_err().to_string(), "grpc failed first");
    assert_eq!(closes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn only_rest_failure_is_reported() {
    let lifecycle = TransportLifecycle::new();
    let rest = async { Err::<(), VectorStoreError>(serve_error("rest only failure")) };
    let grpc = wait_for_shutdown(lifecycle.subscribe());

    let outcome = lifecycle.join(rest, grpc).await;
    assert_eq!(outcome.first, FirstTransport::Rest);
    assert!(outcome.grpc.is_ok());
    assert_eq!(
        outcome
            .first_failure(identity, identity)
            .unwrap()
            .to_string(),
        "rest only failure"
    );
}

#[tokio::test]
async fn only_grpc_failure_is_reported() {
    let lifecycle = TransportLifecycle::new();
    let grpc = async { Err::<(), VectorStoreError>(serve_error("grpc only failure")) };
    let rest = wait_for_shutdown(lifecycle.subscribe());

    let outcome = lifecycle.join(rest, grpc).await;
    assert_eq!(outcome.first, FirstTransport::Grpc);
    assert!(outcome.rest.is_ok());
    assert_eq!(
        outcome
            .first_failure(identity, identity)
            .unwrap()
            .to_string(),
        "grpc only failure"
    );
}

#[tokio::test]
async fn backend_cleanup_runs_exactly_once_including_on_failure() {
    let closes = Arc::new(AtomicUsize::new(0));
    let result = finish(None, counting_close(&closes)).await;
    assert!(result.is_ok());
    assert_eq!(closes.load(Ordering::SeqCst), 1);

    // Cleanup still runs exactly once when a server failed.
    let closes = Arc::new(AtomicUsize::new(0));
    let result = finish(Some(serve_error("grpc failed")), counting_close(&closes)).await;
    assert!(result.is_err());
    assert_eq!(closes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn original_serving_failure_stays_observable() {
    let result = finish(Some(serve_error("original serve failure")), async {
        Ok(())
    })
    .await;
    assert_eq!(result.unwrap_err().to_string(), "original serve failure");

    // A close error is reported only when serving completed cleanly.
    let result = finish(None, async {
        Err(VectorStoreError::config("close failed", "close"))
    })
    .await;
    assert_eq!(result.unwrap_err().to_string(), "close failed");
}
