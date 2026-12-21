//! Registry domain services over the existing PostgreSQL schema.
//!
//! Mirrors `code_memory.registry` (identity, projects, repositories, branches)
//! with the same validation order, error vocabulary, and conflict-resolution
//! rules. Rust Core never owns the schema (ADR-006): every statement targets
//! tables the Python migrations created, and uniqueness violations are resolved
//! by re-resolving the conflicting identity internally, exactly as the Python
//! services do. Raw database text never escapes this module.

use std::sync::OnceLock;

use regex::Regex;
use sqlx::PgPool;
use uuid::Uuid;

use crate::apperror::AppError;
use crate::pg::{Project, Repository, RepositoryBranch};

pub const LOCAL_KEY_PREFIX: &str = "local:";
pub const MAX_CANONICAL_KEY_LENGTH: usize = 512;
pub const MAX_REMOTE_URL_LENGTH: usize = 2048;
pub const MAX_LOCAL_PATH_LENGTH: usize = 4096;
pub const MAX_NAME_LENGTH: usize = 200;
pub const MAX_SLUG_LENGTH: usize = 64;
pub const MAX_DISPLAY_NAME_LENGTH: usize = 200;
pub const MAX_BRANCH_NAME_LENGTH: usize = 255;

const ALLOWED_SCHEMES: &[&str] = &["http", "https", "ssh", "git"];

fn scp_like_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?P<user>[^@/:]+)@(?P<host>[^/:]+):(?P<path>.+)$")
            .expect("scp-like pattern is a valid regex")
    })
}

fn slug_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[a-z0-9][a-z0-9-]{1,62}[a-z0-9]$").expect("slug pattern is a valid regex")
    })
}

pub(crate) fn sha_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[0-9a-fA-F]{40}$").expect("sha pattern is a valid regex"))
}

fn segment_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").expect("segment pattern is a valid regex")
    })
}

fn host_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9._-]*$").expect("host pattern is a valid regex"))
}

fn reject(reason: &str) -> AppError {
    // Error messages describe the failure category only; the raw URL is never
    // echoed because remote URLs may contain credentials (ADR-004).
    AppError::invalid_canonical_key(reason)
}

/// Strip an optional `:port` from a netloc host, honouring IPv6 brackets,
/// mirroring `urlsplit(...).hostname`.
fn strip_port(hostport: &str) -> String {
    if let Some(rest) = hostport.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return rest[..end].to_string();
        }
        return hostport.to_string();
    }
    hostport
        .split_once(':')
        .map(|(host, _)| host.to_string())
        .unwrap_or_else(|| hostport.to_string())
}

/// Split a remote URL into `(host, path)` exactly as
/// `code_memory.registry.identity._split_host_and_path` does.
fn split_host_and_path(url: &str) -> Result<(String, String), AppError> {
    if let Some((scheme, rest)) = url.split_once("://") {
        if !ALLOWED_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()) {
            return Err(reject("remote_url scheme is not supported"));
        }
        // urlsplit ends the netloc at the first '/', '?', or '#'.
        let netloc_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (netloc, remainder) = rest.split_at(netloc_end);
        // Python's urlsplit takes the userinfo as everything before the LAST '@'
        // and splits it at the first ':'; password is checked before username.
        let (username, password, hostport) = match netloc.rsplit_once('@') {
            Some((userinfo, host)) => match userinfo.split_once(':') {
                Some((user, pass)) => (Some(user.to_string()), Some(pass.to_string()), host),
                None => (Some(userinfo.to_string()), None, host),
            },
            None => (None, None, netloc),
        };
        if password.is_some() {
            return Err(reject("remote_url must not contain credentials"));
        }
        if username.is_some_and(|user| user != "git") {
            return Err(reject("remote_url must not contain credentials"));
        }
        // urlsplit splits the remainder into path, query, and fragment; an
        // empty query or empty fragment is falsy and therefore allowed.
        let (path_part, query, fragment) = {
            let hash_idx = remainder.find('#');
            let (before_hash, fragment) = match hash_idx {
                Some(i) => (&remainder[..i], &remainder[i + 1..]),
                None => (remainder, ""),
            };
            let q_idx = before_hash.find('?');
            let (path_part, query) = match q_idx {
                Some(i) => (&before_hash[..i], &before_hash[i + 1..]),
                None => (before_hash, ""),
            };
            (path_part, query, fragment)
        };
        if !query.is_empty() || !fragment.is_empty() {
            return Err(reject("remote_url must not contain a query or fragment"));
        }
        let host = strip_port(hostport);
        if host.is_empty() {
            return Err(reject("remote_url must include a host"));
        }
        return Ok((host.to_lowercase(), path_part.to_string()));
    }
    if let Some(captures) = scp_like_re().captures(url) {
        let host = captures
            .name("host")
            .map(|m| m.as_str().to_lowercase())
            .unwrap_or_default();
        let path = captures
            .name("path")
            .map(|m| m.as_str())
            .unwrap_or("")
            .to_string();
        return Ok((host, path));
    }
    let (host_part, path) = match url.split_once('/') {
        Some((host, after)) => (host, format!("/{after}")),
        None => return Err(reject("remote_url must include a repository path")),
    };
    if host_part.contains('@') || host_part.contains(':') {
        return Err(reject("remote_url form is not recognized"));
    }
    Ok((host_part.to_lowercase(), path))
}

