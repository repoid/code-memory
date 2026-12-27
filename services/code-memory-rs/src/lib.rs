//! Code Memory Rust Core: the provider-independent execution path.
//!
//! Rust Core is the concurrency worker for indexing and retrieval
//! (`docs/architecture/platform-evolution-plan.md` §5.1). It shares the existing
//! PostgreSQL and Qdrant collections with the Python implementation and runs
//! alongside it. It does not own the schema, does not decide embedding models per
//! request, and does not change the three-collection contract.
//!
//! The application layer depends only on [`contract::VectorStoreBackend`];
//! provider types stay inside [`qdrant`].

pub mod apperror;
pub mod application;
pub mod capabilities;
pub mod chunker;
pub mod chunks;
pub mod config;
pub mod contract;
pub mod discovery;
pub mod embedding;
pub mod errors;
pub mod factory;
pub mod indexing;
pub mod pg;
pub mod qdrant;
pub mod qualification;
pub mod reconcile;
pub mod registry;
pub mod runs;
pub mod search;
pub mod sync;
pub mod transport;
pub mod tuning;

pub use capabilities::{BackendCapabilities, MANDATORY_CAPABILITIES, OPTIONAL_CAPABILITIES};
pub use config::{REQUIRED_EMBEDDING_DIMENSIONS, Settings};
pub use contract::{
    BatchOp, BatchOpKind, BatchResult, CollectionInfo, Distance, Filter, FilterCondition,
    HealthReport, Payload, RetrievedPoint, SearchHit, VectorPoint, VectorRecord,
    VectorStoreBackend,
};
pub use errors::{ErrorContext, VectorStoreError};
pub use factory::{
    CreatedBackend, SUPPORTED_BACKENDS, available_backends, create_backend, validate_qualification,
};
pub use qdrant::{ADAPTER_VERSION, BACKEND, CLIENT_VERSION, QdrantBackend};
pub use tuning::{
    CONFIG_MODES, ConfigMode, TUNING_PROFILES, TuningProfile, TuningReport, profile_intent,
    resolve_profile,
};
