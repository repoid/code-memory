# CM-02-M2 Proposed Implementation Breakdown

Implements the CM-02-M1 design. **Not started; scope and sequencing proposed for owner
approval.** Ordered so each step is independently reviewable and testable.

## Step 1 — Alembic scaffolding

- Add `alembic>=1.13` to `services/code-memory/pyproject.toml` dependencies.
- Create `services/code-memory/alembic.ini` + `alembic/` package using the existing
  async engine URL from `Settings.database_url` (`postgresql+asyncpg://...`).
- `env.py` reads settings through `config.settings.load_settings()` (no duplicate env
  parsing).
- Verify: `alembic current` runs against the compose Postgres and reports no versions.
  Service startup behavior unchanged (no auto-apply — ADR-006).

## Step 2 — Baseline migration `0001_baseline`

- Hand-written revision creating all eight tables, constraints, indexes exactly per
  [data-model.md](data-model.md): CHECK constraints (scope↔ownership, slug pattern,
  sha40, line ordering, importance range), unique keys including the composite uniques
  (`uk_repositories_project_id`, `uk_repository_branches_repo_id`,
  `uk_indexing_runs_repo_branch_id_commit`, `uq_repository_branches_repo_branch`,
  `uq_indexing_runs_active`, `uq_repository_branches_default`), composite FKs
  (runs→branch, chunks→branch, chunks→run incl. `commit_sha`,
  memories/doc-sources→repository-within-project), the universal
  `repository_id IS NULL OR project_id IS NOT NULL` CHECK on `agent_memories` and
  `documentation_sources`, ON DELETE policies (RESTRICT everywhere except
  `documentation_chunks.source_id` CASCADE), and all `ix_*` indexes.
- Downgrade drops tables in reverse dependency order.
- Tests: apply to a scratch database; assert constraint rejections for **every**
  composite relationship and deletion policy:
  - scope↔ownership CHECK violations (all scopes, incl. session with
    repository-but-no-project);
  - cross-repository branch reference (run and chunk composites);
  - cross-branch run reference and cross-commit run reference (chunk→run composite);
  - cross-project repository reference (memories and doc sources composites);
  - duplicate `canonical_key`/`slug`/`(repository_id, branch_name)`;
  - deletion lifecycle: branch delete rejected with runs/chunks present; run delete
    rejected with chunks present; repository/project delete rejected with children;
    `documentation_chunks` cascade on source delete works.

## Step 3 — SQLAlchemy 2.x models

- `services/code-memory/src/code_memory/db_models/` (or extend `database/`): typed
  `DeclarativeBase` + mapped classes for the eight entities, UUIDv7 default via
  application code (not `default=` on columns — ids are always set explicitly per
  ADR-003).
- mypy-clean (`disallow_untyped_defs` is on); models are thin, no business logic.
- Verify: `mypy src tests`, `ruff check .`, `ruff format --check .` clean; models match
  `0001_baseline` (spot-check via `alembic revision --autogenerate` producing an empty
  diff — draft-only, never committed).

## Step 4 — Registry services (projects / repositories / branches)

- Create/list/get/update services for the three registry entities; `canonical_key`
  normalization + secret-free URL validation (ADR-004); `local_path` validated against
  `WORKSPACE_ROOT`.
- Isolation helpers: resolve `(project, repository)` from explicit identity; error on
  unknown/ambiguous identity. No filesystem auto-discovery.
- Tests: unit + integration (testcontainers or compose-backed) covering relocation
  (local_path update keeps identity), duplicate registration, cross-project access
  rejection.

## Step 5 — Indexing-run and chunk persistence

- `indexing_runs` lifecycle transitions with the partial-unique active-run guard;
  `code_chunks` batch insert with `ordinal`, `content_hash`, and provenance columns that
  satisfy the 4-column composite FK to `indexing_runs` (repository, branch, run, commit
  must all agree).
- Repository-scope isolation tests: chunks of repo A never returned for repo B queries;
  inserts violating any leg of the run composite FK are rejected.

## Step 6 — Qdrant collection bootstrap + sync primitives

- Idempotent create-if-missing for the three collections: 1024 dims, Cosine distance,
  payload indices on scope fields (OQ-8 default: service-owned; degrade readiness if
  owner chooses operator-owned).
- Write-path helper implementing PostgreSQL-first → embed → upsert ordering and
  failure marking ([uuid-qdrant-contract.md](uuid-qdrant-contract.md) §3, §7).
- Reconciliation job skeleton (orphan cleanup + backfill) per OQ-6 default; interval
  configurable, off in development.

## Step 7 — Memories and documentation persistence

- `agent_memories` CRUD with scope CHECK enforcement exercised in tests; TTL sweep job
  for `expires_at` (OQ-10 default).
- `documentation_sources` / `documentation_chunks` ingestion with `content_hash`
  idempotence (OQ-5 default: unique-index rejection).

## Step 8 — Startup revision check + docs

- Startup verifies `alembic_version` matches the image's expected baseline; on mismatch,
  `/health/ready` reports degraded with a clear message (no crash, no auto-migrate).
- Update `docs/architecture/` status lines from "Design only" to implemented once
  merged; record any deviations from this plan as new ADRs or open-question updates.

## Verification gates (every step)

- `uv sync --extra dev`
- `pytest -q` (existing 46 tests must stay green; new tests added per step)
- `ruff check .` and `ruff format --check .`
- `mypy src tests`
- Docker rebuild + `/health/live` and `/health/ready` healthy (steps touching runtime)

## Explicit non-goals for M2 (carry-over of CM-02-M1 constraints)

- No MCP tool surface for indexing/retrieval/memory CRUD beyond what steps 4–7 define
  (full tool wiring belongs to a later milestone).
- No Oracle, no per-project collections/schemas/databases.
- No automatic migrations, ever.
- No real project/repository registrations in committed fixtures — tests use synthetic
  identifiers only.