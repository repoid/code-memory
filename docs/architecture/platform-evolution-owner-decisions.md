# Code Memory Platform Evolution — Owner Decisions

**Status:** PD-1, PD-3, PD-4, PD-8, PD-10, PD-26, PD-27, PD-28, and PD-29 are **Approved**; PD-6 is
**Deferred**; all other decisions are **Proposed**. This document is individually answerable; each
decision can be approved, deferred, or rejected independently.
**Date:** 2026-12-21
**Revision 2 (2026-12-21):** baseline `611c3a6e9cb22aac6f7e15bf5e0e599414582b3f`. Architecture-correction
pass. Clarification notes added under PD-6, PD-26, and PD-29; **no decision status changed** — PD-6
remains Deferred and PD-26/PD-27/PD-29 remain Approved. Documentation-only.
**Companion:** [platform-evolution-plan.md](platform-evolution-plan.md).
**Architecture:** [application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md)
consolidates the approved service, transport, reactive, and UI decisions into one canonical document.

Conventions:
- **Current state** — verified repo fact (git `main` @ `cbd9dc0`, 2026-12-21; the `1ddb116`
  baseline referenced in earlier revisions is superseded by `db1cd64` and `bbd3396`; the vector-backend
  abstraction was subsequently introduced in `7df73fc` and hardened in `d8ea78e`; the Rust Core was
  subsequently built up through Stage C in `93c9261`, `23cfdec`, `1602a42`, and `cbd9dc0`).
- **Options** — mutually exclusive choices.
- **Recommendation** — the author's suggestion, not an approval.
- **Consequences** — what follows from each option.
- **Dependencies** — which other decisions/phases this one gates.
- **Implementation authorization** — explicit field; a decision being *recorded* does not mean
  implementation starts. Implementation begins only when the owner sets this field to *approved*.

---

## PD-1 — Introduce the Rust Core at all

**Current state.** `services/code-memory-rs` did not exist when this decision was recorded (git
`main` @ `bbd3396`); it now does. The Rust Core is implemented through Stage C (`1602a42`,
documented in `cbd9dc0`) and serves HTTP/JSON over Axum. The Python Core (`services/code-memory`)
remains the only MCP surface; indexing is synchronous within the MCP call (`repository_index`),
bounded by `INDEXING_WORKERS=1`. Rust indexing is likewise synchronous within the HTTP request
(`services/code-memory-rs/src/api.rs:243-269`); the durable asynchronous job model in PD-28 is
approved but not implemented.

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

**Implementation authorization:** ☐ proposed ☑ approved ☐ deferred ☐ rejected

**Owner decision (2026-12-21).** Approved — Option A. The Rust Core is introduced now, alongside the
Python Core, as the provider-independent execution path with Qdrant as the only initial vector
provider. Implementation authorized. (Supersedes the recommendation of B.)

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

**Implementation authorization:** ☐ proposed ☑ approved ☐ deferred ☐ rejected

**Owner decision (2026-12-21).** Approved — Option B. Operator-facing audience first (health,
schema, reconciliation, runs). Implementation authorized for the operator surface. (Supersedes the
recommendation of C.)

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

**Implementation authorization:** ☐ proposed ☑ approved ☐ deferred ☐ rejected

**Owner decision (2026-12-21).** Approved — Option A. Token/API-key authentication at the gateway;
identity maps to projects. Implementation authorized. Option B (session/OAuth) is not approved here.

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

**Implementation authorization:** ☐ proposed ☐ approved ☑ deferred ☐ rejected

**Owner decision (2026-12-21).** Deferred. Incremental-indexing Stage 0 execution and its migration
are deferred; the design remains as recorded. (Supersedes the recommendation of A.) PD-1 was
approved independently of this deferral.

**Clarification (2026-12-21, revision 2).** The Stage 0 dependency is **capability-level**, not a single
broad phase gate. Stage 0 is **not required** by the shared Rust application layer, REST/JSON/OpenAPI
contract hardening, the gRPC/Tonic transport, cross-transport conformance, the Dashboard implementation
(including the multi-Core registry), or a basic durable asynchronous job architecture. Stage 0 **is
required** by active-snapshot selection and by Stage 0 reconciliation and activation. A new durable
job/event schema requires its own migration authorization under ADR-006, distinct from the Stage 0
migration. SSE and gRPC streaming depend on whichever durable event/job capabilities are selected, not
on Stage 0. Destructive reconciliation is governed by the exact approved §7.6 three-condition rule plus
the relevant implementation authorization. See
[platform-evolution-plan.md](platform-evolution-plan.md) §5.4 and
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md)
§14.3. This clarifies PD-6; **its status remains Deferred** and no authorization is added.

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

**Implementation authorization:** ☐ proposed ☑ approved ☐ deferred ☐ rejected

**Owner decision (2026-12-21).** Approved — Option A. Qdrant remains the only vector backend,
behind the provider-independent contract (PD-10). MBR-01…MBR-11 remain Proposed. (Matches the
recommendation.)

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

## PD-10 — Compatibility contract and capability negotiation

**Current state.** Qdrant-specific calls are already isolated behind two seams
(`sync/writepath.py` `QdrantSyncService` and `retrieval/search.py`); assessment §C.1 already
specifies a mandatory `VectorStoreBackend` contract with `capabilities()` and `CapabilityError`.
No contract exists in code.

