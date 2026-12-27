//! The Tonic/Protobuf gRPC transport (P4c), serving the versioned
//! `code_memory.v1` contract over HTTP/2.
//!
//! Like the REST transport, this module is a thin adapter: each RPC parses
//! its request into an application command or query, calls exactly one
//! [`ApplicationService`](crate::application::service::ApplicationService)
//! use case, and projects the application result onto the generated Protobuf
//! message. No domain logic lives here, and no transport type crosses into
//! the application layer.
//!
//! RPC-to-REST mapping (equivalent semantics, idiomatic transport status):
//!
//! | RPC                | REST                              |
//! |--------------------|-----------------------------------|
//! | CreateProject      | POST   /projects                  |
//! | ListProjects       | GET    /projects                  |
//! | GetProject         | GET    /projects/{project_id}     |
//! | RegisterRepository | POST   /projects/{project_id}/repositories |
//! | ListRepositories   | GET    /projects/{project_id}/repositories |
//! | GetRepository      | GET    /projects/{project_id}/repositories/{repository_id} |
//! | IndexRepository    | POST   /projects/{project_id}/repositories/{repository_id}/index |
//! | SearchCode         | POST   /projects/{project_id}/search |
//! | GetReadiness       | GET    /health/ready              |
//!
//! Failures map through [`errors`](self::errors): a deterministic status code
//! per category with the Conflict split pinned in `errors.proto`, plus a
//! serialized `ErrorDetail` (in a `google.protobuf.Any` carrier) in the status
//! details carrying the stable application error code, identical to the REST
//! `error_code` value.
//!
//! `GetReadiness` always answers `OK` and reports readiness inside the
//! payload: the application use case
//! ([`ApplicationService::readiness`](crate::application::service::ApplicationService::readiness))
//! is infallible, mirroring REST's `200`-with-body shape rather than REST's
//! `503`-when-not-ready projection, which would lose the structured per-check
//! report on the gRPC transport.

use std::sync::Arc;

use chrono::{DateTime, SecondsFormat, Utc};

use crate::application::commands::{CreateProject, IndexRepository, RegisterRepository};
use crate::application::errors::AppError;
use crate::application::queries::SearchCode;
use crate::application::results::{
    DependencyCheck, IndexFailureResult, IndexRunResult, ProjectResult, ReadinessReport,
    RepositoryResult, SearchResult, SearchResultHit,
};
use crate::application::service::ApplicationService;

pub mod errors;

/// The generated `code_memory.v1` messages and service, compiled at build
/// time by `build.rs` from the canonical contract in `proto/`.
pub mod pb {
    tonic::include_proto!("code_memory.v1");
}

/// The gRPC adapter around the shared application service.
#[derive(Clone)]
pub struct GrpcService {
    service: Arc<ApplicationService>,
}

/// Wrap the application service into the generated gRPC server, mirroring
/// [`transport::rest::router`](crate::transport::rest::router) as the single
/// construction point the binary uses.
pub fn service(
    service: ApplicationService,
) -> pb::code_memory_service_server::CodeMemoryServiceServer<GrpcService> {
    pb::code_memory_service_server::CodeMemoryServiceServer::new(GrpcService {
        service: Arc::new(service),
    })
}

/// Parse a wire UUID identifier, failing with the same application error the
/// REST transport raises for a malformed identifier, so both transports
/// agree on the status and stable error code.
fn parse_uuid(value: &str) -> Result<uuid::Uuid, AppError> {
    uuid::Uuid::parse_str(value).map_err(|_| AppError::tool_input("identifier must be a UUID"))
}

/// Render a timestamp as RFC 3339 UTC, identical to the REST serialization.
fn to_wire_time(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::AutoSi, true)
}

impl From<ProjectResult> for pb::Project {
    fn from(project: ProjectResult) -> Self {
        Self {
            id: project.id.to_string(),
            slug: project.slug,
            display_name: project.display_name,
            description: project.description,
            created_at: to_wire_time(project.created_at),
            updated_at: to_wire_time(project.updated_at),
        }
    }
}

impl From<RepositoryResult> for pb::Repository {
    fn from(repository: RepositoryResult) -> Self {
        Self {
            id: repository.id.to_string(),
            project_id: repository.project_id.to_string(),
            canonical_key: repository.canonical_key,
            remote_url: repository.remote_url,
            name: repository.name,
            description: repository.description,
            local_path: repository.local_path,
            created_at: to_wire_time(repository.created_at),
            updated_at: to_wire_time(repository.updated_at),
        }
    }
}

impl From<IndexFailureResult> for pb::IndexFailure {
    fn from(failure: IndexFailureResult) -> Self {
        Self {
            scope: failure.scope.to_string(),
            reason: failure.reason.to_string(),
            path: failure.path,
            record_id: failure.record_id,
            stage: failure.stage,
        }
    }
}

impl From<IndexRunResult> for pb::IndexRun {
    fn from(run: IndexRunResult) -> Self {
        Self {
            project_id: run.project_id,
            repository_id: run.repository_id,
            repository_name: run.repository_name,
            branch: run.branch,
            commit_sha: run.commit_sha,
            run_id: run.run_id,
            run_status: run.run_status,
            files_discovered: run.files_discovered as u64,
            files_indexed: run.files_indexed as u64,
            files_skipped: run.files_skipped as u64,
            chunks_persisted: run.chunks_persisted as u64,
            vectors_synced: run.vectors_synced as u64,
            truncated: run.truncated,
            skipped_reasons: run
                .skipped_reasons
                .into_iter()
                .map(|(reason, count)| (reason, count as u64))
                .collect(),
            failures: run.failures.into_iter().map(Into::into).collect(),
            failures_total: run.failures_total as u64,
            elapsed_ms: run.elapsed_ms as u64,
        }
    }
}

