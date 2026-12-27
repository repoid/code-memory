//! Transport-independent application layer (PD-27).
//!
//! This layer is the single composition boundary between transports and the
//! domain services: a transport adapts wire input into [`commands`] and
//! [`queries`], calls the [`ApplicationService`], and projects the result onto
//! its wire shape. No transport type — no Axum extractor, HTTP status, or wire
//! DTO — crosses into this layer, and no handler constructs a domain service.
//!
//! The error taxonomy ([`errors`]) lives here as well: it is transport
//! independent, and each transport owns the mapping from a category to its own
//! failure representation.

pub mod commands;
pub mod errors;
pub mod queries;
pub mod results;
pub mod service;

pub use commands::{CreateProject, IndexRepository, RegisterRepository};
pub use errors::{AppError, Category};
pub use queries::SearchCode;
pub use results::{
    DependencyCheck, IndexFailureResult, IndexRunResult, ProjectResult, ReadinessReport,
    RepositoryResult, SearchResult, SearchResultHit,
};
pub use service::ApplicationService;