**Options.**
- **A. Adopt the assessment §C.1/§C.2 contract as the portable layer** (mandatory: dense search,
  metadata filtering, CRUD incl. `get_by_ids(with_vectors=True)`, batch interface; optional:
  partial update, sparse, hybrid, FTS, quantization, advanced ranking, distributed, replication).
- **B. Design a thinner contract** (search + CRUD only) and defer capability negotiation.
- **C. Defer any contract until a second backend is approved.**

**Recommendation.** A. The mandatory set is exactly what the existing write path, reconciliation,
and isolation already depend on, so it is derivable from implementation rather than speculation.
Capability negotiation is cheap at contract-design time and expensive to retrofit.

**Consequences.**
- A: adapters implement a bounded mandatory surface plus declared optional extensions; unsupported
  mandatory capability fails validation instead of silently downgrading.
- B: capability gaps would be discovered at integration time.
- C: extraction work is delayed; Qdrant stays coupled.

**Dependencies.** Gates assessment §J Phases 2–3 and platform phase P6. Mirrors MBR-02/MBR-09.

**Implementation authorization:** ☐ proposed ☑ approved ☐ deferred ☐ rejected

**Owner decision (2026-12-21).** Approved — Option A. The assessment §C.1/§C.2 contract is adopted
as the portable layer, with capability negotiation. Implementation authorized. (Matches the
recommendation.)

---

## PD-11 — Compatibility mode versus native-tuned mode

**Current state.** Neither the assessment nor the owner review mentions configuration modes other
than normal vs migration mode (assessment §E.1). No tuning-profile scheme exists.

**Options.**
- **A. Two explicit modes.** `compatibility` pins cross-provider semantics (mandatory contract only,
  conservative provider settings) so one deployment can switch backends with identical behaviour.
  `native_tuned` permits provider-specific settings for throughput/latency/recall.
- **B. Single mode** with provider defaults only.
- **C. Per-request mode selection.**

**Recommendation.** A. It makes "same deployment, different backend" a real operation instead of a
documentation claim, and it makes the tuned path opt-in rather than a surprise.

**Consequences.**
- A: two validated settings surfaces; migration between them is an explicit operator action;
  `native_tuned` settings must be re-validated whenever the backend changes.
- B: no way to express deliberate provider tuning without leaking it into compatibility.
- C: per-request switching is rejected — settings affect index build and query cost, not a request
  attribute.

**Dependencies.** Gates the tuning-profile scheme (PD-12). Extends, not replaces, the assessment
§E.1 normal/migration mode distinction.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-12 — Tuning profiles and provider-specific settings

**Current state.** No named profiles exist in any document. Provider-specific tunables are
recorded per provider (assessment §D): LanceDB `nprobes`/`search_effort`/`bypass_vector_index`,
pgvector `ef_search`/`ivfflat.probes`/`max_scan_tuples`, Redis `EF_RUNTIME`/`EPSILON`, Qdrant
rescore/oversampling. Profiles would be net-new.

**Options.**
- **A. Named workload profiles** (`balanced`, `low_latency`, `high_throughput`, `low_memory`,
  `high_recall`) mapped per provider, plus a free-form override namespace.
- **B. Raw per-provider settings only**, no named profiles.
- **C. One global tuning value applied to every provider.**

**Recommendation.** A with B as the escape hatch. Profiles communicate intent; the override
namespace prevents the profile set from becoming a ceiling. Option C is wrong: the same nominal
value ("fast") maps to different knobs and different costs per provider.

**Consequences.**
- A: profiles are deployment-scoped (workload/collection), documented per provider, and only
  meaningful inside `native_tuned`. No profile may be marked "measured" until §H.4 benchmarks run.
- B: operators re-derive mappings each time; intent is lost.
- C: false equivalence across providers.

**Dependencies.** Requires PD-11. Benchmark evidence from assessment §J Phase 14 must precede any
capacity or performance claim.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-13 — Configuration scope and runtime reconfiguration

**Current state.** `Settings` is process-scoped and read at startup (`config/settings.py`); no
reload path exists. `reconcile_interval_seconds=0` shows the existing pattern of a static startup
value.

**Options.**
- **A. Static, startup-validated configuration** — backend, mode, and profile are chosen once and
  changing them requires restart.
- **B. Reloadable configuration** with hot swap of backends.
- **C. Per-request configuration.**

**Recommendation.** A for the Python implementation slice; revisit only if the Dashboard surfaces
change how operators configure Cores (PD-3). Hot swap is the largest hidden cost: index build,
collection pinning, and open connection pools are startup-shaped state.

**Consequences.**
- A: config errors fail at startup with sanitised messages; reconfiguration is an operator action.
- B: requires a defined drain/rollback story before any provider change.
- C: rejected — the settings surface is not request-shaped.

**Dependencies.** Interacts with PD-11 (mode switching) and the Dashboard control-plane design in
`platform-evolution-plan.md` §5.2.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-14 — Python/Rust contract parity

