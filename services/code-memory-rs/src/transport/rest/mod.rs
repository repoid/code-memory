//! REST transport binding (Axum).
//!
//! The handlers are thin adapters over the shared application service: they
//! parse identifiers, convert request bodies into application commands and
//! queries, call one use case, and render the [`Serialize`] result. Error
//! rendering — the HTTP status mapping and the structured error body — lives
//! in [`errors`], which is the only place in the REST transport that knows how
//! an application category maps onto HTTP.

pub mod dto;
pub mod errors;
pub mod handlers;

pub use handlers::{
    code_search, health_live, health_ready, project_create, project_get, project_list,
    repository_get, repository_index, repository_list, repository_register,
};