/// Derive the ADR-004 canonical identity: ``host/org/repo``.
///
/// Mirrors `code_memory.registry.identity.normalize_canonical_key`: accepts
/// https/http/ssh/git URLs, scp-like ``git@host:org/repo`` forms, and bare
/// ``host/org/repo`` strings. The result carries no scheme, no credentials, no
/// trailing ``.git``, and never begins with the reserved ``local:`` prefix
/// used by the unapproved local-only scheme (OQ-9).
pub fn normalize_canonical_key(remote_url: &str) -> Result<String, AppError> {
    let url = remote_url.trim();
    if url.is_empty() {
        return Err(reject("remote_url must be a non-empty string"));
    }
    if url.chars().count() > MAX_REMOTE_URL_LENGTH {
        return Err(reject("remote_url exceeds the maximum supported length"));
    }
    if url.chars().any(|c| c.is_whitespace() || (c as u32) < 32) {
        return Err(reject(
            "remote_url must not contain whitespace or control characters",
        ));
    }

    let (host, path) = split_host_and_path(url)?;
    if !host_re().is_match(&host) {
        return Err(reject("remote_url host is not valid"));
    }

    let path = path.trim_matches('/');
    let path = if path.to_lowercase().ends_with(".git") {
        &path[..path.len() - ".git".len()]
    } else {
        path
    };
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() != 2 || !segments.iter().all(|s| segment_re().is_match(s)) {
        return Err(reject("remote_url path must be exactly org/repo"));
    }

    let canonical_key = format!("{}/{}/{}", host, segments[0], segments[1]);
    if canonical_key.starts_with(LOCAL_KEY_PREFIX) {
        return Err(reject(
            "canonical_key must not use the reserved local: prefix",
        ));
    }
    if canonical_key.len() > MAX_CANONICAL_KEY_LENGTH {
        return Err(reject("canonical_key exceeds the maximum supported length"));
    }
    Ok(canonical_key)
}

/// Normalize an absolute path the way `posixpath.normpath` does: collapse
/// repeated separators, resolve `.` and `..`, and preserve at most two leading
/// slashes as POSIX allows.
fn posix_normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let bytes = path.as_bytes();
    let mut leading = 0;
    while leading < bytes.len() && bytes[leading] == b'/' {
        leading += 1;
    }
    if leading >= 3 {
        leading = 1;
    }
    let body = &path[leading..];
    let mut components: Vec<&str> = Vec::new();
    for segment in body.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                components.pop();
            }
            other => components.push(other),
        }
    }
    let mut result = String::new();
    if leading > 0 {
        result.push_str(&"/".repeat(leading));
    }
    result.push_str(&components.join("/"));
    if result.is_empty() {
        return ".".to_string();
    }
    result
}

