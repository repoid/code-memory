//! PostgreSQL-backed integration tests for the domain services.
//!
//! These tests are gated on `CODE_MEMORY_TEST_DATABASE_URL` and exercise the
//! SQL against the real schema produced by the Python migrations. They are
//! skipped when the variable is absent, so the default suite stays runnable
//! without a database.

mod common;

use uuid::Uuid;

use code_memory_rs::chunks::{ChunkInput, CodeChunkService};
use code_memory_rs::pg::PgStore;
use code_memory_rs::reconcile::{
    PgCodeChunksSource, PointState, ReconcileSource, Reconciler, classify,
};
use code_memory_rs::registry::{
    BranchRegistryService, ProjectRegistryService, RepositoryRegistryService,
};
use code_memory_rs::runs::IndexingRunService;
use code_memory_rs::search::resolve_branch_ids;
use common::MockBackend;

fn database_url() -> Option<String> {
    std::env::var("CODE_MEMORY_TEST_DATABASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
}

struct Fixture {
    pool: sqlx::PgPool,
    project_id: Uuid,
    repository_id: Uuid,
    branch_id: Uuid,
    run_id: Uuid,
    chunk_ids: Vec<Uuid>,
    commit: String,
}

/// Create the smallest valid fixture: project, repository, branch, run, chunks.
async fn fixture(name: &str, contents: &[(&str, &str)]) -> Fixture {
    let url = database_url().expect("CODE_MEMORY_TEST_DATABASE_URL is not set");
    let store = PgStore::connect(&url).await.expect("connect");
    let pool = store.pool().clone();

    let project = ProjectRegistryService::new(&pool)
        .create_project(&format!("rs-{name}"), "Rust Core Integration", None)
        .await
        .expect("project");
    let repository = RepositoryRegistryService::new(&pool, "/repos")
        .register_repository(
            project.id,
            Some(&format!("https://github.com/example/rs-{name}.git")),
            Some("rs-integration"),
            None,
            None,
        )
        .await
        .expect("repository");
    let commit = format!("{:040x}", 0x5678);
    let branch = BranchRegistryService::new(&pool)
        .create_branch(project.id, repository.id, "main", &commit, true)
        .await
        .expect("branch");
    let run = IndexingRunService::new(&pool)
        .create_run(project.id, repository.id, branch.id, &commit)
        .await
        .expect("run");
    let inputs: Vec<ChunkInput> = contents
        .iter()
        .enumerate()
        .map(|(index, (path, content))| chunk(index as i32, path, content))
        .collect();
    let created = CodeChunkService::new(&pool)
        .insert_chunks(project.id, repository.id, run.id, &inputs)
        .await
        .expect("chunks");

    Fixture {
        pool,
        project_id: project.id,
        repository_id: repository.id,
        branch_id: branch.id,
        run_id: run.id,
        chunk_ids: created.iter().map(|row| row.id).collect(),
        commit,
    }
}

/// Tear down a fixture in foreign-key order.
async fn teardown(fixture: &Fixture) {
    let pool = &fixture.pool;
    sqlx::query("DELETE FROM code_chunks WHERE run_id = $1")
        .bind(fixture.run_id)
        .execute(pool)
        .await
        .expect("chunks cleaned up");
    sqlx::query("DELETE FROM indexing_runs WHERE id = $1")
        .bind(fixture.run_id)
        .execute(pool)
        .await
        .expect("run cleaned up");
    sqlx::query("DELETE FROM repository_branches WHERE id = $1")
        .bind(fixture.branch_id)
        .execute(pool)
        .await
        .expect("branch cleaned up");
    sqlx::query("DELETE FROM repositories WHERE id = $1")
        .bind(fixture.repository_id)
        .execute(pool)
        .await
        .expect("repository cleaned up");
    sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(fixture.project_id)
        .execute(pool)
        .await
        .expect("project cleaned up");
}

#[tokio::test]
async fn reconcile_source_reads_authoritative_chunks() {
    let Some(url) = database_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_DATABASE_URL is not set");
        return;
    };
    let fixture = fixture("reconcile-source", &[("src/main.rs", "fn main() {}")]).await;

    let source = PgCodeChunksSource::new(fixture.pool.clone());
    let records = ReconcileSource::records(&source).await.expect("records");

    let record = records
        .iter()
        .find(|record| record.id == fixture.chunk_ids[0])
        .expect("chunk record is present");
    assert_eq!(
        record.text, "src/main.rs:1-1\nfn main() {}",
        "the embedded text is reconstructed exactly"
    );
    assert_eq!(
        record.payload.get("project_id"),
        Some(&serde_json::Value::String(fixture.project_id.to_string()))
    );
    assert_eq!(
        record.payload.get("repository_id"),
        Some(&serde_json::Value::String(
            fixture.repository_id.to_string()
        ))
    );
    assert_eq!(
        record.payload.get("branch_id"),
        Some(&serde_json::Value::String(fixture.branch_id.to_string()))
    );
    assert_eq!(
        record.payload.get("commit_sha"),
        Some(&serde_json::Value::String(fixture.commit.clone()))
    );
    assert_eq!(
        record.payload.get("content_hash"),
        Some(&serde_json::Value::String(
            code_memory_rs::qualification::sha256_hex(b"fn main() {}")
        ))
    );

    teardown(&fixture).await;
    let _ = url;
}