**Current state.** Python implements the contract (this task's bounded slice). A Rust Core now exists
(`services/code-memory-rs`, Stage C in `1602a42`): it serves HTTP/JSON over Axum, not MCP, and
mirrors the domain services behind the provider-independent `VectorStoreBackend` contract
(`src/contract.rs`). Parity is behavioural rather than transport-level: `stack_info` and
`embedding_diagnostic` have no Rust equivalent, so full API parity is not claimed.
`platform-evolution-plan.md` §5.1 remains the design source for the Rust Core surface.

**Options.**
- **A. Shared behavioural contract tests** that both implementations must pass, with Python as the
  reference implementation and Rust independently deployable.
- **B. Rust mirrors the Python API surface exactly.**
- **C. Separate contracts per language.**

**Recommendation.** A. Language-level API parity is not the goal; behavioural parity is. Rust must
not require the Dashboard, and must not be forced to embed a Node runtime.

**Consequences.**
- A: one fixture set defines correctness for both cores; divergence is caught by shared tests.
- B: forces Rust into Python-shaped ergonomics.
- C: correctness claims stop being comparable.

**Dependencies.** Gates Rust implementation beyond the contract/benchmark plan (Part D). No Rust
service directory is created until PD-1 is approved for implementation.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-15 — TypeScript boundaries

**Current state.** `services/` contains only `code-memory` (Python) and `unsloth-vulkan`; no
Dashboard, no TS Core, no Node runtime in either core path.

**Options.**
- **A. No Node/TypeScript runtime in either Core.** Share grammar and query definitions plus
  conformance fixtures; keep hot paths native in Python and Rust.
- **B. A TypeScript subprocess inside each Core** for shared logic.
- **C. A TypeScript service as the integration layer.**

**Recommendation.** A. There is no demonstrated need for Node in a CPU-bound indexing/retrieval
path, and a subprocess would add a runtime dependency to both cores for unproven benefit. Shared
artefacts should be data (schemas, fixtures, grammar), not a process.

**Consequences.**
- A: shared definitions are consumed as files; any drift is caught by the shared contract fixtures.
- B: two runtime dependencies per core, plus process-management failure modes.
- C: a new service to operate, with no current consumer.

**Dependencies.** Interacts with PD-3 (Dashboard is a separate service, not a core runtime
dependency).

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-16 — Benchmark and Rust promotion criteria

**Current state.** No benchmark results exist anywhere. Assessment §H.4 is methodology only; the
scale anchor is ~1.2k chunks (1184 points, 1024 dims, Cosine) — too small for scalability claims.
`indexing_workers=1` is a configured value, not evidence that the GIL is the bottleneck.

**Options.**
- **A. Define promotion criteria now** (measurements required before any Rust Core commitment),
  then run benchmarks as part of assessment §J Phase 14.
- **B. Commit to Rust on architectural grounds and benchmark later.**
- **C. Benchmark without published criteria.**

**Recommendation.** A. The criteria must be written before results exist so the numbers decide, not
the expectation.

**Consequences.**
- A: promotion of a Rust Core requires measured throughput/latency/memory evidence on the target
  workload, recorded hardware, and a comparison against the Python core under identical settings.
- B: a large implementation lands before the case for it is demonstrated.
- C: results are read post hoc.

**Dependencies.** Requires PD-14 (parity fixtures) and assessment §H.4 execution. No results may be
claimed as measured until they are actually run.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-17 — Adapter implementation priority

**Current state.** Assessment §J already orders adapters 7–12 (pgvector, LanceDB, MongoDB, Redis,
Vespa) with mandatory core Phases 2–8 and optional 9–12; MBR-04/06/07 recommend deferral of
LanceDB, MongoDB, and Redis.

**Options.**
- **A. Extract behind the contract first, pgvector next, defer the rest** (aligns with MBR-02,
  MBR-03, MBR-04, MBR-06, MBR-07).
- **B. Build adapters in provider-popularity order.**
- **C. Build the full six-provider scope at once.**

**Recommendation.** A. This task's bounded slice is exactly the extraction step (C3): a
provider-independent contract with the existing Qdrant implementation moved behind it, behaviour
unchanged. The pgvector adapter is the next candidate because it needs no new server process.

**Consequences.**
- A: bounded surface; each added adapter is justified by a demonstrated requirement.
- B: adapters land without consumers.
- C: six adapters before any second backend is approved.

**Dependencies.** Requires PD-8 and PD-10. Confines the current slice to Qdrant only.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-18 — Multi-representation indexing adoption

**Current state.** Only one representation is indexed today: line-window source chunks
(`CHUNK_KIND="file"`, `indexing/chunker.py:15`). Symbol and block kinds exist in the schema but are
unused. No file metadata, dependency graph, or summary representations exist. Embedding is
single-profile (Unsloth, 1024 dims, ADR-001).

**Options.**
- **A. Adopt multi-representation indexing** with search-optimized text and architecture/decision
  documents embedded by default; symbol signatures and summaries embedded only when a benchmark shows
  measured benefit (no redundant embeddings without evidence).
- **B. Embed every representation by default** (maximum recall, higher cost).
- **C. Keep single-representation indexing** (status quo; no new representations).

**Recommendation.** A. Embedding is the dominant indexing cost; each representation must earn its
embedding by a measured retrieval contribution (§13 of the companion design). Deterministic
metadata/dependency representations cost nothing and need no embedding.

**Consequences.**
- A: richer retrieval; index grows but only where justified; benchmark gate prevents cost creep.
- B: higher embedding cost and storage; redundant embeddings for representations that may not help.
- C: no improvement in multi-file understanding; symbol/path lookup stays absent.

**Dependencies.** Interacts with PD-5 (semantic chunking) and ADR-001 (re-embedding on model change).
Gates the retrieval-efficiency phase.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-19 — Context Assembly Engine adoption

**Current state.** No context assembly exists. `code_search` returns raw snippets truncated at 2000
chars (`retrieval/search.py:33-35`); no dedup, overlap removal, source expansion, or budget
allocation. No global token budget exists anywhere.

**Options.**
- **A. Adopt a Context Assembly and Optimization Engine** that allocates a token budget, deduplicates,
  expands source on demand, validates coverage, and reports incomplete context explicitly.
- **B. Keep raw snippet return** (status quo).
- **C. Adopt assembly without a server-enforced budget** (best-effort).

**Recommendation.** A with a server-enforced budget (§8 of the companion design). The engine
optimizes for sufficient context, never arbitrary truncation, and reports omissions explicitly.

**Consequences.**
- A: smaller, verifiable context; explicit incomplete-context reporting; dependency-closure items kept.
- B: agents receive oversized or truncated context; token waste persists.
- C: no hard guarantee; budgets are advisory only.

**Dependencies.** Requires PD-20 (tokenizer adapters) for accurate counting. Gates the
retrieval-efficiency phase.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-20 — Tokenizer adapter policy

**Current state.** No tokenizer adapter exists. Character count is the only implicit sizing signal.
The consuming models' tokenizers are unidentified.

**Options.**
- **A. Configurable tokenizer adapters** that report exact vs estimated counting; character count is
  never treated as a token count; estimated counts are labelled in responses.
- **B. Character-count approximation only** (cheapest, least accurate).
- **C. Per-model exact tokenizers only** (most accurate, highest integration cost).

**Recommendation.** A. Exact counting where a provider supplies a tokenizer; explicit estimates
otherwise, always labelled. This keeps budgets honest without blocking on tokenizer availability.

**Consequences.**
- A: accurate budgets; honest labelling; adapter maintenance per provider.
- B: budgets drift from true token counts; silent over/under-allocation.
- C: accurate but expensive to maintain across providers.

**Dependencies.** Gates PD-19. Interacts with PD-7 (embedding providers) and §5.6 provider categories.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-21 — Cache architecture adoption

**Current state.** No caches exist. Redis is health-only (`database/redis.py:10-37`). No
search-result, assembled-context, summary, embedding, or parser-artifact cache.

**Options.**
- **A. Adopt layered caches** (search-result, assembled-context, repository-summary, embedding,
  parser/chunk-artifact), keyed by snapshot/branch/parser/embedding identity, with Redis as a
  signal/cache layer and PostgreSQL remaining the durable store.
- **B. Cache only embeddings** (cheapest repeated-work reduction).
- **C. No caches** (status quo).

**Recommendation.** A, phased: embedding cache first (largest repeated-work saving), then
search-result and assembled-context caches. Never reuse data across incompatible snapshots, branches,
parser versions, or embedding profiles.

**Consequences.**
- A: fewer repeated embeddings and retrievals; cache-invalidation complexity; Redis gains a role.
- B: partial saving; repeated retrieval work persists.
- C: every query re-embeds and re-retrieves; no repeated-work reduction.

**Dependencies.** Embedding cache is gated by ADR-001 (model change ⇒ re-embed). Interacts with PD-8
(Redis 8 Search as an independent deployment, conflict C-7).

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-22 — Hierarchical summaries policy

**Current state.** No summaries exist. No file/module/repository summary columns or generation.
No summarization tool.

**Options.**
- **A. Deterministic-first hierarchical summaries** (repository/subsystem/directory/file/symbol),
  generated asynchronously, versioned and linked to source hashes, invalidated on source change,
  never overriding source or approved decisions. LLM summaries optional and benchmark-gated.
- **B. LLM summaries for every file** (richest, most expensive).
- **C. No summaries** (status quo).

**Recommendation.** A. Deterministic metadata summaries are cheap and reproducible; LLM summaries are
justified only by a benchmark showing they improve repository-wide questions.

**Consequences.**
- A: repository-wide questions improve cheaply; candidate-selection policy needed to avoid summarizing
  every file; provenance tracked.
- B: high cost; summaries may drift from source; invalidation burden.
- C: no repository-level understanding layer.

**Dependencies.** Interacts with PD-18 (summary embeddings optional). Requires a candidate-selection
policy (UQ-R4).

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-23 — Task-aware retrieval router

**Current state.** One retrieval path (`code_search`, dense only). No intent classification, no
lexical stage, no reranking, no progressive sequence.

**Options.**
- **A. Task-aware retrieval router** with deterministic intent classification (no mandatory LLM
  call), a progressive stage sequence (exact → lexical → dense → optional rerank → dependency/source
  expansion → context optimization), and reported (not silent) stage skips.
- **B. Add lexical/rerank stages without a router** (fixed pipeline).
- **C. Keep dense-only retrieval** (status quo).

**Recommendation.** A. Intent-aware routing selects stages per task and skips stages whose
preconditions are not met, reporting skips so the agent sees why a stage did not run.

**Consequences.**
- A: better per-task retrieval; deterministic by default; LLM only for ambiguous intent or optional
  compression.
- B: more stages but no per-task selection; some stages wasted on every query.
- C: no lexical or exact-symbol path; code-to-code and NL-to-code share one path.

**Dependencies.** Requires PD-18 (representations) and the compatibility contract (PD-10). Interacts
with PD-5 (semantic chunking) and §5.5 search controls.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-24 — Memory separation taxonomy

**Current state.** Single `agent_memories` table with `memory_type ∈ {decision, preference, fact,
convention, fix}` (`memory/service.py:39`). No episodic/source-knowledge separation. No semantic
memory search. `sweep_expired` exists but is unwired.

**Options.**
- **A. Separate memory categories** (source knowledge, architecture decisions, project conventions,
  episodic agent memory, operational diagnostics) with distinct retrieval priority and lifecycle;
  approved decisions never overridden by source comments; a scheduler for `sweep_expired`.
- **B. Keep the single taxonomy** (status quo).
- **C. Add semantic memory search without category separation.**

**Recommendation.** A. Distinct categories let retrieval prioritize approved decisions over
semantically similar source comments and keep diagnostics out of ordinary retrieval.

**Consequences.**
- A: clearer priority and lifecycle; decisions protected; audit preserved; scheduler added.
- B: no priority separation; decisions can be outranked by similar source text.
- C: search improves but categories remain conflated.

**Dependencies.** Preserves the ownership lattice, composite FKs, and TTL lifecycle. Interacts with
OD-8 (PG authoritative) and OQ-1/CM-03 (caller identity, deferred).

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-25 — Provider-independent execution path migration

**Current state.** The portable `VectorStoreBackend` contract and the Qdrant adapter are implemented
(`backends/base.py`, `backends/qdrant.py`), but the live application path bypasses the contract:
`application.py`, `database/qdrant.py`, `mcp_server.py`, `retrieval/search.py`, `sync/writepath.py`, and
`sync/reconcile.py` hold and query `AsyncQdrantClient` directly. `vector-backend-compatibility-and-tuning.md`
§8.1.1 records this as "Proposed / future … not started."

**Options.**
- **A. Route the live application path through the contract** so the application layer no longer holds
  or inspects a raw provider client, behaviour unchanged. Add the one missing portable operation (a
  full-collection scan for reconciliation) and decide single client ownership.
- **B. Keep the live path on raw clients** and treat the contract as an unused parallel surface.
- **C. Migrate only the read/search path** and defer write, collection, and reconciliation.

**Recommendation.** A. The contract exists; the remaining work is bounded and behaviour-preserving. The
plan is `provider-independent-execution-path-plan.md` (Stages 0–6). Stage 0 is design only; Stages 1–6
are implementation, each gated by its own owner approval.

**Consequences.**
- A: provider-independent execution; single client owner; no behaviour change; MCP contracts unchanged.
- B: the contract stays off the live path; provider independence is not realised.
- C: partial migration leaves raw-client access in the write and reconciliation paths.

**Dependencies.** Requires PD-10 (contract) and PD-17 (extraction). Interacts with PD-6 (reconciler
supersession at Incremental Stage 1). No ADR is modified. Approving PD-25 does not implicitly approve
PD-10, PD-17, or PD-6; each retains its own Proposed status and its own Implementation authorization
field. Each implementation stage of the migration remains individually gated by the owner authorisation
recorded against PD-25.

**Implementation authorization:** ☐ proposed ☐ approved ☐ deferred ☐ rejected

---

## PD-26 — First-class REST and gRPC interfaces

**Current state.** Rust Core Stage C serves HTTP/JSON over Axum (`services/code-memory-rs/src/api.rs`,
`src/main.rs`). Axum is built with features `json`, `http1`, `tokio` — no `http2`. There is no Tonic,
no Prost, no `.proto` definition, and no OpenAPI generation dependency. Python Core exposes MCP only.

**Options.**
- **A. Both REST and gRPC first-class.** Every applicable Core capability is reachable through a REST
  JSON surface and a gRPC Protobuf surface, sharing one application contract.
- **B. REST only**, adding gRPC later if a client requires it.
- **C. gRPC only**, with REST generated by transcoding.

**Recommendation.** A. The Dashboard needs browser-friendly HTTP; typed streaming and service-to-service
contracts benefit from Protobuf. Both are first-class because different consumers need different
strengths.

**Decision.** **Approved — Option A** (owner, 2026-12-21).

**Approved content.** Every applicable Core implementation and service must support both interfaces:

- **REST:** HTTP API; JSON request and response payloads; `application/json`; an OpenAPI specification;
  browser and generic HTTP client compatibility; HTTP status codes with stable structured error
  responses; SSE where browser-friendly event streaming is appropriate.
- **gRPC:** Protocol Buffers; Tonic in Rust; versioned `.proto` definitions; unary and streaming RPC as
  appropriate; HTTP/2; strongly typed service contracts.

REST uses JSON, **not** Protobuf payloads and **not** mandatory Protobuf transcoding. gRPC uses
Protobuf messages. Both are first-class supported interfaces, not a temporary compatibility bridge.

The Dashboard backend communicates with Core implementations through these interfaces. Applicable
services expose both interfaces for their own capabilities. REST consumers must not be required to use
Rust, Tonic, or Protobuf tooling.

**Consequences.**
- Axum gains an OpenAPI generation dependency and, if streaming is served there, SSE handling.
- Tonic, Prost, `futures`, and `tokio-stream` are added to the Rust Core.
- Each capability is specified twice on the wire, against one application contract (§7.1).
- `services/code-memory-rs/Cargo.toml` changes are deferred to implementation authorization.

**Dependencies.** Requires PD-27 (shared application layer) so the two surfaces do not fork business
logic. Interacts with PD-1 (Rust Core) and PD-14 (contract parity). Gated behind P4.

**Implementation authorization:** ☐ proposed ☑ approved ☐ deferred ☐ rejected

**Owner decision (2026-12-21).** Approved — Option A. Recorded with exact wording above. This decision
authorizes the architecture only; implementation stages remain separately gated.

**Clarification (2026-12-21, revision 2).** The canonical application contracts are the source of truth.
OpenAPI describes the REST **wire** contract and Protobuf definitions describe the gRPC **wire**
contract; neither is independently authoritative for application business semantics. REST DTOs and
Protobuf messages are transport representations, not canonical domain or application models. OpenAPI may
be generated from the REST transport definitions or maintained explicitly. See
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md)
§7.1. This clarifies PD-26; it does not change its approved content or status.