/// Return the normalized local path, or None; reject anything outside the
/// workspace. Mirrors `code_memory.registry.identity.validate_local_path`.
pub fn validate_local_path(
    local_path: Option<&str>,
    workspace_root: &str,
) -> Result<Option<String>, AppError> {
    let local_path = match local_path {
        None => return Ok(None),
        Some("") => {
            return Err(AppError::invalid_local_path(
                "local_path must be a non-empty absolute path",
            ));
        }
        Some(path) => path,
    };
    if !local_path.starts_with('/') {
        return Err(AppError::invalid_local_path(
            "local_path must be an absolute path",
        ));
    }
    let root = workspace_root.trim_end_matches('/');
    let root = if root.is_empty() { "/" } else { root };
    let normalized = posix_normpath(local_path);
    if normalized != root && !normalized.starts_with(&format!("{root}/")) {
        return Err(AppError::invalid_local_path(
            "local_path must be inside the configured workspace root",
        ));
    }
    if normalized.len() > MAX_LOCAL_PATH_LENGTH {
        return Err(AppError::invalid_local_path(
            "local_path exceeds the maximum supported length",
        ));
    }
    Ok(Some(normalized))
}

pub(crate) fn is_database_error(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(_))
}

pub(crate) fn map_sqlx<T>(
    stage: &'static str,
    result: Result<T, sqlx::Error>,
) -> Result<T, AppError> {
    result.map_err(|error| {
        tracing::warn!(stage, %error, "registry database operation failed");
        AppError::registry_error(format!("{stage} failed"))
    })
}

const PROJECT_COLUMNS: &str = "id, slug, display_name, description, created_at, updated_at";
pub(crate) const REPOSITORY_COLUMNS: &str = "id, project_id, canonical_key, remote_url, name, description, local_path, created_at, updated_at";
const BRANCH_COLUMNS: &str =
    "id, repository_id, branch_name, head_commit_sha, is_default, created_at, updated_at";

fn validate_project_fields(slug: &str, display_name: &str) -> Result<(), AppError> {
    if !slug_re().is_match(slug) || slug.chars().count() > MAX_SLUG_LENGTH {
        return Err(AppError::invalid_registry_input(
            "slug does not match the required pattern",
        ));
    }
    if display_name.is_empty() || display_name.chars().count() > MAX_DISPLAY_NAME_LENGTH {
        return Err(AppError::invalid_registry_input(
            "display_name has an invalid length",
        ));
    }
    Ok(())
}

pub struct ProjectRegistryService<'a> {
    pool: &'a PgPool,
}

impl<'a> ProjectRegistryService<'a> {
    pub fn new(pool: &'a PgPool) -> Self {
        Self { pool }
    }

    pub async fn create_project(
        &self,
        slug: &str,
        display_name: &str,
        description: Option<&str>,
    ) -> Result<Project, AppError> {
        validate_project_fields(slug, display_name)?;
        let query = format!(
            "INSERT INTO projects (id, slug, display_name, description, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, now(), now()) RETURNING {PROJECT_COLUMNS}"
        );
        let result = sqlx::query_as::<_, Project>(&query)
            .bind(Uuid::now_v7())
            .bind(slug)
            .bind(display_name)
            .bind(description)
            .fetch_one(self.pool)
            .await;
        match result {
            Ok(project) => Ok(project),
            Err(error) if is_database_error(&error) => Err(AppError::project_slug_conflict(slug)),
            Err(error) => {
                tracing::warn!(%error, "project creation failed");
                Err(AppError::registry_error("project creation failed"))
            }
        }
    }

    pub async fn list_projects(&self) -> Result<Vec<Project>, AppError> {
        let query = format!("SELECT {PROJECT_COLUMNS} FROM projects ORDER BY slug");
        map_sqlx(
            "project listing",
            sqlx::query_as::<_, Project>(&query)
                .fetch_all(self.pool)
                .await,
        )
    }

    pub async fn get_project(&self, project_id: Uuid) -> Result<Project, AppError> {
        let query = format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE id = $1");
        let project = map_sqlx(
            "project lookup",
            sqlx::query_as::<_, Project>(&query)
                .bind(project_id)
                .fetch_optional(self.pool)
                .await,
        )?;
        project.ok_or_else(|| AppError::project_not_found(&project_id.to_string()))
    }