impl From<SearchResultHit> for pb::SearchHit {
    fn from(hit: SearchResultHit) -> Self {
        Self {
            chunk_id: hit.chunk_id,
            repository_id: hit.repository_id,
            repository_name: hit.repository_name,
            branch: hit.branch,
            commit_sha: hit.commit_sha,
            file_path: hit.file_path,
            start_line: hit.start_line,
            end_line: hit.end_line,
            language: hit.language,
            score: hit.score,
            snippet: hit.snippet,
        }
    }
}

impl From<SearchResult> for pb::SearchResult {
    fn from(result: SearchResult) -> Self {
        Self {
            hits: result.hits.into_iter().map(Into::into).collect(),
            stale_dropped: result.stale_dropped as u64,
        }
    }
}

impl From<DependencyCheck> for pb::DependencyCheck {
    fn from(check: DependencyCheck) -> Self {
        Self {
            name: check.name,
            available: check.available,
            collections: check
                .collections
                .map(|collections| collections.into_iter().collect())
                .unwrap_or_default(),
            kind: check.kind,
            message: check.message,
            models_available: check.models_available,
            model_count: check.model_count.map(|count| count as u64),
        }
    }
}

impl From<ReadinessReport> for pb::ReadinessReport {
    fn from(report: ReadinessReport) -> Self {
        Self {
            ready: report.ready,
            checks: report.checks.into_iter().map(Into::into).collect(),
        }
    }
}

#[tonic::async_trait]
impl pb::code_memory_service_server::CodeMemoryService for GrpcService {
    async fn create_project(
        &self,
        request: tonic::Request<pb::CreateProjectRequest>,
    ) -> Result<tonic::Response<pb::Project>, tonic::Status> {
        let request = request.into_inner();
        let project = self
            .service
            .create_project(CreateProject {
                slug: request.slug,
                display_name: request.display_name,
                description: request.description,
            })
            .await?;
        Ok(tonic::Response::new(project.into()))
    }

    async fn list_projects(
        &self,
        _request: tonic::Request<pb::ListProjectsRequest>,
    ) -> Result<tonic::Response<pb::ListProjectsResponse>, tonic::Status> {
        let projects = self.service.list_projects().await?;
        Ok(tonic::Response::new(pb::ListProjectsResponse {
            projects: projects.into_iter().map(Into::into).collect(),
        }))
    }

    async fn get_project(
        &self,
        request: tonic::Request<pb::GetProjectRequest>,
    ) -> Result<tonic::Response<pb::Project>, tonic::Status> {
        let project = self
            .service
            .get_project(parse_uuid(&request.into_inner().project_id)?)
            .await?;
        Ok(tonic::Response::new(project.into()))
    }

    async fn register_repository(
        &self,
        request: tonic::Request<pb::RegisterRepositoryRequest>,
    ) -> Result<tonic::Response<pb::Repository>, tonic::Status> {
        let request = request.into_inner();
        let repository = self
            .service
            .register_repository(RegisterRepository {
                project_id: parse_uuid(&request.project_id)?,
                remote_url: request.remote_url,
                name: request.name,
                description: request.description,
                local_path: request.local_path,
            })
            .await?;
        Ok(tonic::Response::new(repository.into()))
    }

    async fn list_repositories(
        &self,
        request: tonic::Request<pb::ListRepositoriesRequest>,
    ) -> Result<tonic::Response<pb::ListRepositoriesResponse>, tonic::Status> {
        let repositories = self
            .service
            .list_repositories(parse_uuid(&request.into_inner().project_id)?)
            .await?;
        Ok(tonic::Response::new(pb::ListRepositoriesResponse {
            repositories: repositories.into_iter().map(Into::into).collect(),
        }))
    }

    async fn get_repository(
        &self,
        request: tonic::Request<pb::GetRepositoryRequest>,
    ) -> Result<tonic::Response<pb::Repository>, tonic::Status> {
        let request = request.into_inner();
        let repository = self
            .service
            .get_repository(
                parse_uuid(&request.project_id)?,
                parse_uuid(&request.repository_id)?,
            )
            .await?;
        Ok(tonic::Response::new(repository.into()))
    }

    async fn index_repository(
        &self,
        request: tonic::Request<pb::IndexRepositoryRequest>,
    ) -> Result<tonic::Response<pb::IndexRun>, tonic::Status> {
        let request = request.into_inner();
        let run = self
            .service
            .index_repository(IndexRepository {
                project_id: parse_uuid(&request.project_id)?,
                repository_id: parse_uuid(&request.repository_id)?,
                branch: request.branch,
            })
            .await?;
        Ok(tonic::Response::new(run.into()))
    }

    async fn search_code(
        &self,
        request: tonic::Request<pb::SearchCodeRequest>,
    ) -> Result<tonic::Response<pb::SearchResult>, tonic::Status> {
        let request = request.into_inner();
        let result = self
            .service
            .search_code(SearchCode {
                project_id: parse_uuid(&request.project_id)?,
                query: request.query,
                repository_id: request
                    .repository_id
                    .map(|id| parse_uuid(&id))
                    .transpose()?,
                branch: request.branch,
                limit: request.limit,
            })
            .await?;
        Ok(tonic::Response::new(result.into()))
    }

    async fn get_readiness(
        &self,
        _request: tonic::Request<pb::GetReadinessRequest>,
    ) -> Result<tonic::Response<pb::ReadinessReport>, tonic::Status> {
        let report = self.service.readiness().await;
        Ok(tonic::Response::new(report.into()))
    }
}
