# Code Memory — CM-02-M1 Persistence Architecture

Status: **Partially implemented.** CM-02-M2 Steps 1–8 are implemented (Alembic
scaffolding, baseline migration `0001_baseline`, typed SQLAlchemy 2.x models, the
project/repository/branch registry services, indexing-run and chunk persistence, the
Qdrant collection bootstrap with sync/reconciliation primitives, agent-memory plus
documentation source/chunk persistence with the Step 7 review corrections, and the
Step 8 schema compatibility gate: a pinned expected revision verified once at
startup, cached, exposed through `/health/ready` and `stack_info`, with a
fail-closed `SchemaGate.require_compatible()` guard for database-dependent
operations and no automatic migrations, per ADR-006). Later milestones (retrieval,
indexing, memory CRUD wiring) remain design only. This package remains the reviewable
specification for the remaining steps.

This package defines the PostgreSQL persistence layer for Code Memory: a single shared
instance that serves multiple projects, with a data-driven project/repository registry,
strict ownership isolation, and PostgreSQL as the authoritative store backed by Qdrant
(vector search) and Redis (cache/coordination only).

## Contents

| File | Purpose |
| --- | --- |
| [data-model.md](data-model.md) | Entity definitions, columns, constraints, indexes, scope rules, UUID/Qdrant contract |
| [erd.md](erd.md) | Mermaid entity-relationship diagram |
| [ownership-and-isolation.md](ownership-and-isolation.md) | Ownership model, scope semantics, isolation enforcement, search scoping |
| [uuid-qdrant-contract.md](uuid-qdrant-contract.md) | UUID identity, shared collections, write/read paths, reconciliation, invariants |
| [migration-strategy.md](migration-strategy.md) | Alembic setup, explicit execution policy, versioning and rollback rules |
| [decisions.md](decisions.md) | ADRs ADR-001 … ADR-006 (key decisions and rationale) |
| [open-questions.md](open-questions.md) | Items requiring owner approval before or during CM-02-M2 |
| [cm-02-m2-plan.md](cm-02-m2-plan.md) | Proposed implementation breakdown for the next milestone |
| [incremental-indexing-plan.md](incremental-indexing-plan.md) | Incremental indexing & snapshot consistency plan (design only; revised in place) |
| [rust-core-stage-c-notes.md](rust-core-stage-c-notes.md) | Rust Core Stage C implementation notes, HTTP surface, error mapping, and recorded Python divergences |
| [application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md) | Canonical consolidated architecture: approved REST/gRPC transports (PD-26), shared application layer (PD-27), reactive durable events (PD-28), Dashboard framework policy and communication boundaries (PD-29), and canonical application contracts vs OpenAPI/Protobuf transport roles |
| [rust-core-p4e-durable-jobs-readiness.md](rust-core-p4e-durable-jobs-readiness.md) | P4e implementation-readiness review: shared application events and durable async jobs — verified current state, proposed design, database model, unresolved decisions, and P4e/P4f sequencing (documentation only; no implementation or migration) |

## System context (grounded in the current repository)

- **Service**: `services/code-memory` — FastMCP server, Python 3.14, SQLAlchemy 2.x
  (async, `asyncpg`), Qdrant client, Redis client.
- **Infrastructure** (`compose.yaml`): PostgreSQL 19 (`postgres:19-alpine`, persistent
  volume `./data/postgres`), Qdrant, Redis 8, Unsloth embedding server.
- **Config** (`config/settings.py`): `DATABASE_URL` (must be a PostgreSQL URL),
  `REDIS_URL`, `QDRANT_URL` + API key, three configured Qdrant collections
  (`code_chunks`, `agent_memories`, `documentation_chunks`), embedding model at a fixed
  **1024** dimensions (`REQUIRED_EMBEDDING_DIMENSIONS`).
- **Persistence code today**: Alembic scaffolding and the `0001_baseline` migration
  create all eight tables; typed SQLAlchemy 2.x models live in `database/`-adjacent
  `db_models/`; registry services (Step 4) implement project/repository/branch CRUD.
  `database/postgres.py` remains the async `AsyncEngine` with connectivity `check()`.
- **Constraints reaffirmed**: no Oracle; no per-project Qdrant collections; no auto-migration
  at service startup; PostgreSQL is the only source of truth.

## Document conventions

- All identifiers in this package are proposals. Example values are placeholders written
  as `<...>` and never reference real projects, repositories, paths, or credentials.
- SQL is PostgreSQL dialect. UUIDs are `uuid` columns; the application generates UUIDv7.
- "M2" refers to the CM-02-M2 implementation milestone described in
  [cm-02-m2-plan.md](cm-02-m2-plan.md).