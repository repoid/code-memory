# CM-02-M2 Proposed Implementation Breakdown

Implements the CM-02-M1 design. **Steps 1–8 implemented.**
Ordered so each step is independently reviewable and testable.

## Step 1 — Alembic scaffolding (implemented)

- Add `alembic>=1.13` to `services/code-memory/pyproject.toml` dependencies.
- Create `services/code-memory/alembic.ini` + `alembic/` package using the existing
  async engine URL from `Settings.database_url` (`postgresql+asyncpg://...`).
- `env.py` reads settings through `config.settings.load_settings()` (no duplicate env
  parsing).
- Verify: `alembic current` runs against the compose Postgres and reports no versions.
  Service startup behavior unchanged (no auto-apply — ADR-006).

## Step 2 — Baseline migration `0001_baseline` (implemented)

- Hand-written revision creating all eight tables, constraints, indexes exactly per
  [data-model.md](data-model.md): CHECK constraints (scope↔ownership, slug pattern,
  line ordering, importance range, and the commit-SHA format CHECKs
  `ck_repository_branches_head_commit_sha`, `ck_indexing_runs_commit_sha`,
  `ck_code_chunks_commit_sha` — exactly 40 case-insensitive hex chars), unique keys
  including the composite uniques (`uk_repositories_project_id`,
  `uk_repository_branches_repo_id`, `uk_indexing_runs_repo_branch_id_commit`,
  `uq_repository_branches_repo_branch`, `uq_indexing_runs_active`,
  `uq_repository_branches_default`) and the three `documentation_sources` partial
  unique indexes (`uq_documentation_sources_global_hash`,
  `uq_documentation_sources_project_hash`, `uq_documentation_sources_repo_hash`),
  composite FKs (runs→branch, chunks→branch, chunks→run incl. `commit_sha`,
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
  - commit-SHA CHECKs (`ck_indexing_runs_commit_sha`, `ck_code_chunks_commit_sha`,
    `ck_repository_branches_head_commit_sha`): reject 39-char and 41-char values and
    any non-hex character (`g`–`z`, space, empty); accept mixed-case 40-hex values;
  - `documentation_sources` duplicate-content rejection in **each** scope via the three
    partial unique indexes, incl. two global rows with identical `content_hash`
    (the NULL-semantics case a single composite unique index would miss);
  - deletion lifecycle: branch delete rejected with runs/chunks present; run delete
    rejected with chunks present; repository/project delete rejected with children;
    `documentation_chunks` cascade on source delete works.

## Step 3 — SQLAlchemy 2.x models (implemented)

- `services/code-memory/src/code_memory/db_models/` (or extend `database/`): typed
  `DeclarativeBase` + mapped classes for the eight entities, UUIDv7 default via
  application code (not `default=` on columns — ids are always set explicitly per
  ADR-003).
- mypy-clean (`disallow_untyped_defs` is on); models are thin, no business logic.
- Verify: `mypy src tests`, `ruff check .`, `ruff format --check .` clean; models match
  `0001_baseline` (spot-check via `alembic revision --autogenerate` producing an empty
  diff — draft-only, never committed).

## Step 4 — Registry services (projects / repositories / branches) (implemented)

- Create/list/get/update services for the three registry entities; `canonical_key`
  normalization + secret-free URL validation (ADR-004); `local_path` validated against
  `WORKSPACE_ROOT`.
- Remote-backed registration implements the duplicate-registration contract in
  data-model.md §2 exactly: same-project duplicate → idempotent return of the existing
  row, unchanged, only within the caller's explicitly supplied project context (no
  overwrite of `local_path`/metadata); different-project duplicate → structured
  `repository_identity_conflict` identifying only the caller-submitted canonical
  identity — no existing `project_id`, owning project, record, or metadata disclosed,
  and no ownership disclosure or cross-project data retrieval (the existing row is
  resolved internally). Note: the conflict response inherently reveals that the
  submitted identity is registered *somewhere*; preventing global
  registration-existence disclosure is a separate security/API decision, out of scope
  here (data-model.md §2). Relocation → explicit update of `local_path` only, identity
  preserved; concurrency → on `uq_repositories_canonical_key` violation roll back,
  re-resolve the existing identity internally, and apply the same contract; raw DB
  exceptions never escape the service API.
- Local-only repository identity per data-model.md §2
  (`local:<random-uuid7-token>` + optional `.code-memory` marker) is **separate and
  unapproved (OQ-9 pending)**: implement behind the approved scheme only, and keep its
  tests out of the remote-backed registration contract above.
- Isolation helpers: resolve `(project, repository)` from explicit identity; error on
  unknown/ambiguous identity. No filesystem auto-discovery. Per the project-context
  boundary in data-model.md §2: the explicit `project_id` scopes the operation but is
  not proof of caller authorization — no authN/authZ is defined or implemented in M2
  (OQ-1 boundary, authN deferred to CM-03).
