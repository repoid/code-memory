//! REST transport binding (Axum).
//!
//! The handlers are thin adapters over the shared application service: they
//! parse identifiers, convert request bodies into application commands and
//! queries, call one use case, and render the [`Serialize`] result. Error
//! rendering — the HTTP status mapping and the structured error body — lives
//! in [`errors`], which is the only place in the REST transport that knows how
//! an application category maps onto HTTP.
//!
//! [`router`] owns the production route table: paths, methods, and handler
//! composition live here, not in the process entry point. The binary starts
//! dependencies, composes the [`ApplicationService`], and serves this router;
//! integration tests serve the same one.

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};

use crate::application::service::ApplicationService;

pub mod dto;
pub mod errors;
pub mod handlers;

/// Build the production REST route table over one application service.
///
/// This is the only place REST routes are registered. `main.rs` binds and
/// serves the returned router without naming any route; integration tests
/// serve this same router so the tested route table is the production one.
///
/// Keep the checked-in OpenAPI 3.1 document at
/// `openapi/code-memory-rest.openapi.json` in sync with this route table and
/// with the wire shapes in [`dto`] and [`errors`]. `tests/rest_contract.rs`
/// validates both directions (spec vs. canonical routes and live responses vs.
/// documented schemas); a change here without the matching spec change fails
/// that suite.
pub fn router(service: ApplicationService) -> Router {
    Router::new()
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
        .with_state(Arc::new(service))
}
