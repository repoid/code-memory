//! Shared serving lifecycle for the two transports.
//!
//! Both transports are driven by one shutdown signal, and an unexpected
//! termination or serving error from either transport initiates graceful
//! shutdown of the other, so the process never keeps serving on a healthy
//! transport while the other has already died. Both server completion paths
//! are always awaited, the original serving error stays observable, and the
//! owned backend is closed exactly once — including when a server failed.

use std::future::Future;

use tokio::sync::broadcast;

use crate::errors::VectorStoreError;

/// Coordinates graceful shutdown across both transports.
#[derive(Debug)]
pub struct TransportLifecycle {
    shutdown_tx: broadcast::Sender<()>,
}

impl TransportLifecycle {
    pub fn new() -> Self {
        let (shutdown_tx, _) = broadcast::channel(1);
        Self { shutdown_tx }
    }

    /// A receiver that completes when shutdown is initiated. Subscribe before
    /// the signal can fire so no shutdown notification is missed.
    pub fn subscribe(&self) -> broadcast::Receiver<()> {
        self.shutdown_tx.subscribe()
    }

    /// Initiate graceful shutdown of every transport. Calling it more than
    /// once is harmless: receivers that already drained simply see no new
    /// notification.
    pub fn trigger(&self) {
        let _ = self.shutdown_tx.send(());
    }

    /// Await both server futures under one shutdown signal.
    ///
    /// Whichever future completes first — successfully or with an error —
    /// initiates shutdown so the other transport drains, and both completion
    /// paths are awaited before returning. Both results are returned so the
    /// original serving error stays observable; an unexpected exit is never
    /// reported as a successful shutdown.
    pub async fn join<ER, EG>(
        &self,
        rest: impl Future<Output = Result<(), ER>>,
        grpc: impl Future<Output = Result<(), EG>>,
    ) -> (Result<(), ER>, Result<(), EG>) {
        tokio::pin!(rest, grpc);
        tokio::select! {
            rest_result = &mut rest => {
                self.trigger();
                let grpc_result = grpc.await;
                (rest_result, grpc_result)
            }
            grpc_result = &mut grpc => {
                self.trigger();
                let rest_result = rest.await;
                (rest_result, grpc_result)
            }
        }
    }
}

impl Default for TransportLifecycle {
    fn default() -> Self {
        Self::new()
    }
}

/// Await backend cleanup exactly once and report the first failure.
///
/// Cleanup runs even when a server failed, so the owned backend is never
/// leaked on the failure path. A serving error takes precedence over a close
/// error; if serving completed cleanly, a close error is reported.
pub async fn finish(
    serving: (Result<(), VectorStoreError>, Result<(), VectorStoreError>),
    close: impl Future<Output = Result<(), VectorStoreError>>,
) -> Result<(), VectorStoreError> {
    let close_result = close.await;
    match serving {
        (Err(error), _) => Err(error),
        (_, Err(error)) => Err(error),
        (Ok(()), Ok(())) => close_result,
    }
}