    pub async fn update_project(
        &self,
        project_id: Uuid,
        display_name: &str,
        description: Option<&str>,
    ) -> Result<Project, AppError> {
        if display_name.is_empty() || display_name.chars().count() > MAX_DISPLAY_NAME_LENGTH {
            return Err(AppError::invalid_registry_input(
                "display_name has an invalid length",
            ));
        }
        let query = format!(
            "UPDATE projects SET display_name = $2, description = $3, updated_at = now() \
             WHERE id = $1 RETURNING {PROJECT_COLUMNS}"
        );
        let project = map_sqlx(
            "project update",
            sqlx::query_as::<_, Project>(&query)
                .bind(project_id)
                .bind(display_name)
                .bind(description)
                .fetch_optional(self.pool)
                .await,
        )?;
        project.ok_or_else(|| AppError::project_not_found(&project_id.to_string()))
    }
}

pub struct RepositoryRegistryService<'a> {
    pool: &'a PgPool,
    workspace_root: String,
}

impl<'a> RepositoryRegistryService<'a> {
    pub fn new(pool: &'a PgPool, workspace_root: &str) -> Self {
        Self {
            pool,
            workspace_root: workspace_root.to_string(),
        }
    }

    /// Register a repository under the remote-backed duplicate-registration
    /// contract of data-model.md §2. The database unique constraint
    /// ``uq_repositories_canonical_key`` is the authoritative guard; on a
    /// uniqueness violation the existing canonical identity is re-resolved
    /// internally and the same-project (idempotent) or different-project
    /// (structured conflict) outcome is applied. Raw database exceptions never
    /// escape this API.
    pub async fn register_repository(
        &self,
        project_id: Uuid,
        remote_url: Option<&str>,
        name: Option<&str>,
        description: Option<&str>,
        local_path: Option<&str>,
    ) -> Result<Repository, AppError> {
        let remote_url = match remote_url {
            Some(url) => url,
            None => return Err(AppError::local_only_registration()),
        };
        if remote_url.chars().count() > MAX_REMOTE_URL_LENGTH {
            return Err(AppError::invalid_registry_input(
                "remote_url has an invalid length",
            ));
        }
        let canonical_key = normalize_canonical_key(remote_url)?;
        let checked_local_path = validate_local_path(local_path, &self.workspace_root)?;
        let resolved_name: String = match name {
            Some(name) => name.to_string(),
            None => canonical_key
                .rsplit_once('/')
                .map(|(_, last)| last.to_string())
                .unwrap_or_default(),
        };
        if resolved_name.is_empty() || resolved_name.chars().count() > MAX_NAME_LENGTH {
            return Err(AppError::invalid_registry_input(
                "name has an invalid length",
            ));
        }

        self.require_project(project_id).await?;
        let query = format!(
            "INSERT INTO repositories (id, project_id, canonical_key, remote_url, name, \
             description, local_path, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, now(), now()) RETURNING {REPOSITORY_COLUMNS}"
        );
        let result = sqlx::query_as::<_, Repository>(&query)
            .bind(Uuid::now_v7())
            .bind(project_id)
            .bind(&canonical_key)
            .bind(remote_url)
            .bind(&resolved_name)
            .bind(description)
            .bind(checked_local_path)
            .fetch_one(self.pool)
            .await;
        match result {
            Ok(repository) => Ok(repository),
            Err(error) if is_database_error(&error) => {
                self.resolve_duplicate(project_id, &canonical_key).await
            }
            Err(error) => {
                tracing::warn!(%error, "repository registration failed");
                Err(AppError::registry_error("repository registration failed"))
            }
        }
    }

    pub async fn relocate_repository(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        local_path: &str,
    ) -> Result<Repository, AppError> {
        let checked = validate_local_path(Some(local_path), &self.workspace_root)?;
        let checked = match checked {
            Some(path) => path,
            None => {
                return Err(AppError::invalid_registry_input(
                    "relocation requires an explicit local_path",
                ));
            }
        };
        self.require_repository(project_id, repository_id).await?;
        let query = format!(
            "UPDATE repositories SET local_path = $3, updated_at = now() \
             WHERE id = $1 AND project_id = $2 RETURNING {REPOSITORY_COLUMNS}"
        );
        let repository = map_sqlx(
            "repository relocation",
            sqlx::query_as::<_, Repository>(&query)
                .bind(repository_id)
                .bind(project_id)
                .bind(&checked)
                .fetch_optional(self.pool)
                .await,
        )?;
        repository.ok_or_else(|| AppError::repository_not_found(&repository_id.to_string()))
    }