---

## PD-27 — Shared application layer and transport independence

**Current state.** `services/code-memory-rs/src/api.rs` is a transport binding that constructs domain
services directly (`ProjectRegistryService::new(&state.pool)`, `RepositoryIndexer`, and similar) and
awaits them inside handlers. There is no separate application/use-case façade. Axum types are already
confined to handlers, but no shared command/query/result layer exists.

**Options.**
- **A. Explicit shared application layer.** REST and gRPC are adapters over one set of application
  use cases; domain services sit beneath; business logic lives in neither transport.
- **B. Per-transport implementations**, duplicating orchestration in REST and gRPC handlers.
- **C. Shared domain services with no intermediate layer** (current Rust Core shape).

**Recommendation.** A. Without an application layer, every additional transport duplicates validation,
authorization, cancellation, and error handling, and the surfaces drift.

**Decision.** **Approved — Option A** (owner, 2026-12-21).

**Approved content.** REST and gRPC are **two interfaces to the same application capabilities**, not
separate implementations of business logic. This is a **binding architectural invariant**. An explicit
application/use-case layer sits between transport adapters and domain services.

Requirements:

- REST handlers contain no business logic.
- gRPC handlers contain no business logic.
- Both transports invoke the same application services.
- Both transports use the same domain validation and authorization rules.
- Both transports share cancellation and error semantics.
- Both transports consume the same application event definitions.
- Transport-specific DTOs map to shared application commands, queries, and results.
- No Axum, Tonic, HTTP, or gRPC request type leaks into the domain layer.
- No duplicated business operations.

