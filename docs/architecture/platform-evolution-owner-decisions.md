# Code Memory Platform Evolution — Owner Decisions

**Status:** All decisions **Proposed**. None approved. This document is individually answerable;
each decision can be approved, deferred, or rejected independently.
**Date:** 2026-12-21
**Companion:** [platform-evolution-plan.md](platform-evolution-plan.md).

Conventions:
- **Current state** — verified repo fact (git `main` @ `1ddb116`, 2026-12-21).
- **Options** — mutually exclusive choices.
- **Recommendation** — the author's suggestion, not an approval.
- **Consequences** — what follows from each option.
- **Dependencies** — which other decisions/phases this one gates.
- **Implementation authorization** — explicit field; a decision being *recorded* does not mean
  implementation starts. Implementation begins only when the owner sets this field to *approved*.

---

## PD-1 — Introduce the Rust Core at all

**Current state.** `services/code-memory-rs` does not exist. The Python Core
(`services/code-memory`) is the only Core; indexing is synchronous within the MCP call
(`repository_index`), bounded by `INDEXING_WORKERS=1`.

**Options.**
- **A. Introduce Rust Core now** (performance/concurrency path alongside Python).
- **B. Defer Rust Core** until incremental-indexing Stage 1 proves the need.
- **C. Never** — Python Core stays the only Core.

**Recommendation.** B (defer). The Rust Core's value is concentrated in Stage 1+ Git-ancestry
incremental indexing and parallel embed dispatch; introducing it before Stage 0/1 adds a second
implementation to keep in sync without a proven bottleneck.

**Consequences.**
- A: two Cores to keep behaviorally consistent; contract tests required; ADR-004/OQ-11 identity
  must be shared, not duplicated.
- B: Python Core remains the sole implementation until Stage 1; lower risk, slower indexing.
- C: indexing throughput stays GIL-bound; multi-Core orchestration (§5.10) never happens.

**Dependencies.** Gates PD-2 (multi-Core orchestration) and phase P4.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-2 — Multi-Core orchestration scope

**Current state.** No orchestrator exists. Python Core serves MCP directly.

**Options.**
- **A. In scope for this evolution** (coordinator dispatches jobs across Cores).
- **B. Later phase** (after PD-1 and Stage 1 land).
- **C. Out of scope** (single Core forever).

**Recommendation.** B. Orchestration only matters once there are two Cores (PD-1) and incremental
indexing (Stage 1). Doing it earlier is speculative.

**Consequences.**
- A: coordinator service added to deployment; MCP surface unchanged; more moving parts.
- B: orchestration deferred; Python Core serves everything meanwhile.
- C: no coordinator; Cores (if any) are independent, not orchestrated.

**Dependencies.** Requires PD-1 = A and PD-6 (Stage 0/1). Gates phase P7.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-3 — Dashboard audience and scope

**Current state.** `services/dashboard` does not exist. No web surface; MCP only.

**Options.**
- **A. Team-facing** (developers browse projects/search/memory).
- **B. Operator-facing** (admin: health, schema, reconciliation, runs).
- **C. Both** (team + operator surfaces).

**Recommendation.** C, but phased: read-only operator surface first (P1), team surface after auth
(P0). The operator surface can ship before full auth because it is admin-only.

**Consequences.**
- A: requires P0 auth; larger surface; user accounts.
- B: can ship with existing caller-asserted identity; smaller surface; ops value.
- C: both; most value, most work.

**Dependencies.** A and C require PD-4. Gates phase P1.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-4 — Dashboard authentication model (resolves OQ-1)

**Current state.** No authN/authZ. Every operation trusts a caller-asserted `project_id`
(ownership doc Layer 1; OQ-1 open, deferred to CM-03). Session scope is an opaque string.

**Options.**
- **A. Token/API-key auth** at the gateway; identity maps to projects.
- **B. Session/OAuth auth** with cryptographic session binding (closes OQ-1 fully).
- **C. Defer** — Dashboard ships unauthenticated (operator-only).

**Recommendation.** A for P1 (operator surface), B for P2 (team surface). C only if PD-3 = B.

**Consequences.**
- A: lightweight; binds caller to a project set; does not cryptographically bind sessions.
- B: resolves OQ-1; `agent_memories.session_id` may need a binding column; isolation tests change.
- C: no auth; Dashboard is admin-only; team surface blocked.

**Dependencies.** Gates PD-3 (A/C) and phase P0. Interacts with OQ-1 and ownership Layer 1.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-5 — Semantic chunking adoption

