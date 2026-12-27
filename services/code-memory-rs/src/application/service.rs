//! The transport-independent application service.
//!
//! [`ApplicationService`] is the single composition boundary between
//! transports and the domain services (PD-27). Transports adapt wire input
//! into [`commands`](super::commands) and [`queries`](super::queries), call
//! one use case here, and project the result; handlers never construct a
//! domain service themselves. Every use case accepts only application types
//! and returns an application result contract
//! ([`results`](super::results)) or [`AppError`], so the same service serves
//! the REST transport today and any transport added later.
//!
//! Domain results are mapped into the contracts inside this service; no
//! transport sees a persistence row type or a domain service result type.

use std::sync::Arc;

use sqlx::PgPool;
use uuid::Uuid;

use crate::application::commands::{CreateProject, IndexRepository, RegisterRepository};
use crate::application::errors::AppError;
use crate::application::queries::SearchCode;
use crate::application::results::{
    DependencyCheck, IndexRunResult, ProjectResult, ReadinessReport, RepositoryResult, SearchResult,
};
use crate::chunker::DEFAULT_CHUNK_LINES;
use crate::config::Settings;
use crate::contract::VectorStoreBackend;
use crate::discovery::DEFAULT_MAX_FILE_BYTES;
use crate::embedding::EmbeddingProvider;
use crate::indexing::{IndexingOptions, RepositoryIndexer};
use crate::registry::{ProjectRegistryService, RepositoryRegistryService};
use crate::search::{DEFAULT_SEARCH_LIMIT, SemanticSearchService};
use crate::sync::SyncService;

/// Shared application service behind every transport handler.
#[derive(Clone)]
pub struct ApplicationService {
    pool: PgPool,
    backend: Arc<dyn VectorStoreBackend>,
    embeddings: Arc<dyn EmbeddingProvider>,
    settings: Settings,
    qualified: bool,
}

impl ApplicationService {
    pub fn new(
        pool: PgPool,
        backend: Arc<dyn VectorStoreBackend>,
        embeddings: Arc<dyn EmbeddingProvider>,
        settings: Settings,
    ) -> Self {
        Self {
            pool,
            backend,
            embeddings,
            settings,
            qualified: true,
        }
    }

    // --- Commands ---

    /// Create a project.
    pub async fn create_project(&self, command: CreateProject) -> Result<ProjectResult, AppError> {
        let project = ProjectRegistryService::new(&self.pool)
            .create_project(
                &command.slug,
                &command.display_name,
                command.description.as_deref(),
            )
            .await?;
        Ok(project.into())
    }

    /// Register a repository under a project.
    pub async fn register_repository(
        &self,
        command: RegisterRepository,
    ) -> Result<RepositoryResult, AppError> {
        let repository = RepositoryRegistryService::new(&self.pool, &self.settings.workspace_root)
            .register_repository(
                command.project_id,
                Some(&command.remote_url),
                command.name.as_deref(),
                command.description.as_deref(),
                command.local_path.as_deref(),
            )
            .await?;
        Ok(repository.into())
    }

    /// Index one repository checkout into the shared code collection.
    pub async fn index_repository(
        &self,
        command: IndexRepository,
    ) -> Result<IndexRunResult, AppError> {
        let options = IndexingOptions {
            collection: self.settings.qdrant_code_collection.clone(),
            workspace_root: self.settings.workspace_root.clone(),
            chunk_lines: DEFAULT_CHUNK_LINES,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            batch_size: self.settings.indexing_batch_size.max(1) as usize,
            workers: self.settings.indexing_workers.max(1) as usize,
        };
        let sync = Arc::new(SyncService::new(
            self.backend.clone(),
            self.embeddings.clone(),
        ));
        let result = RepositoryIndexer::new(&self.pool, sync, options)
            .index(
                command.project_id,
                command.repository_id,
                command.branch.as_deref(),
            )
            .await?;
        Ok(result.into())
    }

    // --- Queries ---

    /// List every project, ordered by slug.
    pub async fn list_projects(&self) -> Result<Vec<ProjectResult>, AppError> {
        let projects = ProjectRegistryService::new(&self.pool)
            .list_projects()
            .await?;
        Ok(projects.into_iter().map(Into::into).collect())
    }

    /// Fetch one project by identifier.
    pub async fn get_project(&self, project_id: Uuid) -> Result<ProjectResult, AppError> {
        let project = ProjectRegistryService::new(&self.pool)
            .get_project(project_id)
            .await?;
        Ok(project.into())
    }

    /// List every repository under a project.
    pub async fn list_repositories(
        &self,
        project_id: Uuid,
    ) -> Result<Vec<RepositoryResult>, AppError> {
        let repositories =
            RepositoryRegistryService::new(&self.pool, &self.settings.workspace_root)
                .list_repositories(project_id)
                .await?;
        Ok(repositories.into_iter().map(Into::into).collect())
    }

    /// Fetch one repository by identifier.
    pub async fn get_repository(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
    ) -> Result<RepositoryResult, AppError> {
        let repository = RepositoryRegistryService::new(&self.pool, &self.settings.workspace_root)
            .get_repository(project_id, repository_id)
            .await?;
        Ok(repository.into())
    }

    /// Run one semantic search inside a project scope.
    pub async fn search_code(&self, query: SearchCode) -> Result<SearchResult, AppError> {
        let service = SemanticSearchService::new(
            self.pool.clone(),
            self.backend.clone(),
            self.embeddings.clone(),
            self.settings.qdrant_code_collection.clone(),
        );
        let outcome = service
            .search(
                query.project_id,
                &query.query,
                query.repository_id,
                query.branch.as_deref(),
                query.limit.unwrap_or(DEFAULT_SEARCH_LIMIT),
            )
            .await?;
        Ok(outcome.into())
    }

    // --- Readiness ---

    /// Probe every dependency and report the structured result.
    ///
    /// The transport projects the report onto its wire shape; this method
    /// never formats a response.
    pub async fn readiness(&self) -> ReadinessReport {
        let mut checks: Vec<DependencyCheck> = Vec::new();
        let mut ready = self.qualified;

        match self.pool.acquire().await {
            Ok(_) => checks.push(DependencyCheck {
                name: "postgres".to_string(),
                available: true,
                ..DependencyCheck::default()
            }),
            Err(_) => {
                ready = false;
                checks.push(DependencyCheck {
                    name: "postgres".to_string(),
                    available: false,
                    ..DependencyCheck::default()
                });
            }
        }

        match self.backend.health().await {
            Ok(report) => checks.push(DependencyCheck {
                name: self.backend.name().to_string(),
                available: true,
                collections: Some(report.collections),
                ..DependencyCheck::default()
            }),
            Err(error) => {
                ready = false;
                checks.push(DependencyCheck {
                    name: self.backend.name().to_string(),
                    available: false,
                    kind: Some(error.kind().to_string()),
                    message: Some(error.to_string()),
                    ..DependencyCheck::default()
                });
            }
        }

        match self.embeddings.check().await {
            Ok(check) => checks.push(DependencyCheck {
                name: "embeddings".to_string(),
                available: true,
                models_available: Some(check.models_available),
                model_count: Some(check.model_count),
                ..DependencyCheck::default()
            }),
            Err(error) => {
                ready = false;
                checks.push(DependencyCheck {
                    name: "embeddings".to_string(),
                    available: false,
                    message: Some(error.to_string()),
                    ..DependencyCheck::default()
                });
            }
        }

        ReadinessReport { ready, checks }
    }
}