The REST and gRPC **wire representations are not required to be identical**. They must preserve the
same application semantics.

**Consequences.**
- A new application layer is introduced above the existing domain modules.
- Handlers become thin adapters; existing handler logic moves down.
- Behaviour-preserving refactor; MCP contracts unchanged.

**Dependencies.** Prerequisite for PD-26. Gates every transport stage. Interacts with PD-14 (parity is
behavioural, enforced here).

**Implementation authorization:** ☐ proposed ☑ approved ☐ deferred ☐ rejected

**Owner decision (2026-12-21).** Approved — Option A. Recorded with exact wording above.

---

## PD-28 — Reactive asynchronous application and durable events

**Current state.** Indexing executes synchronously inside the HTTP request: `repository_index`
(`services/code-memory-rs/src/api.rs:243-269`) awaits `indexer.index(...)` before responding.
`indexing_runs` (alembic `0001_baseline.py`) carries `status` plus four nullable counters
(`files_total`, `files_indexed`, `chunks_total`, `error_message`) and no lease, cancellation-request,
sequence, attempt, deadline, or trace column. No event table and no outbox exist. Redis is reachable
but check-only in Rust Core.

**Options.**
- **A. Reactive asynchronous architecture.** Tokio async runtime; Axum REST; Tonic gRPC; `futures` and
  `tokio-stream` for stream composition; Tokio channels and bounded queues for async communication;
  PostgreSQL for durable state; SSE with JSON events for browsers; gRPC Protobuf streaming for services.