- Tests: unit + integration (testcontainers or compose-backed) covering:
  - same-project duplicate registration returns the existing record unchanged;
  - different-project duplicate registration returns a structured identity conflict
    (echoing only the submitted canonical identity; no existing `project_id`/record/
    metadata in the response — tests verify ownership/metadata confidentiality only,
    not the absence of an existence oracle, which is inherent to the conflict outcome)
    and leaves the existing row untouched (no new row);
  - duplicate registration does not silently change `local_path` or other metadata;
  - concurrent duplicate registrations cannot create multiple rows (constraint wins;
    violation path rolls back, re-resolves, and yields idempotent/conflict result —
    no raw DB exception surfaced);
  - explicit relocation updates `local_path` without changing `id`/`canonical_key`;
  - cross-project access rejection;
  - local-only cases (marker-present idempotent reuse, marker-missing, fail-closed on
    unknown marker key) — only once OQ-9 is approved, kept separate from the above.

## Step 5 — Indexing-run and chunk persistence (implemented)

- `indexing_runs` lifecycle transitions with the partial-unique active-run guard;
  `code_chunks` batch insert with `ordinal`, `content_hash`, and provenance columns that
  satisfy the 4-column composite FK to `indexing_runs` (repository, branch, run, commit
  must all agree).
- Repository-scope isolation tests: chunks of repo A never returned for repo B queries;
  inserts violating any leg of the run composite FK are rejected.

## Step 6 — Qdrant collection bootstrap + sync primitives (implemented)

- Idempotent create-if-missing for the three collections: 1024 dims, Cosine distance,
  payload indices on scope fields (OQ-8 default: service-owned; degrade readiness if
  owner chooses operator-owned).
- Write-path helper implementing PostgreSQL-first → embed → upsert ordering and
  failure marking ([uuid-qdrant-contract.md](uuid-qdrant-contract.md) §3, §7).
- Reconciliation job skeleton (orphan cleanup + backfill) per OQ-6 default; interval
  configurable, off in development.

## Step 7 — Memories and documentation persistence (implemented)

- `agent_memories` CRUD with scope CHECK enforcement exercised in tests; TTL sweep job
  for `expires_at` (OQ-10 default).
- `documentation_sources` / `documentation_chunks` ingestion with `content_hash`
  idempotence (OQ-5 default: unique-index rejection).

Implemented as `AgentMemoryService` (`src/code_memory/memory/service.py`) and
`DocumentationSourceService` / `DocumentationChunkService`
(`src/code_memory/documentation/{sources,chunks}.py`), each taking an `AsyncEngine` plus
an optional `sync`/`collection` pair that reuses the existing `QdrantSyncService` rather
than introducing a second embedding/sync abstraction. PostgreSQL row is committed first,
then embedded and upserted; embedding or Qdrant failures leave the row intact and are
surfaced through `QdrantSyncService` failure tracking, retried by `retry_failed`.

Deviations recorded during implementation (all intentional, all tested):

- **Archive is `expires_at`, not a flag.** `agent_memories` has no `archived` column;
  `archive_memory` sets `expires_at = now()` and deletes the Qdrant point, keeping the row
  for the TTL sweep and audit history. Consequence: an archived memory is excluded from
  retrieval, so `get_memory` raises `MemoryNotFoundError` for it — "the row survives
  archive" is only observable with a direct SQL query, which the test suite does.
- **Ownership payload omits `session_id`.** `uuid-qdrant-contract.md` §2 and
  `PAYLOAD_INDEX_FIELDS` do not index it, so memory payloads carry `scope`,
  `content_hash`, and `project_id`/`repository_id` only when non-None.
- **Memory payloads carry a computed `content_hash`.** `agent_memories` has no
  `content_hash` column; the payload hash is SHA-256 of `content`, which is stable across
  calls and therefore safe for `QdrantReconciler` staleness detection.
- **`documentation_sources.content_hash` is immutable.** The table has no `content`
  column, so updating a source mutates only `title`/`uri`/`source_type`.
