# Migration Strategy (CM-02-M1)

PostgreSQL schema evolution for Code Memory. Applies from CM-02-M2 onward.

## Tooling

- **Alembic** with the existing async SQLAlchemy engine
  (`sqlalchemy.ext.asyncio`, `asyncpg` driver — already in
  `services/code-memory/pyproject.toml`).
- Alembic is added as a dependency in **CM-02-M2 only**; CM-02-M1 introduces no
  dependencies (per milestone scope).
- Migration scripts are plain Alembic Python revisions; no autogenerate-only workflow.
  Autogenerate may be used to *draft* revisions, but every revision is hand-reviewed
  before commit (autogenerate cannot express CHECK constraints, partial unique indexes,
  or composite-FK intent reliably).

## Execution policy: explicit, never automatic

**The service must never apply migrations at startup.** The application lifecycle
(`application.py`) stays strictly read/write against an already-migrated schema.

- Migrations run **only** via an explicit operator command:
  `uv run alembic upgrade head` (or a pinned revision), executed from
  `services/code-memory/` with `DATABASE_URL` set.
- Deployment order is external and manual: migrate first, then roll the new service
  image. The current `compose.yaml` health/readiness flow is unchanged by this.
- Rationale: auto-migration on startup is risky under multi-replica or restart-storm
  conditions, hides schema changes from review, and conflicts with the CM-01 startup
  deadline design (a slow or locked migration would block the dependency-verification
  window).

## Schema compatibility gate (M2, implemented)

Because migrations are operator-run, the running service can face an unmigrated or
out-of-date schema. M2 therefore implements an explicit compatibility gate
(cm-02-m2-plan.md Step 8, ADR-006) in
`services/code-memory/src/code_memory/database/schema.py`:

- The image pins its expected Alembic revision in code (`EXPECTED_SCHEMA_REVISION`,
  currently `0001_baseline`); at startup the service reads **every** current
  `alembic_version` row once, caches the comparison result on the application
  instance, and never re-reads it afterwards. Nothing migrates, creates tables, or
  repairs schema.
- Compatibility requires exactly one current revision equal to the pin. Zero rows
  report `missing_revision`; two or more heads report `multiple_revisions` and are
  incompatible even when one row equals the pin, so no row is silently selected and no
  result depends on row ordering. A single non-matching row reports `mismatch`.
- `/health/ready` reports degraded with a structured reason on `missing_table`,
  `missing_revision`, `mismatch`, `multiple_revisions`, or `check_error`; it also
  degrades while a supplied gate has never been evaluated (`not_evaluated`).
  `/health/live` never depends on migration state and stays healthy in every case. The
  cached diagnostic is also exposed through the `stack_info` MCP tool without
  credentials or raw driver messages.
- While the gate is failed, database-dependent operations must call
  `SchemaGate.require_compatible()` before executing any SQL and are rejected with a
  structured `schema_incompatible` error carrying expected and actual revisions — no
  arbitrary SQL errors leak to callers. The guard is **fail-closed**: it also rejects
  while the gate has not been evaluated (a never-checked schema is not trusted). The
  current MCP surface has no database-dependent handler yet; this is the documented
  call site for future ones.
- Clearing the gate requires the operator to run `alembic upgrade head` and then
  restart the service (gate state is re-evaluated at startup; `shutdown()` drops the
  cached result), matching the deploy order above: migrate explicitly, then roll the
  image. The service never waits for, blocks on, or applies migrations.
- The startup check is one bounded single-row read inside CM-01's existing
  dependency-verification window; a failing or unreachable revision table degrades
  readiness instead of crashing the process, so bounded startup and shutdown
  guarantees are preserved.

## Versioning rules

1. `alembic_version` table tracks the applied revision; it is the only schema-state
   bookkeeping in the database.
2. Every revision has exactly one head at commit time; branches are merged, not left
   dangling.
3. Revisions are forward-only in practice: each change ships with a tested downgrade
   where feasible, but production recovery prefers **forward-fix** revisions over
   downgrades (a failed downgrade mid-incident is worse than a forward fix).
4. Constraint-adding revisions on large tables must be reviewed for locking impact
   (`NOT VALID` + `VALIDATE CONSTRAINT` pattern where the table may be non-empty).
5. Data migrations (backfills) are separate revisions from DDL, idempotent, and chunked.

## Initial baseline (proposed, CM-02-M2)

- Revision `0001_baseline`: creates all eight tables from
  [data-model.md](data-model.md) with their constraints and indexes, plus any Postgres
  extensions actually required (none are required by this design — no pgvector, no
  Citus; if OQ-7 later selects full-text search, `tsvector`/GIN needs no extension).
- The baseline is applied to a fresh database first; the existing compose stack
  (`postgres:19-alpine`, volume `./data/postgres`) currently has **no Code Memory
  tables**, so the first application is a clean install.

## Qdrant is not migrated

Qdrant state is derived and rebuildable (ADR-001, see
[uuid-qdrant-contract.md](uuid-qdrant-contract.md)):

- Collection creation (name, 1024 dims, distance, payload indices) is handled by
  application startup code in M2 — **idempotent create-if-missing**, which is allowed
  because it creates derived state, not authoritative state. (If the owner prefers
  collections to be operator-managed too, see open question OQ-8.)
- There are no "Qdrant migrations": schema drift in Qdrant is repaired by
  re-creating collections and re-embedding via reconciliation.

## Redis is not migrated

Redis holds cache and coordination state only, with no durability guarantees the schema
depends on. Key-naming conventions (project/repository prefixes) are documented in M2
but require no migration tooling; flush is always safe.

## Rollout checklist (for each future schema change)

1. Draft revision locally against a scratch database; review generated SQL.
2. Add/adjust tests that assert the new constraints behave (including isolation tests).
3. Apply to dev stack (`docker compose`), verify service health and existing tests.
4. Commit revision + model changes together; deploy image only after the target
   environment's `alembic upgrade head` succeeds.
5. Record the applied revision in the deploy notes (out of repo scope; process note).