- **B. Synchronous request/response only**, with clients polling.
- **C. Introduce a heavyweight reactive framework** rather than composing streams directly.

**Recommendation.** A. Durable jobs with event subscriptions let long indexing runs survive
disconnects and process restarts, while keeping the transport stack small.

**Decision.** **Approved — Option A** (owner, 2026-12-21).

**Approved content.**

| Concern | Approved direction |
| --- | --- |
| Async runtime | Tokio |
| REST server | Axum |
| gRPC server | Tonic |
| Stream composition | `futures` and `tokio-stream` |
| Async communication | Tokio channels and bounded queues |
| Durable state | PostgreSQL |
| Browser progress | SSE with JSON events |
| Service streaming | gRPC streaming with Protobuf |

No heavyweight reactive framework is introduced merely to provide streams.

**Consequences.**
- Durable job state requires schema additions under ADR-006 (lease, cancellation-request, sequence,
  attempt, deadline, trace, event history, and optionally an outbox). A migration requires separate
  implementation authorization.
- Long-running jobs outlive the request that started them; cancellation must distinguish
  subscription disconnect, request cancellation, and job cancellation.
- `services/code-memory-rs/Cargo.toml` gains `futures` and `tokio-stream` at implementation time.

**Dependencies.** Requires PD-27. Requires a durable job design before streaming can be correct.
Interacts with PD-6 (Incremental Stage 1) and ADR-006 (migrations).

**Implementation authorization:** ☐ proposed ☑ approved ☐ deferred ☐ rejected

**Owner decision (2026-12-21).** Approved — Option A. Recorded with exact wording above. The
transactional-outbox pattern is recorded as a **recommendation**, not as part of this approval.

---

## PD-29 — Frontend framework policy

**Current state.** No Dashboard exists (`services/dashboard` absent). No web surface; MCP only. An
earlier owner direction (2026-12-21, recorded without a PD entry) mandated Dioxus for the Dashboard
UI with an independent Rust backend that builds, runs, and deploys without the Rust Core and without a
mandatory Node.js runtime.