**Current state.** Pure line-window chunking (`indexing/chunker.py`, 80 lines, cap 200,
`CHUNK_KIND="file"`). `tree-sitter-language-pack>=0.10` is declared but unused.

**Options.**
- **A. Adopt now** (symbol-aware chunks via tree-sitter; ADR-001 re-embedding event).
- **B. Adopt after incremental Stage 1** (chunker upgrade alongside snapshot work).
- **C. Keep line-window** (no semantic chunking).

**Recommendation.** B. Semantic chunking changes embeddings (ADR-001), so it is a re-embedding
event; pairing it with Stage 1 batches the re-embedding cost and lets the Rust Core execute it.

**Consequences.**
- A: immediate chunk quality gain; full re-embedding now; reconciliation determinism must hold.
- B: re-embedding deferred and batched with Stage 1; lower total cost.
- C: no semantic chunks; retrieval stays line-window granularity.

**Dependencies.** Triggers ADR-001 re-embedding regardless of option. Gates phase P2.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-6 — Incremental-indexing Stage 0 execution (OD-7)

**Current state.** Incremental plan Revision 4.3: OD-1…OD-8 APPROVED, OD-9 DEFERRED. Stage 0 is
design-only; no `active_run_id` column; no Stage 0 migration executed. OD-7 requires Stage 0
migration to have its own approval.

**Options.**
- **A. Approve and execute Stage 0 now** (read-only snapshot eligibility).
- **B. Approve Stage 0, execute later** (design accepted, execution deferred).
- **C. Defer all incremental work.**

**Recommendation.** A, because Stage 0 is read-only and gates the Rust Core (PD-1) and Stage 1
reconciler (§7.6). It is the lowest-risk unblock.

**Consequences.**
- A: `active_run_id` column and membership tables added; read-only; no behavior change to indexing.
- B: design accepted; execution waits; Rust Core stays blocked.
- C: indexing stays full-rebuild; no snapshots.

**Dependencies.** Gates PD-1 (Rust Core), phase P3, and downstream P4/P5. Honours OD-1…OD-8.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-7 — Additional embedding providers

**Current state.** One provider: Unsloth (`unsloth/Qwen3-Embedding-0.6B`, 1024 dims,
OpenAI-compatible). `EmbeddingProvider` ABC exists. Anthropic has no embedding API; Voyage AI is
the embedding provider.

**Options.**
- **A. Add Voyage AI** (managed embeddings; 1024 dims or ADR-001 event).
- **B. Add more providers** (Voyage + others behind the ABC).
- **C. Keep Unsloth only.**

**Recommendation.** A if a managed provider is desired; C otherwise. Provider selection stays
deployment-time (ADR-001).

**Consequences.**
- A: managed embeddings; may change dimensions → ADR-001 re-embedding if ≠ 1024.
- B: more adapters; more config surface.
- C: no change; Unsloth remains the only path.

**Dependencies.** Interacts with ADR-001. Gates phase P6.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-8 — Vector backend selection (MBR register)

**Current state.** Qdrant is the only vector backend (ADR-002, three collections). The assessment
proposes six backends (Qdrant, LanceDB, Vespa, PostgreSQL/pgvector, MongoDB Vector Search,
Redis 8 Search); MBR-01…MBR-11 Proposed; UQ-1…UQ-11 open. ADR-002 currently rejects pgvector.

**Options.**
- **A. Keep Qdrant only** (defer all backends).
- **B. Approve pgvector** (resolves ADR-002 conflict; PG-authoritative alignment).
- **C. Approve a second backend** (e.g. LanceDB or Redis 8 Search) per MBR.
- **D. Approve multiple backends** (full six-provider scope).

**Recommendation.** A now; revisit after Stage 1. pgvector (B) is the most strategically aligned
(PG is already authoritative) but requires an ADR-002 amendment and an owner decision.

**Consequences.**
- A: no backend change; assessment stays proposal.
- B: ADR-002 amended; pgvector becomes in-scope; conflicts §10.1 resolved.
- C: second backend added; `VectorBackend` trait exercised.
- D: full scope; largest surface; Redis 8 Search AGPLv3 posture must be resolved (MBR open).

**Dependencies.** Interacts with ADR-002, MBR-01…MBR-11, UQ register. Gates phase P6.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-9 — Deployment bundle formalization

**Current state.** `compose.yaml` (5 services) + `compose.gpu.yaml` (35-byte fragment) + `.env` +
`setup.sh`. No named bundles.

