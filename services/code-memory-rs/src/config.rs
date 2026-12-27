//! Rust Core configuration.
//!
//! Mirrors `code_memory.config.settings` and the env contract documented in
//! `docs/architecture/platform-evolution-plan.md` §5.1. Configuration is parsed
//! and validated before the service accepts traffic; validation failures report
//! the offending field and the reason, and never a secret value.
//!
//! PostgreSQL and Redis remain authoritative for relational facts and are only
//! recorded here as connection strings; Rust Core never owns the schema.

use std::collections::BTreeMap;

use crate::contract::Distance;
use crate::errors::VectorStoreError;
use crate::tuning::{ConfigMode, TUNING_PROFILES};

/// The embedding model is fixed at deployment time (ADR-001). Changing it
/// requires a full re-embedding, so the dimension count is not negotiable.
pub const REQUIRED_EMBEDDING_DIMENSIONS: usize = 1024;

/// Default deployment configuration, mirroring the Python settings defaults.
pub const DEFAULT_QDRANT_CODE_COLLECTION: &str = "code_chunks";
pub const DEFAULT_QDRANT_MEMORY_COLLECTION: &str = "agent_memories";
pub const DEFAULT_QDRANT_DOCS_COLLECTION: &str = "documentation_chunks";
pub const DEFAULT_VECTOR_BACKEND: &str = "qdrant";
pub const DEFAULT_VECTOR_CONFIG_MODE: &str = "compatibility";
pub const DEFAULT_INDEXING_BATCH_SIZE: i64 = 8;
pub const DEFAULT_INDEXING_WORKERS: i64 = 1;
pub const DEFAULT_RECONCILE_INTERVAL_SECONDS: i64 = 0;
pub const DEFAULT_CORE_HOST: &str = "127.0.0.1";
pub const DEFAULT_CORE_PORT: u16 = 8001;
pub const DEFAULT_CORE_GRPC_HOST: &str = "127.0.0.1";
pub const DEFAULT_CORE_GRPC_PORT: u16 = 8002;
pub const DEFAULT_EMBEDDING_MODEL: &str = "unsloth/Qwen3-Embedding-0.6B";
pub const DEFAULT_WORKSPACE_ROOT: &str = "/repos";
pub const DEFAULT_APP_ENV: &str = "development";

const APP_ENVS: &[&str] = &["development", "production", "test"];

const MAX_INDEXING_BATCH_SIZE: i64 = 256;
const MAX_INDEXING_WORKERS: i64 = 64;

/// Validated deployment configuration.
#[derive(Debug, Clone)]
pub struct Settings {
    pub database_url: String,
    pub redis_url: String,
    pub qdrant_url: String,
    pub qdrant_api_key: Option<String>,
    pub embedding_base_url: String,
    pub embedding_api_key: Option<String>,
    pub embedding_model: String,
    pub embedding_dimensions: usize,
    pub qdrant_code_collection: String,
    pub qdrant_memory_collection: String,
    pub qdrant_docs_collection: String,
    pub vector_backend: String,
    pub vector_config_mode: ConfigMode,
    pub vector_tuning_profile: Option<String>,
    pub indexing_batch_size: i64,
    pub indexing_workers: i64,
    pub reconcile_interval_seconds: i64,
    pub workspace_root: String,
    pub app_env: String,
    pub core_host: String,
    pub core_port: u16,
    pub core_grpc_host: String,
    pub core_grpc_port: u16,
}

