//! Shared serving lifecycle for the two transports.
//!
//! Both transports are driven by one shutdown signal, and an unexpected
//! termination or serving error from either transport initiates graceful
//! shutdown of the other, so the process never keeps serving on a healthy
//! transport while the other has already died. Both server completion paths
//! are always awaited, the first serving failure in completion order stays
//! observable, and the owned backend is closed exactly once — including when
//! a server failed.

use std::future::Future;

use tokio::sync::broadcast;

use crate::errors::VectorStoreError;

/// Identifies which transport completed first under [`TransportLifecycle::join`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstTransport {
    Rest,
    Grpc,
}

/// The result of awaiting both transports under one shutdown signal.
///
/// `first` records which transport completed first, so failure precedence
/// follows completion order instead of argument or tuple position.
#[derive(Debug)]
pub struct ServingOutcome<ER, EG> {
    /// Which transport completed first.
    pub first: FirstTransport,
    /// The REST transport's result.
    pub rest: Result<(), ER>,
    /// The gRPC transport's result.
    pub grpc: Result<(), EG>,
}

impl<ER, EG> ServingOutcome<ER, EG> {
    /// The first serving failure in completion order: the error of the
    /// transport that completed first when it failed, otherwise the error of
    /// the transport that completed second. `None` when both succeeded.
    pub fn first_failure<E>(
        self,
        map_rest: impl FnOnce(ER) -> E,
        map_grpc: impl FnOnce(EG) -> E,
    ) -> Option<E> {
        match self.first {
            FirstTransport::Rest => match self.rest {
                Err(error) => Some(map_rest(error)),
                Ok(()) => self.grpc.err().map(map_grpc),
            },
            FirstTransport::Grpc => match self.grpc {
                Err(error) => Some(map_grpc(error)),
                Ok(()) => self.rest.err().map(map_rest),
            },
        }
    }
}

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
    /// paths are awaited before returning. The returned [`ServingOutcome`]
    /// records which transport completed first, so the original triggering
    /// failure stays identifiable even when the other transport fails later
    /// during shutdown; an unexpected exit is never reported as a successful
    /// shutdown.
    pub async fn join<ER, EG>(
        &self,
        rest: impl Future<Output = Result<(), ER>>,
        grpc: impl Future<Output = Result<(), EG>>,
    ) -> ServingOutcome<ER, EG> {
        tokio::pin!(rest, grpc);
        tokio::select! {
            rest_result = &mut rest => {
                self.trigger();
                let grpc_result = grpc.await;
                ServingOutcome {
                    first: FirstTransport::Rest,
                    rest: rest_result,
                    grpc: grpc_result,
                }
            }
            grpc_result = &mut grpc => {
                self.trigger();
                let rest_result = rest.await;
                ServingOutcome {
                    first: FirstTransport::Grpc,
                    rest: rest_result,
                    grpc: grpc_result,
                }
            }
        }
    }
}

impl Default for TransportLifecycle {
    fn default() -> Self {
        Self::new()
    }
}

/// Await backend cleanup exactly once and report the first serving failure.
///
/// `first_failure` is the serving failure in transport completion order (see
/// [`ServingOutcome::first_failure`]); precedence is never inferred from
/// argument position. Cleanup runs even when a server failed, so the owned
/// backend is never leaked on the failure path. A serving failure takes
/// precedence over a close error; if serving reported no failure, a close
/// error is reported.
pub async fn finish(
    first_failure: Option<VectorStoreError>,
    close: impl Future<Output = Result<(), VectorStoreError>>,
) -> Result<(), VectorStoreError> {
    let close_result = close.await;
    match first_failure {
        Some(error) => Err(error),
        None => close_result,
    }
}