**Options.**
- **A. Framework policy per surface.** Dioxus strictly for the Dashboard (Fullstack approved for web
  deployment); Leptos approved for other web-first implementations; Dioxus for desktop and mobile where
  appropriate; no mixing Leptos and Dioxus in one Dashboard application. Framework versions verified
  from official releases and crates.io before implementation, not permanently pinned.
- **B. Dioxus everywhere**, including non-Dashboard web work.
- **C. Leptos for the Dashboard**, Dioxus for native platforms.

**Recommendation.** A. The Dashboard's requirement is a single Rust UI framework with an independent
backend; other surfaces have no such constraint and should choose on fit.

**Decision.** **Approved — Option A** (owner, 2026-12-21).

**Approved content.**

- **Dashboard.** The Dashboard UI uses **Rust Dioxus strictly**. Leptos, React, Vue, and other UI
  frameworks are not substitutes for the Dashboard. Dioxus **Fullstack** capabilities are approved for
  the Dashboard's web deployment. The Dashboard backend application layer and its public API remain
  framework-independent. Dioxus server functions may serve UI-specific interactions but must **not** be
  the only interface to Dashboard capabilities. REST JSON and gRPC Protobuf remain available as explicit
  service interfaces.
- **Other applications.** Leptos is approved for other web-first implementations. Dioxus may also be
  used for web applications where cross-platform UI reuse is valuable. Dioxus is the approved framework
  direction for desktop and mobile implementations where appropriate.
- Do not use both Leptos and Dioxus inside the same Dashboard application.
- **Version policy.** The recorded baseline is **not a permanent pin**. Before implementation, verify
  the latest stable compatible releases from official Dioxus release information and crates.io. Prefer
  the latest stable framework release; avoid alpha, beta, RC, or development releases as the production
  baseline without explicit owner approval. Record framework and CLI versions independently, and update
  architecture and dependency records together.

**Version verification (2026-12-21, crates.io).** `dioxus` max stable 0.7.10, max version
0.8.0-alpha.4. `dioxus-cli` max stable 0.7.12, max version 0.8.0-alpha.4. The recorded baseline
(Dioxus 0.7.10, CLI 0.7.12) is still current; 0.8.x is alpha-only.

**Consequences.**
- The Dashboard depends on Dioxus Fullstack for web delivery; the backend stays framework-independent.
- Non-Dashboard web work may use Leptos; desktop/mobile may use Dioxus.
- Versions must be re-verified at implementation time rather than inherited from this record.

**Dependencies.** Interacts with PD-3 (audience), PD-4 (authentication), PD-15 (TypeScript boundaries),
and the earlier Dioxus direction. Gated behind P1.

**Implementation authorization:** ☐ proposed ☑ approved ☐ deferred ☐ rejected

**Owner decision (2026-12-21).** Approved — Option A. Recorded with exact wording above. This
supersedes the earlier direction recorded without a PD entry, which remains accurate as far as it went
but is now the formal PD-29.