impl Settings {
    /// Parse and validate from an environment map.
    ///
    /// Pure, so tests exercise validation without mutating the process
    /// environment (`std::env::set_var` is unsafe in edition 2024).
    pub fn parse(env: &BTreeMap<String, String>) -> Result<Self, VectorStoreError> {
        let required = |name: &str| -> Result<String, VectorStoreError> {
            env.get(name)
                .filter(|value| !value.trim().is_empty())
                .cloned()
                .ok_or_else(|| missing(name))
        };
        let optional = |name: &str| -> Option<String> {
            env.get(name)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let defaulted = |name: &str, fallback: &str| -> String {
            optional(name).unwrap_or_else(|| fallback.to_string())
        };

        let database_url = required("DATABASE_URL")?;
        if !database_url.starts_with("postgresql://")
            && !database_url.starts_with("postgresql+asyncpg://")
        {
            return Err(VectorStoreError::config(
                "DATABASE_URL must be a PostgreSQL URL, got a scheme other than postgresql"
                    .to_string(),
                "config",
            ));
        }

        let redis_url = required("REDIS_URL")?;
        if !redis_url.starts_with("redis://") && !redis_url.starts_with("rediss://") {
            return Err(VectorStoreError::config(
                "REDIS_URL must be a Redis URL with the redis or rediss scheme",
                "config",
            ));
        }

        let qdrant_url = required("QDRANT_URL")?;
        if !qdrant_url.starts_with("http://") && !qdrant_url.starts_with("https://") {
            return Err(VectorStoreError::config(
                "QDRANT_URL must be an http or https URL",
                "config",
            ));
        }

        let embedding_base_url = required("EMBEDDING_BASE_URL")?;
        if !embedding_base_url.starts_with("http://") && !embedding_base_url.starts_with("https://")
        {
            return Err(VectorStoreError::config(
                "EMBEDDING_BASE_URL must be an http or https URL",
                "config",
            ));
        }

        let embedding_model = defaulted("EMBEDDING_MODEL", DEFAULT_EMBEDDING_MODEL);
        let embedding_api_key = optional("EMBEDDING_API_KEY");

        let embedding_dimensions: usize = optional("EMBEDDING_DIMENSIONS")
            .map(|value| {
                value
                    .parse::<usize>()
                    .map_err(|_| invalid("EMBEDDING_DIMENSIONS", "must be an integer"))
            })
            .transpose()?
            .unwrap_or(REQUIRED_EMBEDDING_DIMENSIONS);
        if embedding_dimensions != REQUIRED_EMBEDDING_DIMENSIONS {
            return Err(VectorStoreError::config(
                format!(
                    "EMBEDDING_DIMENSIONS must be {REQUIRED_EMBEDDING_DIMENSIONS} to match the pinned embedding model (ADR-001)"
                ),
                "config",
            ));
        }

        let vector_backend = defaulted("VECTOR_BACKEND", DEFAULT_VECTOR_BACKEND);
        let vector_config_mode =
            ConfigMode::parse(&defaulted("VECTOR_CONFIG_MODE", DEFAULT_VECTOR_CONFIG_MODE))
                .ok_or_else(|| {
                    invalid(
                        "VECTOR_CONFIG_MODE",
                        &format!(
                            "must be one of: {}",
                            ConfigMode::ALL
                                .iter()
                                .map(|m| m.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    )
                })?;

        let vector_tuning_profile = optional("VECTOR_TUNING_PROFILE");
        if let Some(profile) = &vector_tuning_profile {
            if !TUNING_PROFILES.contains(&profile.as_str()) {
                return Err(VectorStoreError::config(
                    format!(
                        "VECTOR_TUNING_PROFILE must be one of: {}",
                        TUNING_PROFILES.join(", ")
                    ),
                    "config",
                ));
            }
            if vector_config_mode == ConfigMode::Compatibility {
                return Err(VectorStoreError::config(
                    format!(
                        "VECTOR_TUNING_PROFILE {:?} requires VECTOR_CONFIG_MODE=native_tuned; compatibility mode applies no backend tuning",
                        profile
                    ),
                    "config",
                ));
            }
        }

        let indexing_batch_size = parse_range(
            "INDEXING_BATCH_SIZE",
            optional("INDEXING_BATCH_SIZE"),
            1,
            MAX_INDEXING_BATCH_SIZE,
            DEFAULT_INDEXING_BATCH_SIZE,
        )?;
        let indexing_workers = parse_range(
            "INDEXING_WORKERS",
            optional("INDEXING_WORKERS"),
            1,
            MAX_INDEXING_WORKERS,
            DEFAULT_INDEXING_WORKERS,
        )?;
        let reconcile_interval_seconds = parse_range(
            "RECONCILE_INTERVAL_SECONDS",
            optional("RECONCILE_INTERVAL_SECONDS"),
            0,
            i64::MAX,
            DEFAULT_RECONCILE_INTERVAL_SECONDS,
        )?;

        let app_env = defaulted("APP_ENV", DEFAULT_APP_ENV);
        if !APP_ENVS.contains(&app_env.as_str()) {
            return Err(invalid(
                "APP_ENV",
                &format!("must be one of: {}", APP_ENVS.join(", ")),
            ));
        }

        let workspace_root = defaulted("WORKSPACE_ROOT", DEFAULT_WORKSPACE_ROOT);
        if !workspace_root.starts_with('/') {
            return Err(invalid("WORKSPACE_ROOT", "must be an absolute path"));
        }

        let core_port =
            parse_port("CORE_PORT", optional("CORE_PORT"))?.unwrap_or(DEFAULT_CORE_PORT);
        let core_grpc_port = parse_port("CORE_GRPC_PORT", optional("CORE_GRPC_PORT"))?
            .unwrap_or(DEFAULT_CORE_GRPC_PORT);

        Ok(Self {
            database_url,
            redis_url,
            qdrant_url,
            qdrant_api_key: optional("QDRANT_API_KEY"),
            embedding_base_url,
            embedding_api_key,
            embedding_model,
            embedding_dimensions,
            qdrant_code_collection: defaulted(
                "QDRANT_CODE_COLLECTION",
                DEFAULT_QDRANT_CODE_COLLECTION,
            ),
            qdrant_memory_collection: defaulted(
                "QDRANT_MEMORY_COLLECTION",
                DEFAULT_QDRANT_MEMORY_COLLECTION,
            ),
            qdrant_docs_collection: defaulted(
                "QDRANT_DOCS_COLLECTION",
                DEFAULT_QDRANT_DOCS_COLLECTION,
            ),
            vector_backend,
            vector_config_mode,
            vector_tuning_profile,
            indexing_batch_size,
            indexing_workers,
            reconcile_interval_seconds,
            workspace_root,
            app_env,
            core_host: defaulted("CORE_HOST", DEFAULT_CORE_HOST),
            core_port,
            core_grpc_host: defaulted("CORE_GRPC_HOST", DEFAULT_CORE_GRPC_HOST),
            core_grpc_port,
        })
    }

    /// Parse from the process environment.
    pub fn from_env() -> Result<Self, VectorStoreError> {
        Self::parse(&std::env::vars().collect())
    }

    pub fn listen_addr(&self) -> String {
        format!("{}:{}", self.core_host, self.core_port)
    }

    pub fn grpc_listen_addr(&self) -> String {
        format!("{}:{}", self.core_grpc_host, self.core_grpc_port)
    }

    /// The three collections Rust Core manages, in declaration order.
    pub fn collections(&self) -> Vec<String> {
        vec![
            self.qdrant_code_collection.clone(),
            self.qdrant_memory_collection.clone(),
            self.qdrant_docs_collection.clone(),
        ]
    }

    /// Secret-free fingerprint of the configuration values that determine
    /// consistency semantics, used by the qualification mechanism.
    ///
    /// Sorted, newline-joined, no trailing newline, so the same deployment
    /// always produces the same digest and any change invalidates qualification.
    pub fn config_fingerprint(&self) -> String {
        let lines = [
            format!("backend={}", self.vector_backend),
            format!("config_mode={}", self.vector_config_mode.as_str()),
            format!("dimensions={}", self.embedding_dimensions),
            format!("distance={}", Distance::Cosine.as_str()),
        ];
        crate::qualification::sha256_hex(lines.join("\n").as_bytes())
    }
}

fn missing(name: &str) -> VectorStoreError {
    VectorStoreError::config(format!("{} is required", name), "config")
}

fn invalid(name: &str, reason: &str) -> VectorStoreError {
    VectorStoreError::config(format!("{}: {}", name, reason), "config")
}

fn parse_port(name: &str, value: Option<String>) -> Result<Option<u16>, VectorStoreError> {
    value
        .map(|value| {
            value
                .parse::<u16>()
                .map_err(|_| invalid(name, "must be an integer between 0 and 65535"))
        })
        .transpose()
}

fn parse_range(
    name: &str,
    value: Option<String>,
    min: i64,
    max: i64,
    fallback: i64,
) -> Result<i64, VectorStoreError> {
    let raw = match value {
        Some(raw) => raw,
        None => return Ok(fallback),
    };
    let parsed: i64 = raw
        .parse()
        .map_err(|_| invalid(name, "must be an integer"))?;
    if parsed < min || parsed > max {
        return Err(invalid(
            name,
            &format!("must be between {} and {}", min, max),
        ));
    }
    Ok(parsed)
}