    pub async fn update_repository(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        name: &str,
        description: Option<&str>,
    ) -> Result<Repository, AppError> {
        if name.is_empty() || name.chars().count() > MAX_NAME_LENGTH {
            return Err(AppError::invalid_registry_input(
                "name has an invalid length",
            ));
        }
        self.require_repository(project_id, repository_id).await?;
        let query = format!(
            "UPDATE repositories SET name = $3, description = $4, updated_at = now() \
             WHERE id = $1 AND project_id = $2 RETURNING {REPOSITORY_COLUMNS}"
        );
        let repository = map_sqlx(
            "repository update",
            sqlx::query_as::<_, Repository>(&query)
                .bind(repository_id)
                .bind(project_id)
                .bind(name)
                .bind(description)
                .fetch_optional(self.pool)
                .await,
        )?;
        repository.ok_or_else(|| AppError::repository_not_found(&repository_id.to_string()))
    }

    pub async fn list_repositories(&self, project_id: Uuid) -> Result<Vec<Repository>, AppError> {
        self.require_project(project_id).await?;
        let query = format!(
            "SELECT {REPOSITORY_COLUMNS} FROM repositories WHERE project_id = $1 ORDER BY name"
        );
        map_sqlx(
            "repository listing",
            sqlx::query_as::<_, Repository>(&query)
                .bind(project_id)
                .fetch_all(self.pool)
                .await,
        )
    }

    pub async fn get_repository(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
    ) -> Result<Repository, AppError> {
        self.require_repository(project_id, repository_id).await
    }

    async fn resolve_duplicate(
        &self,
        project_id: Uuid,
        canonical_key: &str,
    ) -> Result<Repository, AppError> {
        let query =
            format!("SELECT {REPOSITORY_COLUMNS} FROM repositories WHERE canonical_key = $1");
        let existing = map_sqlx(
            "duplicate resolution",
            sqlx::query_as::<_, Repository>(&query)
                .bind(canonical_key)
                .fetch_optional(self.pool)
                .await,
        )?;
        let existing = match existing {
            Some(existing) => existing,
            None => return Err(AppError::registry_error("repository registration failed")),
        };
        if existing.project_id == project_id {
            return Ok(existing);
        }
        Err(AppError::repository_identity_conflict(canonical_key))
    }

    async fn require_project(&self, project_id: Uuid) -> Result<Project, AppError> {
        let query = format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE id = $1");
        let project = map_sqlx(
            "project lookup",
            sqlx::query_as::<_, Project>(&query)
                .bind(project_id)
                .fetch_optional(self.pool)
                .await,
        )?;
        project.ok_or_else(|| AppError::project_not_found(&project_id.to_string()))
    }

    async fn require_repository(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
    ) -> Result<Repository, AppError> {
        let query = format!(
            "SELECT {REPOSITORY_COLUMNS} FROM repositories WHERE id = $1 AND project_id = $2"
        );
        let repository = map_sqlx(
            "repository lookup",
            sqlx::query_as::<_, Repository>(&query)
                .bind(repository_id)
                .bind(project_id)
                .fetch_optional(self.pool)
                .await,
        )?;
        repository.ok_or_else(|| AppError::repository_not_found(&repository_id.to_string()))
    }
}

pub struct BranchRegistryService<'a> {
    pool: &'a PgPool,
}

impl<'a> BranchRegistryService<'a> {
    pub fn new(pool: &'a PgPool) -> Self {
        Self { pool }
    }

