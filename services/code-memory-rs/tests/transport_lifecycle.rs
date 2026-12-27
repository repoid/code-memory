//! Lifecycle tests for the shared transport shutdown coordination.
//!
//! These tests are deterministic and require no network services: the
//! "servers" are futures driven by the lifecycle's own shutdown signal, and
//! the backend "cleanup" is a counting closure.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use code_memory_rs::errors::VectorStoreError;
use code_memory_rs::transport::lifecycle::{TransportLifecycle, finish};

fn serve_error(message: &str) -> VectorStoreError {
    VectorStoreError::backend_unavailable(message.to_string(), "serve")
}

/// A stand-in transport server that completes when shutdown is initiated.
async fn wait_for_shutdown(
    mut receiver: tokio::sync::broadcast::Receiver<()>,
) -> Result<(), VectorStoreError> {
    let _ = receiver.recv().await;
    Ok(())
}

#[tokio::test]
async fn normal_shutdown_stops_both_transports() {
    let lifecycle = TransportLifecycle::new();
    let rest = wait_for_shutdown(lifecycle.subscribe());
    let grpc = wait_for_shutdown(lifecycle.subscribe());

    // Subscribers exist before the signal fires, so both servers observe it.
    lifecycle.trigger();

    let (rest_result, grpc_result) = lifecycle.join(rest, grpc).await;
    assert!(rest_result.is_ok());
    assert!(grpc_result.is_ok());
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

    let (rest_result, grpc_result) = lifecycle.join(rest, grpc).await;

    // The REST failure stays observable and is never reported as success.
    assert_eq!(rest_result.unwrap_err().to_string(), "rest listener died");
    // The gRPC server was shut down and its completion path awaited.
    assert!(grpc_result.is_ok());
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

    let (rest_result, grpc_result) = lifecycle.join(rest, grpc).await;

    assert_eq!(grpc_result.unwrap_err().to_string(), "grpc listener died");
    assert!(rest_result.is_ok());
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

    let (first_result, second_result) = lifecycle.join(failing, draining).await;

    assert_eq!(first_result.unwrap_err().to_string(), "failed first");
    assert!(second_result.is_ok());
    assert_eq!(completed.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn backend_cleanup_runs_exactly_once_including_on_failure() {
    let closes = Arc::new(AtomicUsize::new(0));
    let counter = closes.clone();
    let close = async move {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(())
    };
    let result = finish((Ok(()), Ok(())), close).await;
    assert!(result.is_ok());
    assert_eq!(closes.load(Ordering::SeqCst), 1);

    // Cleanup still runs exactly once when a server failed.
    let closes = Arc::new(AtomicUsize::new(0));
    let counter = closes.clone();
    let close = async move {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(())
    };
    let result = finish((Err(serve_error("grpc failed")), Ok(())), close).await;
    assert!(result.is_err());
    assert_eq!(closes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn original_serving_failure_stays_observable() {
    let result = finish(
        (Err(serve_error("original serve failure")), Ok(())),
        async { Ok(()) },
    )
    .await;
    assert_eq!(result.unwrap_err().to_string(), "original serve failure");

    // A close error is reported only when serving completed cleanly.
    let result = finish((Ok(()), Ok(())), async {
        Err(VectorStoreError::config("close failed", "close"))
    })
    .await;
    assert_eq!(result.unwrap_err().to_string(), "close failed");

    // When both servers fail, the first error is preserved.
    let result = finish(
        (
            Err(serve_error("first failure")),
            Err(serve_error("second failure")),
        ),
        async { Ok(()) },
    )
    .await;
    assert_eq!(result.unwrap_err().to_string(), "first failure");
}