- **`QdrantSyncService.delete_records` added.** Collection-scoped point deletion by UUID
  is not fatal to the PostgreSQL transaction, but it is no longer silent: a failed delete
  records its ids as pending deletes with a `delete_failed` failure (see "Step 7 review
  corrections" below).
- **Timestamps are written app-side** with `datetime.now(UTC)` instead of `func.now()` to
  keep ORM instances usable after commit.

### Step 7 review corrections (implemented)

Three review findings on Step 7 were addressed; nothing outside the reviewed area changed.

1. **Row operations require a caller-asserted ownership context.** Every memory,
   documentation-source, and chunk operation takes a required keyword-only `scope` plus
   optional `project_id` / `repository_id` (`session_id` for memory) and only succeeds
   inside that context. A mismatch is indistinguishable from an unknown id; a context that
   disagrees with its scope is a structured error. Shared helpers live in
   `src/code_memory/documentation/ownership.py` (`validate_scope`, `context_matches`,
   `require_source`) and are mirrored in `AgentMemoryService`. Rationale and the exact
   comparison rule: [ownership-and-isolation.md](ownership-and-isolation.md) Layer 1.
2. **Failed mirrored deletes are visible and retryable.** `delete_records` returns a
   `DeleteSummary`, records each id as pending with a `delete_failed` failure, and
   `retry_failed` re-issues those deletes alongside preserved-record re-syncs. Repeated
   failures overwrite the earlier failure for the same id instead of accumulating, and a
   successful upsert or delete clears the pending state. PostgreSQL is never rolled back.
   Contract: [uuid-qdrant-contract.md](uuid-qdrant-contract.md) §3 and §7.
3. **Documentation source type and URI must agree.** `url` sources require a `uri`, `text`
   sources carry none, and `file` sources may carry either. The rule is enforced on create
   and on update against the resulting row, so no source can end up in a contradictory
   state. `content_hash` remains immutable.

## Step 8 — Schema compatibility gate + docs (implemented)

The service must never execute database-dependent MCP operations against an
incompatible or unmigrated schema, and must never apply migrations itself (ADR-006).

- **Gate definition.** The image pins its expected Alembic revision
  (`EXPECTED_SCHEMA_REVISION`, e.g. `0001_baseline`). At startup the service reads
  `alembic_version` (single-row SELECT) and compares it against the expected revision;
  the result (compatible / missing table / mismatch, with expected and actual values)
  is cached in-process.
- **Readiness exposure.** `/health/ready` reports degraded with a structured reason
  (`expected`, `actual`, `missing_table`) when the gate fails. Liveness (`/health/live`)
  is **independent** of migration state: it stays healthy whenever the process is up.
- **Operation gating (fail-closed).** Every database-dependent MCP operation checks the
  cached gate before executing any SQL. If the gate failed, the operation returns a
  structured `schema_incompatible` error carrying the same expected/actual details —
  it does **not** execute and surface arbitrary SQL errors later.
- **Lifecycle behavior.** The service starts normally within CM-01's bounded startup
  deadline (the check is one indexed single-row query inside the existing
  dependency-verification window). On gate failure it does not crash-loop, block, or
  retry indefinitely; it serves liveness, reports degraded readiness, and rejects
  database-dependent operations until the operator runs `alembic upgrade head` and
  restarts the service (gate state is re-evaluated at startup; a restart is required to
  clear it, consistent with the deploy order "migrate first, then roll the image").
- **Never auto-apply.** The gate only observes and reports; it never migrates, creates
  tables, or repairs schema.
- Tests: unmigrated scratch database → readiness degraded with structured reason,
  liveness healthy, every database-dependent operation rejected with
  `schema_incompatible` (no raw SQL error leaks); migrated database → gate passes and
  operations execute normally; mismatched (non-expected but present) revision → treated
  as incompatible.
- Update `docs/architecture/` status lines from "Design only" to implemented once
  merged; record any deviations from this plan as new ADRs or open-question updates.

### Implemented behaviour and deviations

Implemented in `services/code-memory/src/code_memory/database/schema.py`, wired into
`Application.startup()`, `HealthChecker.readiness()`, and `Application.stack_info()`.

- `EXPECTED_SCHEMA_REVISION = "0001_baseline"` is a code constant; no environment
  variable may override it. The gate reads `public.alembic_version` via
  `to_regclass` plus one SELECT of **every** current revision row, inside a 10-second
  bound, once at startup after dependency verification, and caches the result on the
  `Application` instance. Nothing migrates, creates tables, or repairs schema.
- Reported reasons are `compatible` (exactly one row equal to the pin), `missing_table`
  (no `alembic_version` table), `missing_revision` (table present but no rows),
  `mismatch` (one row, not the expected revision), `multiple_revisions` (two or more
  current heads — incompatible even when one row equals the pin, reported through
  `actual_revisions`), and `check_error` (unreadable or timed out). The last two exceed
  the outcomes listed in the plan; `check_error` is required so an unreachable or locked
  revision table degrades readiness instead of surfacing a raw driver error, and reports
  only the exception type name, never its message.
- **Deviation (deliberate): the guard and readiness fail closed when never evaluated.**
  `SchemaGate.require_compatible()` rejects unless the startup check proved
  compatibility, and `/health/ready` reports `degraded` with a `not_evaluated`
  diagnostic (plus the expected revision) whenever a gate was supplied but never
  evaluated. A database-dependent operation therefore runs only against a verified
  schema, and an unverified readiness cannot masquerade as ready. A `HealthChecker`
  built without any gate keeps its previous contract and reports no `schema` key.
- **Deviation (scope): no MCP tool handlers are wired to the guard yet.** The current
  surface is `stack_info` and `embedding_diagnostic`, neither of which reads the
  relational schema, so no artificial handler was added. The reusable guard is
  implemented, cached, and covered by tests; future database-dependent handlers must
  call `Application.require_schema()` before any SQL.
- `/health/live` stays healthy in every schema state, including `check_error` and
  `not_evaluated`. `/health/ready` degrades on any incompatible or unverified state, and
  `embedding_diagnostic` is unaffected by schema state. `stack_info` exposes the cached
  diagnostic without credentials, database URLs, or raw exception messages.
- `SchemaGate.reset()` clears the cached result; `Application.shutdown()` calls it, so
  the next startup re-evaluates. The service never crashes or restart-loops on schema
  state.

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