**Options.**
- **A. Formalize bundles now** (minimal / gpu / team / prod as additive overlays).
- **B. Formalize after Dashboard + Rust Core land.**
- **C. Keep ad hoc Compose.**

**Recommendation.** B. Bundles are most useful once the team surface (Dashboard) and Rust Core
exist; formalizing early would freeze shapes that P1/P4 change.

**Consequences.**
- A: versioned bundles early; may need revision after P1/P4.
- B: bundles reflect the final component set.
- C: no formalization; ad hoc Compose continues.

**Dependencies.** Requires PD-1, PD-3. Gates phase P8. Does not change the Redis
independent-deployment or Sentinel-non-reuse rules.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## Roadmap matrix

Separates what exists from what is planned. "Owner-approval-required" marks items that cannot
start without a PD above.

| Item | Class | Phase | Owner-approval-required | Notes |
| --- | --- | --- | --- | --- |
| Python Core (10 MCP tools) | **Existing** | — | No | Implemented, tested |
| PostgreSQL 8-table store + schema gate | **Existing** | — | No | ADR-006 |
| Line-window chunking | **Existing** | — | No | `CHUNK_KIND="file"` |
| Qdrant 3-collection write path | **Existing** | — | No | ADR-002/003 |
| Retrieval (filter → PG resolve) | **Existing** | — | No | Ownership layers |
| Reconciler skeleton | **Partial** | superseded at P5 | No (already built, unwired) | Not §7.6-equivalent |
| Memory / documentation services | **Partial** | exposed later | No | Implemented, not MCP-exposed |
| Auth layer (OQ-1) | **New design** | P0 | **PD-4** | Blocks Dashboard team surface |
| Dashboard | **New design** | P1 | **PD-3, PD-4** | Independent service |
| Semantic chunking | **New design** | P2 | **PD-5** | ADR-001 re-embedding event |
| Incremental Stage 0 | **New design** | P3 | **PD-6 (OD-7)** | Read-only |
| Rust Core | **New design** | P4 | **PD-1, PD-2** | Performance path |
| Incremental Stage 1 + §7.6 reconciler | **New design** | P5 | **PD-6** | Supersedes skeleton |
| Embedding providers (Voyage) | **New design** | P6 | **PD-7** | Anthropic has no embedding API |
| Vector backends | **New design / future** | P6 | **PD-8** | MBR register |
| Multi-Core orchestration | **Future** | P7 | **PD-2** | Requires PD-1 |
| Deployment bundles | **New design** | P8 | **PD-9** | Additive overlays |
| Multi-user / multi-branch | **Future** | P0+P1 | **PD-4** | Identity layer first |

---

## Explicit conflicts

Recorded here for resolution; not resolved by editing the source documents.

| # | Conflict | Documents | Resolution path |
| --- | --- | --- | --- |
| C-1 | ADR-002 rejects pgvector; assessment proposes it | `decisions.md`, assessment | PD-8 |
| C-2 | ADR-001 no vector migration; semantic chunking changes embeddings | `decisions.md`, plan §5.3 | PD-5 |
| C-3 | OQ-1 authN deferred; Dashboard needs auth | `open-questions.md`, plan §5.2 | PD-4 |
| C-4 | OQ-4 logical isolation; multi-user may need physical | `open-questions.md`, plan §5.7 | PD-4 / OQ-4 |
| C-5 | Reconciler skeleton ≠ §7.6 contract | `sync/reconcile.py`, plan §5.4 | PD-6 (supersede at Stage 1) |
| C-6 | ADR-004/OQ-11 global identity; multi-Core must share it | `decisions.md`, plan §5.1 | PD-1 (Rust Core honours OQ-11) |
| C-7 | Compose Redis (cache) vs Redis 8 Search (backend) | `compose.yaml`, assessment | PD-8 (independent deployment) |

---

## Approval record

| Decision | Owner decision | Date | Notes |
| --- | --- | --- | --- |
| PD-1 | *(pending)* | | |
| PD-2 | *(pending)* | | |
| PD-3 | *(pending)* | | |
| PD-4 | *(pending)* | | |
| PD-5 | *(pending)* | | |
| PD-6 | *(pending)* | | |
| PD-7 | *(pending)* | | |
| PD-8 | *(pending)* | | |
| PD-9 | *(pending)* | | |

No decision in this document is approved by recording it. Implementation begins only when the
owner sets the corresponding **Implementation authorization** field to *approved*.

---

*End of platform-evolution-owner-decisions.md*