    pub async fn create_branch(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        branch_name: &str,
        head_commit_sha: &str,
        is_default: bool,
    ) -> Result<RepositoryBranch, AppError> {
        if branch_name.trim().is_empty() {
            return Err(AppError::invalid_registry_input(
                "branch_name must be a non-empty string",
            ));
        }
        if branch_name.chars().count() > MAX_BRANCH_NAME_LENGTH {
            return Err(AppError::invalid_registry_input(
                "branch_name has an invalid length",
            ));
        }
        if !sha_re().is_match(head_commit_sha) {
            return Err(AppError::invalid_registry_input(
                "head_commit_sha must be a 40-character hex digest",
            ));
        }
        self.require_repository(project_id, repository_id).await?;
        let query = format!(
            "INSERT INTO repository_branches (id, repository_id, branch_name, head_commit_sha, \
             is_default, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, now(), now()) RETURNING {BRANCH_COLUMNS}"
        );
        let result = sqlx::query_as::<_, RepositoryBranch>(&query)
            .bind(Uuid::now_v7())
            .bind(repository_id)
            .bind(branch_name)
            .bind(head_commit_sha)
            .bind(is_default)
            .fetch_one(self.pool)
            .await;
        match result {
            Ok(branch) => Ok(branch),
            Err(error) if is_database_error(&error) => {
                self.resolve_branch_conflict(repository_id, branch_name, is_default)
                    .await
            }
            Err(error) => {
                tracing::warn!(%error, "branch registration failed");
                Err(AppError::registry_error("branch registration failed"))
            }
        }
    }

    pub async fn update_head_commit(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        branch_id: Uuid,
        head_commit_sha: &str,
    ) -> Result<RepositoryBranch, AppError> {
        if !sha_re().is_match(head_commit_sha) {
            return Err(AppError::invalid_registry_input(
                "head_commit_sha must be a 40-character hex digest",
            ));
        }
        let branch = self
            .require_branch(project_id, repository_id, branch_id)
            .await?;
        if branch.head_commit_sha == head_commit_sha {
            return Ok(branch);
        }
        let query = format!(
            "UPDATE repository_branches SET head_commit_sha = $3, updated_at = now() \
             WHERE id = $1 AND repository_id = $2 RETURNING {BRANCH_COLUMNS}"
        );
        let updated = map_sqlx(
            "head commit update",
            sqlx::query_as::<_, RepositoryBranch>(&query)
                .bind(branch_id)
                .bind(repository_id)
                .bind(head_commit_sha)
                .fetch_optional(self.pool)
                .await,
        )?;
        updated.ok_or_else(|| AppError::branch_not_found(&branch_id.to_string()))
    }

    pub async fn set_default_branch(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        branch_id: Uuid,
    ) -> Result<RepositoryBranch, AppError> {
        self.require_branch(project_id, repository_id, branch_id)
            .await?;
        let clear = map_sqlx(
            "default branch clear",
            sqlx::query(
                "UPDATE repository_branches SET is_default = false, updated_at = now() \
                 WHERE repository_id = $1 AND is_default",
            )
            .bind(repository_id)
            .execute(self.pool)
            .await,
        )?;
        tracing::debug!(
            cleared = clear.rows_affected(),
            "cleared previous default branch"
        );
        let query = format!(
            "UPDATE repository_branches SET is_default = true, updated_at = now() \
             WHERE id = $1 AND repository_id = $2 RETURNING {BRANCH_COLUMNS}"
        );
        let updated = map_sqlx(
            "default branch set",
            sqlx::query_as::<_, RepositoryBranch>(&query)
                .bind(branch_id)
                .bind(repository_id)
                .fetch_optional(self.pool)
                .await,
        )?;
        updated.ok_or_else(|| AppError::branch_not_found(&branch_id.to_string()))
    }

    pub async fn list_branches(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
    ) -> Result<Vec<RepositoryBranch>, AppError> {
        self.require_repository(project_id, repository_id).await?;
        let query = format!(
            "SELECT {BRANCH_COLUMNS} FROM repository_branches WHERE repository_id = $1 \
             ORDER BY branch_name"
        );
        map_sqlx(
            "branch listing",
            sqlx::query_as::<_, RepositoryBranch>(&query)
                .bind(repository_id)
                .fetch_all(self.pool)
                .await,
        )
    }

    pub async fn get_branch(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        branch_id: Uuid,
    ) -> Result<RepositoryBranch, AppError> {
        self.require_branch(project_id, repository_id, branch_id)
            .await
    }

