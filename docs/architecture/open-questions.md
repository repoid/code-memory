# Open Questions and Risks (CM-02-M1)

Items that require owner approval or a decision before/during CM-02-M2. None of these
block the design baseline; each has a proposed default so M2 is not stalled, but the
defaults are **proposals, not approvals**.

| ID | Question | Proposed default | Blocks | Impact if decided differently |
| --- | --- | --- | --- | --- |
| OQ-1 | **Session authentication.** Session-scoped memories trust the caller-asserted `session_id`. Is there an authN layer (MCP client identity) planned, and should session scope be cryptographically bound to it? | Defer to CM-03; M2 treats `session_id` as an opaque, unauthenticated string. | Nothing in M2 | If auth lands earlier, `agent_memories.session_id` may need a binding column and isolation tests change. |
| OQ-2 | **Historical chunk cleanup/archival.** The retention policy is settled: history is preserved (branch deletion is rejected while runs/chunks exist; no CASCADE from branches to runs). What remains open: who performs cleanup/archival of old runs and chunks (admin command, periodic job, manual SQL), and whether superseded-run chunks should be flagged for retrieval exclusion. | Retrieval filters to the branch's latest run; cleanup is a manual/admin operation, not automatic. | M2 admin tooling | An automatic archival job would need a scheduling mechanism (cf. OQ-6) and Qdrant point deletes for archived chunks. |
| OQ-3 | **Project deletion procedure.** `ON DELETE RESTRICT` everywhere means deleting a project with children must be an explicit drain. Approve a documented multi-step teardown (chunks→runs→branches→memories/doc sources→repository→project, mirroring Qdrant point deletes)? | Yes; document in M2 runbooks, implement as an admin operation, not MCP tool. | M2 admin tooling | Without it, projects become undeletable in practice. |
| OQ-4 | **Hard tenant separation.** Row-level scoping (ADR-005) is logical, not physical. Is logical isolation sufficient for all current/future consumers? | Yes for now; escalate to per-project schemas only if a compliance requirement appears. | Nothing in M2 | Per-project schemas would invalidate ADR-005 and require engine/pool redesign. |
| OQ-5 | **Duplicate documentation ingestion.** Should identical `content_hash` within a scope be rejected (unique index) or accepted with a warning? | Reject via the three explicit partial unique indexes in data-model.md §7 (`uq_documentation_sources_global_hash`, `uq_documentation_sources_project_hash`, `uq_documentation_sources_repo_hash`); application surfaces a conflict error. | M2 ingestion API | Warning-only mode needs the three partial indexes dropped; re-ingestion idempotence then relies on app logic alone. |
| OQ-6 | **Reconciliation job mechanism and cadence.** Periodic task inside the service, cron, or manual command? Frequency? | In-service periodic task, configurable interval (default 15 min), off by default in development. | M2 implementation detail | Any mechanism works; contract (§5 of uuid-qdrant-contract.md) is mechanism-agnostic. |
| OQ-7 | **PostgreSQL full-text search.** Do consumers need keyword/BM25-style search alongside vector search in M2? | No; vector-only in M2. `tsvector`+GIN can be added later without extension. | Nothing in M2 | Adding FTS later is additive (new columns/GIN index), no schema break. |
| OQ-8 | **Qdrant collection creation ownership.** Should the service create collections idempotently at startup (current proposal), or should an operator/script own it? | Service creates if missing at startup (derived state, allowed under ADR-006). | M2 startup code | Operator-owned creation means M2 startup must *report* missing collections (like today's `check()`) and degrade readiness. |
| OQ-9 | **Local-only repository identity.** A path-derived key was rejected (relocation would change identity). Proposed replacement (data-model.md §2): `local:<random-uuid7-token>` generated once at registration, stored in `canonical_key`, path-independent; optional `.code-memory` marker file in the checkout for duplicate-registration prevention, with fail-closed behavior when the marker is missing/stale. Approve the scheme and the marker-file mechanism? | Yes, as specified in data-model.md §2 (prefix reserved against collisions; marker never committed; lost marker requires explicit operator key or explicit new-registration confirmation). | M2 registry API (Step 4) | A different scheme changes key format and duplicate-detection mechanics only; no schema impact before first data. Without any duplicate-prevention mechanism, two registrations of one local checkout create two repositories. |
| OQ-10 | **Memory TTL vs. importance.** Is `expires_at` (proposed nullable TTL) the right lifecycle control for memories, or should eviction be importance-based with no explicit TTL? | Keep nullable `expires_at` (explicit, simple); importance-based eviction deferred. | M2 sweep job | Importance-based eviction changes the sweep job design, not the schema. |

Defaults exercised by CM-02-M2 Step 7 (still proposals, not approvals):

- **OQ-5** — duplicate documentation content is rejected within a scope by the three
  partial unique indexes; `DocumentationSourceService` maps the database `IntegrityError`
  to a structured `SourceConflictError`, never a raw DB exception.
- **OQ-10** — `AgentMemoryService.sweep_expired` deletes expired `agent_memories` rows and
  their Qdrant points; archiving reuses the same column (`expires_at`) instead of adding a
  flag. Importance-based eviction remains deferred.
- **OQ-1** — session-scoped memories still treat `session_id` as an opaque, unauthenticated
  string; caller-supplied project identity is validated against the ownership lattice but is
  not authentication. The Step 7 review corrections make the caller-asserted context a
  required argument on every memory, source, and chunk operation (see
  ownership-and-isolation.md Layer 1), so the trust boundary is now explicit at each call,
  but it remains caller-asserted until an authN layer lands.

## Resolved

| ID | Decision | Decided | Outcome |
| --- | --- | --- | --- |
| OQ-11 | **Cross-project repository sharing.** | 2026-12-16 (owner) | **APPROVED / RESOLVED.** Owner decision (authoritative, not a proposal): *Global `canonical_key` uniqueness — one remote repository belongs to exactly one Code Memory project.* A single canonical remote repository identity may belong to exactly one project; multiple repositories per project remain supported. No repository sharing, aliases, or cross-project ownership are introduced. Repository relocation does not change canonical identity. The invariant is database-enforced by the global unique constraint `uq_repositories_canonical_key` on `repositories.canonical_key` (data-model.md §2) and recorded in ADR-004. History: the question was raised when the review required documenting that global uniqueness is intentional; the design proposal ("keep global uniqueness as an intentional invariant") was approved by the owner as stated. |

## Risks

| Risk | Likelihood | Mitigation in design |
| --- | --- | --- |
| Query handler forgets scope filter → cross-project leak | Medium (classic bug class) | Mandatory scope argument, filter built from resolved scope object, dedicated M2 isolation tests (Layer 4). |
| Qdrant/Postgres drift grows unbounded between reconciliations | Medium | Read path always resolves through PostgreSQL; reconciliation is idempotent; drift counts logged. |
| Re-embedding cost on model change is high (all vectors) | Low (model is pinned at 1024 dims) | Accepted consequence (ADR-001); batched, rate-limited backfill. |
| Large `code_chunks.content` table bloats database | Medium | History retention decision (OQ-2); content could move to object storage later — schema keeps `content` for M2 simplicity. |
| Composite-FK pattern misused by future contributors | Low | Pattern documented in data-model.md §3 and ERD notes; M2 model code encodes it once, centrally. |
| Startup reads unmigrated schema → confusing errors | Medium | ADR-006 + cm-02-m2-plan.md Step 8: schema compatibility gate verifies the expected Alembic revision, degrades readiness (liveness unaffected), and fail-closed rejects database-dependent operations with a structured `schema_incompatible` error instead of raw SQL failures. |

## Decisions already settled in this package (for reviewer confirmation)

1. Eight-table schema as specified in [data-model.md](data-model.md).
2. UUIDv7 application-generated ids = Qdrant point ids (ADR-003).
3. Shared collections + payload isolation (ADR-002).
4. `canonical_key` repository identity, path as metadata (ADR-004); global uniqueness is
   **owner-approved** (OQ-11 resolved 2026-12-16 — see "Resolved" below): one remote
   repository belongs to exactly one project.
5. Explicit Alembic migrations, no startup auto-apply (ADR-006).
6. Global scope = explicit NULL ownership, never "default project" (ownership doc §1).
7. No implicit cross-project fallback search (ownership doc §Layer 1).
8. Repository-implies-project universal invariant in all scopes, including session
   (CHECK + composite FK; data-model.md §6–7).
9. Chunk→run provenance (repository, branch, commit) enforced by one 4-column composite
   FK; commit provenance is database-level, not application-only (data-model.md §5).
10. Deletion lifecycle: history preserved; branch/run/repository/project deletion
   rejected while dependents exist; only CASCADE is `documentation_chunks.source_id`
   (data-model.md "Referential integrity and deletion lifecycle").
11. Documentation-source duplicate rejection via three explicit per-scope partial
   unique indexes (NULL-semantics rationale in data-model.md §7); policy unchanged —
   identical content rejected within the same scope (OQ-5 still tracks a possible
   later relaxation).
12. Commit SHA format enforced by named CHECK constraints on all three SHA columns
   (`ck_repository_branches_head_commit_sha`, `ck_indexing_runs_commit_sha`,
   `ck_code_chunks_commit_sha`): exactly 40 case-insensitive hex chars; kept
   separate from 64-hex SHA-256 `content_hash` validation (data-model.md §3–5).
13. Schema compatibility gate: pinned expected revision verified at startup, exposed
   via readiness (liveness independent), database-dependent operations fail-closed
   with structured errors; migrations never auto-applied (ADR-006,
   migration-strategy.md, cm-02-m2-plan.md Step 8).