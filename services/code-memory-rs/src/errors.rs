//! Normalized error vocabulary shared by every vector backend.
//!
//! Mirrors `code_memory.backends.errors`. Backends translate their driver
//! errors into these categories so callers never depend on a driver's shape,
//! and so the live path can report the error category without leaking the
//! driver message. Each error carries an [`ErrorContext`] describing where it
//! happened: which collection, which records, and which stage.

use serde::Serialize;
use uuid::Uuid;

/// Where an error happened: the collection, the affected records, and the stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ErrorContext {
    pub collection: String,
    pub record_ids: Vec<Uuid>,
    pub stage: String,
}

impl ErrorContext {
    pub fn new(
        collection: impl Into<String>,
        record_ids: Vec<Uuid>,
        stage: impl Into<String>,
    ) -> Self {
        Self {
            collection: collection.into(),
            record_ids,
            stage: stage.into(),
        }
    }

    pub fn empty() -> Self {
        Self {
            collection: String::new(),
            record_ids: Vec::new(),
            stage: String::new(),
        }
    }
}

/// Normalized errors for every vector backend.
///
/// Each variant carries a human-readable message and the context of where it
/// happened. `kind()` returns the category name so the live path can report the
/// category without exposing the underlying driver message.
#[derive(Debug, Clone, thiserror::Error)]
pub enum VectorStoreError {
    #[error("{message}")]
    BackendUnavailable {
        message: String,
        context: ErrorContext,
    },
    #[error("{message}")]
    CollectionConfigError {
        message: String,
        context: ErrorContext,
    },
    #[error("{message}")]
    CapabilityError {
        message: String,
        context: ErrorContext,
    },
    #[error("{message}")]
    SyncError {
        message: String,
        context: ErrorContext,
    },
    #[error("{message}")]
    ConfigError {
        message: String,
        context: ErrorContext,
    },
}

impl VectorStoreError {
    pub fn backend_unavailable(message: impl Into<String>, stage: impl Into<String>) -> Self {
        Self::BackendUnavailable {
            message: message.into(),
            context: ErrorContext::new("", Vec::new(), stage),
        }
    }

    pub fn config(message: impl Into<String>, stage: impl Into<String>) -> Self {
        Self::ConfigError {
            message: message.into(),
            context: ErrorContext::new("", Vec::new(), stage),
        }
    }

    pub fn capability(
        message: impl Into<String>,
        collection: impl Into<String>,
        stage: impl Into<String>,
    ) -> Self {
        Self::CapabilityError {
            message: message.into(),
            context: ErrorContext::new(collection, Vec::new(), stage),
        }
    }

    pub fn collection_config(
        message: impl Into<String>,
        collection: impl Into<String>,
        stage: impl Into<String>,
    ) -> Self {
        Self::CollectionConfigError {
            message: message.into(),
            context: ErrorContext::new(collection, Vec::new(), stage),
        }
    }

    pub fn sync(
        message: impl Into<String>,
        collection: impl Into<String>,
        record_ids: Vec<Uuid>,
        stage: impl Into<String>,
    ) -> Self {
        Self::SyncError {
            message: message.into(),
            context: ErrorContext::new(collection, record_ids, stage),
        }
    }

    /// The context of where this error happened.
    pub fn context(&self) -> &ErrorContext {
        match self {
            Self::BackendUnavailable { context, .. }
            | Self::CollectionConfigError { context, .. }
            | Self::CapabilityError { context, .. }
            | Self::SyncError { context, .. }
            | Self::ConfigError { context, .. } => context,
        }
    }

    /// The error category name, used to report the category without the driver
    /// message.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::BackendUnavailable { .. } => "BackendUnavailable",
            Self::CollectionConfigError { .. } => "CollectionConfigError",
            Self::CapabilityError { .. } => "CapabilityError",
            Self::SyncError { .. } => "SyncError",
            Self::ConfigError { .. } => "ConfigError",
        }
    }
}