#[tokio::test]
async fn reconcile_classifies_backend_points_against_postgres() {
    let Some(_) = database_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_DATABASE_URL is not set");
        return;
    };
    let fixture = fixture(
        "reconcile-classify",
        &[
            ("src/main.rs", "fn main() {}"),
            ("src/lib.rs", "pub fn a() {}"),
        ],
    )
    .await;

    let source = PgCodeChunksSource::new(fixture.pool.clone());
    let records = ReconcileSource::records(&source).await.expect("records");
    let authoritative: std::collections::HashMap<Uuid, String> = records
        .iter()
        .map(|record| {
            (
                record.id,
                record
                    .payload
                    .get("content_hash")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect();

    // Point matching the row, point whose hash drifted, point with no row.
    let matched = fixture.chunk_ids[0];
    let stale = fixture.chunk_ids[1];
    let orphan = Uuid::now_v7();
    assert_eq!(
        classify(
            Some(&authoritative[&matched]),
            Some(&authoritative[&matched])
        ),
        PointState::Matched
    );
    assert_eq!(
        classify(Some("drifted"), Some(&authoritative[&stale])),
        PointState::Stale
    );
    assert_eq!(
        classify(
            Some("anything"),
            authoritative.get(&orphan).map(String::as_str)
        ),
        PointState::OrphanNoRow
    );

    let reconciler = Reconciler::new(
        std::sync::Arc::new(MockBackend::new(vec!["code_chunks".to_string()])),
        code_memory_rs::sync::SyncService::new(
            std::sync::Arc::new(MockBackend::new(vec!["code_chunks".to_string()])),
            std::sync::Arc::new(StubEmbeddings),
        ),
        std::sync::Arc::new(source),
    );
    let summary = reconciler.run("code_chunks").await.expect("reconcile");

    assert_eq!(summary.scanned, 0, "the empty backend has nothing to scan");
    assert_eq!(summary.missing, 2, "both rows are missing from the backend");
    assert_eq!(summary.orphans, 0);
    assert_eq!(summary.stale, 0);
    assert_eq!(summary.backfilled, 2, "missing points are backfilled");

    teardown(&fixture).await;
}

#[tokio::test]
async fn branch_resolution_scopes_a_query() {
    let Some(_) = database_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_DATABASE_URL is not set");
        return;
    };
    let fixture = fixture("branch-resolution", &[("src/main.rs", "fn main() {}")]).await;

    assert!(
        resolve_branch_ids(&fixture.pool, fixture.project_id, None, None)
            .await
            .expect("no branch")
            .is_empty(),
        "an absent branch resolves to no ids"
    );

    let scoped = resolve_branch_ids(
        &fixture.pool,
        fixture.project_id,
        Some(fixture.repository_id),
        Some("main"),
    )
    .await
    .expect("scoped branch");
    assert_eq!(scoped, vec![fixture.branch_id]);

    let project_wide = resolve_branch_ids(&fixture.pool, fixture.project_id, None, Some("main"))
        .await
        .expect("project-wide branch");
    assert!(project_wide.contains(&fixture.branch_id));

    let unknown = resolve_branch_ids(
        &fixture.pool,
        fixture.project_id,
        Some(fixture.repository_id),
        Some("release"),
    )
    .await
    .expect_err("unknown branch in repository");
    assert_eq!(unknown.code, "search_scope_error");

    teardown(&fixture).await;
}

/// Deterministic embedding stub so the reconciler needs no embedding server.
struct StubEmbeddings;

#[async_trait::async_trait]
impl code_memory_rs::embedding::EmbeddingProvider for StubEmbeddings {
    fn model(&self) -> &str {
        "stub"
    }

    fn dimensions(&self) -> usize {
        3
    }

    async fn embed(
        &self,
        texts: &[String],
    ) -> Result<code_memory_rs::embedding::EmbeddingResult, code_memory_rs::apperror::AppError>
    {
        Ok(code_memory_rs::embedding::EmbeddingResult {
            vectors: texts.iter().map(|_| vec![0.0, 0.0, 1.0]).collect(),
            model: "stub".to_string(),
            dimensions: 3,
            token_usage: None,
            metadata: serde_json::Map::new(),
        })
    }

    async fn check(
        &self,
    ) -> Result<code_memory_rs::embedding::EmbeddingCheck, code_memory_rs::apperror::AppError> {
        Ok(code_memory_rs::embedding::EmbeddingCheck {
            models_available: true,
            model_count: 1,
        })
    }

    async fn close(&self) {}
}

fn chunk(ordinal: i32, file_path: &str, content: &str) -> ChunkInput {
    ChunkInput {
        ordinal,
        file_path: file_path.to_string(),
        chunk_kind: "file".to_string(),
        start_line: 1,
        end_line: 1,
        content: content.to_string(),
        content_hash: None,
        language: Some("rust".to_string()),
        symbol: None,
        token_count: None,
    }
}

#[tokio::test]
async fn domain_services_follow_the_schema_contract() {
    let Some(url) = database_url() else {
        eprintln!("skipped: CODE_MEMORY_TEST_DATABASE_URL is not set");
        return;
    };

    let store = PgStore::connect(&url).await.expect("connect");
    assert!(
        store.schema().compatible(),
        "expected schema {} to be compatible",
        code_memory_rs::pg::EXPECTED_SCHEMA_REVISION
    );
    let pool = store.pool().clone();

    let suffix = Uuid::now_v7().simple().to_string();
    let project = ProjectRegistryService::new(&pool)
        .create_project(&format!("rs-{suffix}"), "Rust Core Integration", None)
        .await
        .expect("project");
    let repository = RepositoryRegistryService::new(&pool, "/repos")
        .register_repository(
            project.id,
            Some(&format!("https://github.com/example/rs-{suffix}.git")),
            Some("rs-integration"),
            None,
            None,
        )
        .await
        .expect("repository");
    let commit = format!("{:040x}", 0x1234);
    let branch = BranchRegistryService::new(&pool)
        .create_branch(project.id, repository.id, "main", &commit, true)
        .await
        .expect("branch");

    let runs = IndexingRunService::new(&pool);
    let run = runs
        .create_run(project.id, repository.id, branch.id, &commit)
        .await
        .expect("run");
    assert_eq!(run.status, "pending");
    runs.start_run(project.id, repository.id, run.id)
        .await
        .expect("run started");

    let chunks = CodeChunkService::new(&pool);
    let created = chunks
        .insert_chunks(
            project.id,
            repository.id,
            run.id,
            &[
                chunk(0, "src/main.rs", "fn main() {}"),
                chunk(1, "src/lib.rs", "pub fn a() {}"),
            ],
        )
        .await
        .expect("chunk insert");
    assert_eq!(created.len(), 2);
    for (index, created) in created.iter().enumerate() {
        assert_eq!(created.run_id, run.id, "run provenance is derived");
        assert_eq!(
            created.repository_id, repository.id,
            "repository provenance is derived"
        );
        assert_eq!(created.branch_id, branch.id, "branch provenance is derived");
        assert_eq!(created.commit_sha, commit, "commit provenance is derived");
        assert_eq!(created.ordinal as usize, index, "ordinal is preserved");
        assert_eq!(
            created.content_hash,
            code_memory_rs::qualification::sha256_hex(created.content.as_bytes()),
            "the content hash is computed when the caller omits it"
        );
    }

    let listed = chunks
        .list_chunks(project.id, repository.id, Some(branch.id), Some(&commit))
        .await
        .expect("chunk listing");
    assert_eq!(listed.len(), 2);

    let fetched = chunks
        .get_chunk(project.id, repository.id, created[0].id)
        .await
        .expect("chunk lookup");
    assert_eq!(fetched.content, "fn main() {}");

    let missing = chunks
        .get_chunk(project.id, repository.id, Uuid::now_v7())
        .await
        .expect_err("unknown chunk");
    assert_eq!(missing.code, "chunk_not_found_error");

    let conflict = chunks
        .insert_chunks(
            project.id,
            repository.id,
            run.id,
            &[chunk(0, "src/dup.rs", "fn dup() {}")],
        )
        .await
        .expect_err("ordinal is unique per run");
    assert_eq!(conflict.code, "chunk_conflict");

    runs.cancel_run(project.id, repository.id, run.id)
        .await
        .expect("run cancelled");
    let inactive = chunks
        .insert_chunks(
            project.id,
            repository.id,
            run.id,
            &[chunk(9, "src/after.rs", "fn after() {}")],
        )
        .await
        .expect_err("closed run rejects inserts");
    assert_eq!(inactive.code, "run_not_active_error");

    sqlx::query("DELETE FROM code_chunks WHERE run_id = $1")
        .bind(run.id)
        .execute(&pool)
        .await
        .expect("chunks cleaned up");
    sqlx::query("DELETE FROM indexing_runs WHERE id = $1")
        .bind(run.id)
        .execute(&pool)
        .await
        .expect("run cleaned up");
    sqlx::query("DELETE FROM repository_branches WHERE id = $1")
        .bind(branch.id)
        .execute(&pool)
        .await
        .expect("branch cleaned up");
    sqlx::query("DELETE FROM repositories WHERE id = $1")
        .bind(repository.id)
        .execute(&pool)
        .await
        .expect("repository cleaned up");
    sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(project.id)
        .execute(&pool)
        .await
        .expect("project cleaned up");
}