**Clarification (2026-12-21, revision 2).** PD-29 approves the **framework** choice; it does not define
the communication boundaries. The Dashboard has **three independent boundaries**, specified in
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md)
§10.2: (1) Dashboard UI ⇄ Dashboard server, using Dioxus Fullstack for UI-specific interactions, where
server functions are an implementation mechanism rather than the sole definition of capabilities;
(2) External clients ⇄ Dashboard, framework-independent REST/JSON and gRPC/Protobuf, consumable without
Dioxus; (3) Dashboard backend ⇄ Core services, REST/JSON and gRPC/Protobuf via service interfaces, with
no direct Core PostgreSQL or vector-collection access. Leptos may consume the Dashboard's REST/JSON as
an external web client; this does not introduce Leptos into the Dashboard application and does not
require the Dioxus UI to use REST where Dioxus Fullstack is more suitable. See §10.5 for the ten
mandatory boundary rules. This clarifies PD-29; it does not change its approved content or status.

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
| Dashboard | **New design** | P1 | **PD-3, PD-4, PD-29** | Independent service; Dioxus UI, framework-independent backend |
| Semantic chunking | **New design** | P2 | **PD-5** | ADR-001 re-embedding event |
| Incremental Stage 0 | **New design** | P3 | **PD-6 (OD-7)** | Read-only |
| Rust Core | **Existing design** | P4 | **PD-1, PD-2** | Performance path; Stage C implemented, HTTP/JSON surface live |
| Shared application layer | **New design** | P4 | **PD-27** | Prerequisite for both transports; not started |
| REST/JSON/OpenAPI surface | **Existing (partial)** | P4 | **PD-26** | Axum JSON today; no OpenAPI, no SSE |
| gRPC/Protobuf surface | **New design** | P4 | **PD-26** | No Tonic/Prost dependency today |
| Reactive durable jobs and events | **New design** | P4 | **PD-28** | Requires a schema migration under ADR-006 |
| Frontend framework policy | **Existing design** | P1 | **PD-29** | Dioxus Dashboard; Leptos elsewhere |
| Incremental Stage 1 + §7.6 reconciler | **New design** | P5 | **PD-6** | Supersedes skeleton |
| Embedding providers (Voyage) | **New design** | P6 | **PD-7** | Anthropic has no embedding API |
| Vector backends | **New design / future** | P6 | **PD-8** | MBR register |
| Vector-backend compatibility contract | **Existing design** | P6 | **PD-10** | Assessment §C.1/§C.2 |
| Compatibility vs native-tuned modes | **New design** | P6 | **PD-11** | No mode scheme exists today |
| Tuning profiles | **New design** | P6 | **PD-12** | Net-new; needs §H.4 measurements |
| Configuration scope / reload | **Existing (static)** | P6 | **PD-13** | Startup-validated today |
| Python/Rust contract parity | **New design** | P4 | **PD-14** | Shared fixtures, Python reference |
| TypeScript boundaries | **New design** | P4 | **PD-15** | No Node runtime in either Core |
| Benchmark / Rust promotion criteria | **New design** | P4 | **PD-16** | §H.4 methodology only, no results |
| Adapter priority | **New design** | P6 | **PD-17** | Extract first; pgvector next |
| Provider-independent execution path | **New design** | P6 | **PD-25** | Route live path through the contract; behaviour unchanged |
| Multi-representation indexing | **New design** | Retrieval-efficiency | **PD-18** | Embed only with measured benefit |
| Context Assembly Engine | **New design** | Retrieval-efficiency | **PD-19, PD-20** | Server-enforced token budget |
| Tokenizer adapters | **New design** | Retrieval-efficiency | **PD-20** | Exact vs estimated counting |
| Cache architecture | **New design** | Retrieval-efficiency | **PD-21** | Redis signal/cache layer |
| Hierarchical summaries | **New design** | Retrieval-efficiency | **PD-22** | Deterministic-first |
| Task-aware retrieval router | **New design** | Retrieval-efficiency | **PD-23** | No mandatory LLM call |
| Memory separation taxonomy | **New design** | Retrieval-efficiency | **PD-24** | Preserves ownership lattice |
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
| PD-1 | Approved — Option A | 2026-12-21 | Rust Core introduced alongside Python; provider-independent execution path, Qdrant-only initial provider. |
| PD-2 | *(pending)* | | |
| PD-3 | Approved — Option B | 2026-12-21 | Operator-facing audience first. |
| PD-4 | Approved — Option A | 2026-12-21 | Token/API-key auth at the gateway; identity maps to projects. |
| PD-5 | *(pending)* | | |
| PD-6 | Deferred | 2026-12-21 | Incremental Stage 0 execution and its migration deferred; PD-1 approved independently. |
| PD-7 | *(pending)* | | |
| PD-8 | Approved — Option A | 2026-12-21 | Qdrant only, behind the provider-independent contract. |
| PD-9 | *(pending)* | | |
| PD-10 | Approved — Option A | 2026-12-21 | Assessment §C.1/§C.2 contract adopted with capability negotiation. |
| PD-11 | *(pending)* | | |
| PD-12 | *(pending)* | | |
| PD-13 | *(pending)* | | |
| PD-14 | *(pending)* | | |
| PD-15 | *(pending)* | | |
| PD-16 | *(pending)* | | |
| PD-17 | *(pending)* | | |
| PD-18 | *(pending)* | | |
| PD-19 | *(pending)* | | |
| PD-20 | *(pending)* | | |
| PD-21 | *(pending)* | | |
| PD-22 | *(pending)* | | |
| PD-23 | *(pending)* | | |
| PD-24 | *(pending)* | | |
| PD-25 | *(pending)* | | |
| PD-26 | Approved — Option A | 2026-12-21 | REST (JSON/OpenAPI/SSE) and gRPC (Protobuf/Tonic/HTTP/2) are both first-class interfaces. |
| PD-27 | Approved — Option A | 2026-12-21 | Shared application layer between transport adapters and domain services; binding invariant. |
| PD-28 | Approved — Option A | 2026-12-21 | Reactive async architecture: Tokio, Axum, Tonic, futures/tokio-stream, PG durable state, SSE and gRPC streaming. |
| PD-29 | Approved — Option A | 2026-12-21 | Dioxus strictly for the Dashboard; Leptos for other web-first work; versions verified, not pinned. |

No decision in this document is approved by recording it. Implementation begins only when the
owner sets the corresponding **Implementation authorization** field to *approved*.

**Additional owner direction (2026-12-21), recorded without a PD entry.** The Dashboard UI is
mandated to be built with **Dioxus** (Rust), with an independent Rust backend that builds, runs, and
deploys without the Rust Core and without a mandatory Node.js runtime. Baseline at recording time:
Dioxus framework 0.7.10 (latest stable on crates.io), Dioxus CLI 0.7.12; 0.8.x is alpha-only and is
not the production baseline. This mandates the UI technology only; it does not alter PD-3 (audience)
or PD-4 (authentication), and PD-14/PD-15 remain Proposed.

**Implementation note (2026-12-21), no decision recorded.** Rust Core Stage C is implemented and
verified against the live stack; PD-1 and PD-14 were not re-opened by this work. The Rust Core serves
HTTP, not MCP, so the two surfaces are not interchangeable at the transport level: `stack_info` and
`embedding_diagnostic` have no Rust equivalent, and PD-14 parity remains behavioural (shared
conformance fixtures) rather than transport-level. Recorded divergences, the error-to-HTTP mapping,
the check-only Redis posture, and the non-destructive reconciliation posture are documented in
[rust-core-stage-c-notes.md](rust-core-stage-c-notes.md). Reconciliation deletes remain deferred to
Incremental Stage 1 under PD-6, so that deferral is unchanged.

---

*End of platform-evolution-owner-decisions.md*