    async fn resolve_branch_conflict(
        &self,
        repository_id: Uuid,
        branch_name: &str,
        is_default: bool,
    ) -> Result<RepositoryBranch, AppError> {
        let query = format!(
            "SELECT {BRANCH_COLUMNS} FROM repository_branches \
             WHERE repository_id = $1 AND branch_name = $2"
        );
        let existing = map_sqlx(
            "branch conflict resolution",
            sqlx::query_as::<_, RepositoryBranch>(&query)
                .bind(repository_id)
                .bind(branch_name)
                .fetch_optional(self.pool)
                .await,
        )?;
        if existing.is_some() {
            return Err(AppError::branch_already_exists(branch_name));
        }
        if is_default {
            let default_query = format!(
                "SELECT {BRANCH_COLUMNS} FROM repository_branches \
                 WHERE repository_id = $1 AND is_default"
            );
            let current_default = map_sqlx(
                "default branch resolution",
                sqlx::query_as::<_, RepositoryBranch>(&default_query)
                    .bind(repository_id)
                    .fetch_optional(self.pool)
                    .await,
            )?;
            if current_default.is_some() {
                return Err(AppError::branch_default_conflict());
            }
        }
        Err(AppError::registry_error("branch registration failed"))
    }

    async fn require_repository(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
    ) -> Result<(), AppError> {
        let query = format!(
            "SELECT {REPOSITORY_COLUMNS} FROM repositories WHERE id = $1 AND project_id = $2"
        );
        let repository = map_sqlx(
            "repository lookup",
            sqlx::query_as::<_, Repository>(&query)
                .bind(repository_id)
                .bind(project_id)
                .fetch_optional(self.pool)
                .await,
        )?;
        if repository.is_none() {
            return Err(AppError::repository_not_found(&repository_id.to_string()));
        }
        Ok(())
    }

