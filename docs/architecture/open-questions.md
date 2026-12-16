# Open Questions and Risks (CM-02-M1)

Items that require owner approval or a decision before/during CM-02-M2. None of these
block the design baseline; each has a proposed default so M2 is not stalled, but the
defaults are **proposals, not approvals**.

| ID | Question | Proposed default | Blocks | Impact if decided differently |
| --- | --- | --- | --- | --- |
| OQ-1 | **Session authentication.** Session-scoped memories trust the caller-asserted `session_id`. Is there an authN layer (MCP client identity) planned, and should session scope be cryptographically bound to it? | Defer to CM-03; M2 treats `session_id` as an opaque, unauthenticated string. | Nothing in M2 | If auth lands earlier, `agent_memories.session_id` may need a binding column and isolation tests change. |
| OQ-2 | **Chunk retention / reindex semantics.** When a new commit is indexed on a branch, are previous runs' `code_chunks` deleted (hard delete + Qdrant point delete), kept for history, or marked stale? | Keep history (RESTRICT FKs already protect runs); retrieval filters to the branch's latest run; add a retention sweep later. | M2 retrieval queries | Hard delete simplifies Qdrant sync but loses provenance; keeping history grows storage and needs a cleanup job. |
| OQ-3 | **Project deletion procedure.** `ON DELETE RESTRICT` everywhere means deleting a project with children must be an explicit drain. Approve a documented multi-step teardown (delete runs→chunks→branches→repo→project, mirroring Qdrant deletes)? | Yes; document in M2 runbooks, implement as an admin operation, not MCP tool. | M2 admin tooling | Without it, projects become undeletable in practice. |
| OQ-4 | **Hard tenant separation.** Row-level scoping (ADR-005) is logical, not physical. Is logical isolation sufficient for all current/future consumers? | Yes for now; escalate to per-project schemas only if a compliance requirement appears. | Nothing in M2 | Per-project schemas would invalidate ADR-005 and require engine/pool redesign. |
| OQ-5 | **Duplicate documentation ingestion.** Should identical `content_hash` within a scope be rejected (unique index) or accepted with a warning? | Unique index (proposed in data-model.md §7); application surfaces a conflict error. | M2 ingestion API | Warning-only mode needs the unique index dropped; re-ingestion idempotence then relies on app logic alone. |
| OQ-6 | **Reconciliation job mechanism and cadence.** Periodic task inside the service, cron, or manual command? Frequency? | In-service periodic task, configurable interval (default 15 min), off by default in development. | M2 implementation detail | Any mechanism works; contract (§5 of uuid-qdrant-contract.md) is mechanism-agnostic. |
| OQ-7 | **PostgreSQL full-text search.** Do consumers need keyword/BM25-style search alongside vector search in M2? | No; vector-only in M2. `tsvector`+GIN can be added later without extension. | Nothing in M2 | Adding FTS later is additive (new columns/GIN index), no schema break. |
| OQ-8 | **Qdrant collection creation ownership.** Should the service create collections idempotently at startup (current proposal), or should an operator/script own it? | Service creates if missing at startup (derived state, allowed under ADR-006). | M2 startup code | Operator-owned creation means M2 startup must *report* missing collections (like today's `check()`) and degrade readiness. |
| OQ-9 | **Local-only repositories.** Repos with no remote need a synthesized `canonical_key` (ADR-004). Approve scheme, e.g. `local:<workspace-relative-path-hash>`? | Yes, with a distinct prefix so it can never collide with a remote-derived key. | M2 registry API | Different scheme changes key format only; no migration impact before first data. |
| OQ-10 | **Memory TTL vs. importance.** Is `expires_at` (proposed nullable TTL) the right lifecycle control for memories, or should eviction be importance-based with no explicit TTL? | Keep nullable `expires_at` (explicit, simple); importance-based eviction deferred. | M2 sweep job | Importance-based eviction changes the sweep job design, not the schema. |

## Risks

| Risk | Likelihood | Mitigation in design |
| --- | --- | --- |
| Query handler forgets scope filter → cross-project leak | Medium (classic bug class) | Mandatory scope argument, filter built from resolved scope object, dedicated M2 isolation tests (Layer 4). |
| Qdrant/Postgres drift grows unbounded between reconciliations | Medium | Read path always resolves through PostgreSQL; reconciliation is idempotent; drift counts logged. |
| Re-embedding cost on model change is high (all vectors) | Low (model is pinned at 1024 dims) | Accepted consequence (ADR-001); batched, rate-limited backfill. |
| Large `code_chunks.content` table bloats database | Medium | History retention decision (OQ-2); content could move to object storage later — schema keeps `content` for M2 simplicity. |
| Composite-FK pattern misused by future contributors | Low | Pattern documented in data-model.md §3 and ERD notes; M2 model code encodes it once, centrally. |
| Startup reads unmigrated schema → confusing errors | Medium | ADR-006: service verifies `alembic_version` at startup and fails readiness with a clear message (M2). |

## Decisions already settled in this package (for reviewer confirmation)

1. Eight-table schema as specified in [data-model.md](data-model.md).
2. UUIDv7 application-generated ids = Qdrant point ids (ADR-003).
3. Shared collections + payload isolation (ADR-002).
4. `canonical_key` repository identity, path as metadata (ADR-004).
5. Explicit Alembic migrations, no startup auto-apply (ADR-006).
6. Global scope = explicit NULL ownership, never "default project" (ownership doc §1).
7. No implicit cross-project fallback search (ownership doc §Layer 1).