    async fn require_branch(
        &self,
        project_id: Uuid,
        repository_id: Uuid,
        branch_id: Uuid,
    ) -> Result<RepositoryBranch, AppError> {
        let query = "SELECT b.id, b.repository_id, b.branch_name, b.head_commit_sha, b.is_default, \
             b.created_at, b.updated_at FROM repository_branches b \
             JOIN repositories r ON b.repository_id = r.id \
             WHERE b.id = $1 AND b.repository_id = $2 AND r.project_id = $3";
        let branch = map_sqlx(
            "branch lookup",
            sqlx::query_as::<_, RepositoryBranch>(query)
                .bind(branch_id)
                .bind(repository_id)
                .bind(project_id)
                .fetch_optional(self.pool)
                .await,
        )?;
        branch.ok_or_else(|| AppError::branch_not_found(&branch_id.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_keys_match_python_semantics() {
        let cases: &[(&str, &str)] = &[
            ("https://github.com/org/repo", "github.com/org/repo"),
            ("https://github.com/org/repo.git", "github.com/org/repo"),
            ("https://github.com/org/repo/", "github.com/org/repo"),
            ("https://git@github.com/org/repo", "github.com/org/repo"),
            ("https://git@github.com:443/org/repo", "github.com/org/repo"),
            ("ssh://git@github.com/org/repo.git", "github.com/org/repo"),
            ("git@github.com:org/repo", "github.com/org/repo"),
            ("git@github.com:org/repo.git", "github.com/org/repo"),
            ("github.com/org/repo", "github.com/org/repo"),
            ("HTTPS://GitHub.COM/org/repo", "github.com/org/repo"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                &normalize_canonical_key(input).unwrap(),
                expected,
                "input: {input}"
            );
        }
    }

    #[test]
    fn canonical_key_rejections_match_python_messages() {
        let rejects: &[(&str, &str)] = &[
            ("", "remote_url must be a non-empty string"),
            ("   ", "remote_url must be a non-empty string"),
            (
                "https://user@github.com/org/repo",
                "remote_url must not contain credentials",
            ),
            (
                "https://user:pass@github.com/org/repo",
                "remote_url must not contain credentials",
            ),
            (
                "https://git:pass@github.com/org/repo",
                "remote_url must not contain credentials",
            ),
            (
                "https://@github.com/org/repo",
                "remote_url must not contain credentials",
            ),
            (
                "https://:pass@github.com/org/repo",
                "remote_url must not contain credentials",
            ),
            (
                "ftp://github.com/org/repo",
                "remote_url scheme is not supported",
            ),
            ("https:///org/repo", "remote_url must include a host"),
            ("github.com", "remote_url must include a repository path"),
            (
                "github.com:443/org/repo",
                "remote_url form is not recognized",
            ),
            (
                "git@github.com/org/repo",
                "remote_url form is not recognized",
            ),
            (
                "https://github.com/org",
                "remote_url path must be exactly org/repo",
            ),
            (
                "https://github.com/org/repo/extra",
                "remote_url path must be exactly org/repo",
            ),
            (
                "https://github.com/org/re po",
                "remote_url must not contain whitespace or control characters",
            ),
            (
                "https://github.com/org/repo?x=1",
                "remote_url must not contain a query or fragment",
            ),
            (
                "https://github.com/org/repo#frag",
                "remote_url must not contain a query or fragment",
            ),
            (
                "https://github.com/org/repo.git#x",
                "remote_url must not contain a query or fragment",
            ),
            (
                "https://a@b@github.com/org/repo",
                "remote_url must not contain credentials",
            ),
            (
                "https://[::1]:8080/org/repo",
                "remote_url host is not valid",
            ),
        ];
        for (input, expected) in rejects {
            let error = normalize_canonical_key(input).unwrap_err();
            assert_eq!(error.message, *expected, "input: {input}");
        }
    }

    #[test]
    fn local_path_validation_matches_python() {
        assert_eq!(validate_local_path(None, "/repos").unwrap(), None);
        assert_eq!(
            validate_local_path(Some("/repos/svc"), "/repos").unwrap(),
            Some("/repos/svc".to_string())
        );
        assert_eq!(
            validate_local_path(Some("/repos//svc/../other"), "/repos").unwrap(),
            Some("/repos/other".to_string())
        );
        assert_eq!(
            validate_local_path(Some("/repos"), "/repos").unwrap(),
            Some("/repos".to_string())
        );
        assert_eq!(
            validate_local_path(Some("/repos/"), "/repos").unwrap(),
            Some("/repos".to_string())
        );
        assert!(validate_local_path(Some(""), "/repos").is_err());
        assert_eq!(
            validate_local_path(Some("repos/svc"), "/repos")
                .unwrap_err()
                .message,
            "local_path must be an absolute path"
        );
        assert_eq!(
            validate_local_path(Some("/elsewhere/svc"), "/repos")
                .unwrap_err()
                .message,
            "local_path must be inside the configured workspace root"
        );
        // Root normalization: trailing slashes on the workspace root are stripped.
        assert_eq!(
            validate_local_path(Some("/repos/svc"), "/repos/").unwrap(),
            Some("/repos/svc".to_string())
        );
    }

    #[test]
    fn posix_normpath_matches_posixpath() {
        assert_eq!(posix_normpath("/a/./b"), "/a/b");
        assert_eq!(posix_normpath("/a/b/../c"), "/a/c");
        assert_eq!(posix_normpath("/.."), "/");
        assert_eq!(posix_normpath("//repos/x"), "//repos/x");
        assert_eq!(posix_normpath("///repos/x"), "/repos/x");
        assert_eq!(posix_normpath("/a/b/"), "/a/b");
        assert_eq!(posix_normpath(""), ".");
        assert_eq!(posix_normpath("/"), "/");
    }

    #[test]
    fn project_fields_validation_matches_python() {
        assert!(validate_project_fields("team-a", "Team A").is_ok());
        assert_eq!(
            validate_project_fields("ab", "Team").unwrap_err().message,
            "slug does not match the required pattern"
        );
        assert_eq!(
            validate_project_fields("Team-A", "Team")
                .unwrap_err()
                .message,
            "slug does not match the required pattern"
        );
        assert_eq!(
            validate_project_fields("team-a", "").unwrap_err().message,
            "display_name has an invalid length"
        );
        let long_slug = format!("{}a", "a".repeat(64));
        assert_eq!(
            validate_project_fields(&long_slug, "Team")
                .unwrap_err()
                .message,
            "slug does not match the required pattern"
        );
    }
}
