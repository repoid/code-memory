# Code Memory — Multi-Backend Vector Storage: Owner Decision Review

**Status:** Proposed — prepared for owner decision. **No status in this document is APPROVED or
DEFERRED on the owner's behalf.**
**Date:** 2026-12-20
**Repository baseline:** `main` @ `1ddb1166227d8b1de687737c99f0e0cf15dee0b0` (verified at task
start; working tree clean; assessment pushed at that commit).
**Source document:** `docs/architecture/multi-backend-vector-storage-assessment.md`
(complete; baseline `8b2d20b`; REV-01…03 and MB-REV-01…03 passes applied).
**Revision:** 2026-12-20 — independent-review correction pass applied (F-1 … F-9;
documentation only; no decision status changed; ADR-001 not modified).
**Precision cleanup:** 2026-12-21 — verification findings applied: §6 MBR-03 index wording;
`ivfflat.probes` version now source-cited (pgvector README); UQ-3 split into UQ-3 (resource
envelope) and UQ-11 (WAL/PITR restore coupling). Documentation only; no decision status
changed; ADR-001 not modified.

---

## 1. Purpose and authorization boundary

This document prepares a formal owner-decision review of the completed multi-backend vector
storage assessment. It:

- restates the current architecture baseline from verified repository state;
- summarizes the assessment without re-arguing it;
- presents a decision register (MBR-01 … MBR-11) with recommended options, alternatives,
  rationale, implications, and risks;
- records unresolved technical questions and the recommended decision sequence.

**Authorization boundary.** This task authorized **inspection and creation of this
uncommitted document only**. Not authorized, not performed: source-code changes; changes to
existing architecture documents or ADRs; provider configuration changes; dependency changes;
Docker Compose/infrastructure changes; database connections or modifications; migrations;
re-indexing; embedding generation; vector-store modifications; provider selection; Git
commit; Git push. The assessment document itself was **not modified**.

**Direction vs implementation authorization.** Every decision in the register below
approves a **direction** only unless explicitly stated otherwise. Approving a direction
does **not** authorize implementation, infrastructure change, dependency addition, database
change, migration execution, or provider activation. Each implementation phase remains
subject to its own explicit owner authorization, mirroring the Revision 4.3 pattern where
OD-7 approval was a direction and the Stage 0 migration still required separate approval.

**Existing owner decisions — unchanged and binding:**

- Incremental indexing: **OD-1 … OD-8 APPROVED; OD-9 DEFERRED** (Revision 4.3, plan §11).
  This review neither amends nor supersedes them.
- Revision 4.3 invariants preserved throughout this review:
  - PostgreSQL is authoritative for metadata, chunk ownership, and snapshot membership
    (OD-8); vector-backend payload fields do not become membership authority.
  - Historical chunks remain preserved (OD-3); `ON DELETE RESTRICT` provenance stands.
  - No `run_id` payload field is introduced by implication of any decision below (OD-9
    deferred; any future reconsideration must remain PG-compatible).
  - The §7.6 three-condition deletion rule (id absent from expected set **and** no
    `code_chunks` row **and** payload scope matches) remains binding for every backend.
  - Stage 0 and Stage 1 boundaries are unchanged; the multi-backend workstream adds a
    selection layer, not new pipeline stages (assessment §A.6).
  - Active-snapshot-only search and provider migration semantics are not altered here.
- Redis isolation mandate (substance preserved exactly): any future Redis vector backend must
  be an **independent deployment** that neither connects to, reuses, modifies, nor
  reconfigures the existing Redis infrastructure (owner constraint, assessment §E.4). Two
  distinct things must not be conflated:
  - the repository's Compose `redis:8-alpine` service (`compose.yaml` L126–148: single
    instance, `--appendonly yes`, `--maxmemory ${REDIS_MAX_MEMORY}`, `noeviction`, volume
    `./data/redis`) used as cache/coordination — **not** a Sentinel topology [repo fact];
  - the owner's separately named "existing Redis Sentinel infrastructure," which does not
    appear anywhere in this repository (no Sentinel service in `compose.yaml`, no Sentinel
    usage in `src/`) — whether it exists outside this repository is an open owner question
    (UQ-10).
  The isolation mandate applies to both: a vector backend gets its own container, volume,
  config, and lifecycle; neither existing deployment is reused. The external infrastructure
  was not inspected, connected to, or modified by this task.

---

## 2. Current architecture baseline [repo fact]

Verified in code at baseline `1ddb116` (assessment §A, A.4, A.5 re-checked against source):

| Aspect | Current state | Evidence |
| --- | --- | --- |
| Vector backend | Qdrant (`qdrant:latest` container), 3 collections, 1024 dims, Cosine | `sync/collections.py`, `compose.yaml` |
| Embeddings | Unsloth provider, fixed 1024 dims (`REQUIRED_EMBEDDING_DIMENSIONS`, validator-locked) | `config/settings.py` L7, L66–67 |
| PostgreSQL | Authoritative metadata: 8 tables, no vector column in `code_chunks` (id, scope FKs, `content_hash`, provenance; RESTRICT FKs) | `db_models/registry.py` L144–164 |
| Write path | PG-first, non-two-phase; embed → upsert; per-record `SyncFailure` tracking; mirrored deletes with retry | `sync/writepath.py` |
| Reconciler | Skeleton only, **unwired** (`reconcile_interval_seconds=0`); `_is_orphan` deletes on absent-or-stale hash — not the §7.6 rule; replaced at Stage 1 | `sync/reconcile.py` L90–109, `config/settings.py` L40 |
| Retrieval | Qdrant payload-filtered `query_points` → PG hydration re-check | `retrieval/search.py` |
| Identity | Point id == `code_chunks.id` (UUIDv7, ADR-003) | `sync/writepath.py` L128 |
| Payload scope fields | `project_id`, `repository_id`, `branch_id` (UUID) + `commit_sha`, `scope`, `content_hash` (keyword); **no `run_id`** | `sync/collections.py`, plan §7.2 |
| Vector transfer feasibility | Existing vectors retrievable by id with `with_vector=True`; migration without re-embedding feasible | assessment §A.4(3) |
| Scale | ~1.2k chunks (1184 points) — below indexed-search thresholds for most backends | assessment §H.4 |
| Compose | code-memory, `postgres:19-alpine`, `redis:8-alpine` (AOF, `noeviction`), qdrant, unsloth GPU | `compose.yaml` |

Existing ADRs constrain the decision space and are **not modified by this review**:

- **ADR-001** (Accepted): PostgreSQL single source of truth; Qdrant vectors are derived and
  rebuildable; Redis is cache/coordination only.
- **ADR-002** (Accepted): shared collections with payload-based isolation.
- **ADR-003** (Accepted): application-generated UUIDv7 as universal id.
- **ADR-004/005** (Accepted): canonical repository identity; single-schema multi-project
  registry with row-level scoping.
- **ADR-006** (Accepted): explicit operator-run Alembic migrations; schema gate fail-closed.

---

## 3. Assessment summary (condensed)

The assessment (§§A–K) concludes that a provider-independent `VectorStoreBackend` interface
with declared capabilities can sit between existing services and provider clients while
preserving all current contracts (§B, §C, §F.1). PostgreSQL stays authoritative regardless
of `VECTOR_BACKEND` (§E.5, OD-8). Migration is a distinct operational mode with transfer-first
vector movement and exact id-set verification (§G). No provider is disqualified;
differentiators are operational model, licensing, and index-visibility semantics (§D.7).
The assessment recommends: Qdrant as default; LanceDB as the recommended second backend for
single-node profiles; pgvector as the consolidation path; Vespa as the escalation path;
MongoDB and Redis 8 as viable niche options (§D.7 summary, §L). Nine owner decisions
MB-1 … MB-9 were proposed there (§L). The fuller MBR register below is **proposed** to
replace assessment §L as the owner-decision record **if the owner accepts this document**;
no existing document is superseded automatically by this proposal, and MB-IDs remain as
cross-references.

**Critical observations from this review** (not mere repetition):

1. **Internal inconsistency in the assessment.** §D.7 recommends LanceDB as "the second
   backend," while §L/MB-8 recommends deferring all optional backends until a demonstrated
   requirement exists. This review resolves the tension in favor of deferral (§MBR-04): at
   ~1.2k chunks there is no demonstrated requirement for any second backend, and building
   adapters for hypothetical needs adds maintenance surface before value.
2. **ADR-001 and the migration design — clarified.** ADR-001 states recovery is "a
   PostgreSQL dump plus re-embedding" and "embedding model changes mean full re-embedding,
   never vector migration." Read in context, that sentence is scoped to **embedding-model
   changes**, so ADR-001 does **not literally prohibit** §G transfer-first provider
   migration when the embedding model, dimensions, and distance metric remain compatible.
   Four distinct operations must not be conflated: (1) **provider migration** — transfer of
   existing derived vectors between backends (§G); (2) **source re-indexing** — pipeline
   rerun over repository content; (3) **embedding-model migration** — full re-embedding, the
   case ADR-001's "never vector migration" rule governs; (4) **snapshot activation** — a
   PG-only pointer update that moves no vectors. Before the first provider-migration
   **implementation or execution**, ADR-001 must be formally clarified (scope its
   Consequences wording to model changes) or superseded by an ADR permitting transfer-first
   migration while preserving its derived/rebuildable-state principle (UQ-2). ADR-001 itself
   is **not modified** here, and this clarification is **not** an approval of migration
   implementation.
3. **No benchmark claims exist.** §H.4 is methodology only; no results have been executed.
   No decision below may cite measured superiority.
4. **pgvector recall posture differs from Qdrant.** pgvector defaults to exact NN; the
   current system relies on Qdrant's ANN behavior. Adopting pgvector without an explicit
   index decision changes retrieval semantics even when results look equivalent (§7, UQ-1).

---

## 4. Decision register

Statuses below are **Proposed** for owner decision. Each decision distinguishes
**direction approval** from **implementation authorization** explicitly.

### MBR-01 — Retain Qdrant as the default vector backend

- **Question:** Should Qdrant remain the default and initial production vector backend, with
  the existing deployment behavior preserved byte-for-byte under the adapter extraction?
- **Recommended option:** Retain Qdrant as default.
- **Alternatives:** Make another backend default immediately (not justified); keep Qdrant
  hardcoded with no interface (forecloses all later options at low cost today).
- **Technical rationale:** Qdrant is implemented, tested, and deployed; all current
  contracts (point id == chunk UUIDv7, payload scope fields, 1024-dim Cosine, PG-first
  write path) are Qdrant-shaped [repo fact, §A.5]. At ~1.2k chunks any candidate would
  work; the differentiators are operational, not functional. No measurement distinguishes
  Qdrant from candidates at this scale (§H.4 — no benchmarks run).
- **Operational/licensing implications:** Apache-2.0; single container already in compose;
  single node comfortably serves ~100M vectors (§D.1, §I.2). Zero migration cost.
- **Dependencies/prerequisites:** None for retention. Adapter extraction (MBR-02) must
  preserve behavior exactly (§J Phase 4).
- **Risks/rollback:** Low. Extraction regressions mitigated by existing test suite plus
  contract suite; rollback is git revert with behavior pinned by tests (§J Phase 4, §K).
- **References:** Assessment §A.4–A.5, §D.1, §I.1–I.2, §J Phase 4; ADR-001, ADR-002.
- **Authorization distinction:** Approving this fixes the default; it does not authorize the
  adapter extraction implementation itself (that is MBR-02/MBR-03 execution).
- **Cross-reference:** Assessment MB-2, MB-3 (partial).

### MBR-02 — Adopt a provider-independent backend interface

- **Question:** Should the mandatory `VectorStoreBackend` interface (§C.1: connect/health,
  ensure_collection, upsert, delete, get_by_ids with vectors, batch, search, collection_info,
  close; normalized `VectorStoreError` hierarchy) be adopted as the contract baseline between
  existing services and provider clients?
- **Recommended option:** Adopt, as specified in §C.1, with error normalization preserving
  `SyncFailure`/`DeleteSummary` semantics.
- **Alternatives:** (a) Per-provider seams without a common protocol — cheaper short-term,
  but every added provider repeats write/read/reconcile logic and drifts; (b) a richer
  interface (e.g. mandatory partial update, transactions, streaming) — rejected per MBR-09.
- **Technical rationale:** The code already isolates Qdrant behind two seams
  (`QdrantSyncService`, retrieval read path); extraction renames seams to a protocol with
  **no semantic change** (§F.2). `get_by_ids(with_vectors=True)` is required for migration
  transfer (§C.1) — this is the only capability any migration depends on beyond CRUD+search.
- **Operational/licensing implications:** None (pure application-layer abstraction); no new
  runtime dependency.
- **Dependencies/prerequisites:** None; this is the first implementation phase. Must not
  bundle pipeline, MCP, or incremental-indexing changes (§J bundling rule).
- **Risks/rollback:** Over-generalization (Medium/High per §K) — mitigated by keeping the
  mandatory contract minimal and pushing provider-specific behavior to extension protocols
  (MBR-09). Rollback: revert the seam; no data change.
- **References:** Assessment §B, §C.1, §F.1–F.2, §J Phases 2–4.
- **Authorization distinction:** Approving the interface is a **contract baseline
  approval**, not implementation authorization; Phase 2 coding requires separate approval.
- **Cross-reference:** Assessment MB-1 (interface half).

### MBR-03 — Support pgvector on the existing PostgreSQL server with logical isolation

- **Question:** Should pgvector be adopted as a supported backend, running on the existing
  Code Memory PostgreSQL **server** but in a logically isolated schema/table family with its
  own lifecycle (§D.4, §F.4)?
- **Recommended option:** Adopt as the **first alternate backend** after the interface and
  Qdrant extraction exist — direction approval only; adoption execution remains later.
- **Alternatives:** (a) Separate PostgreSQL server for vectors — stronger isolation, but
  adds a service and breaks the consolidation argument; (b) same schema as metadata tables —
  rejected (couples VACUUM/index maintenance to app tables, §F.4); (c) not supported —
  forfeits the only backend that collapses the dual-store consistency problem.
- **Technical rationale:** PG already holds all metadata and is authoritative (ADR-001,
  OD-8); vectors would share the server with a dedicated schema, leaving the OD-8 authority
  model intact. `postgres:19-alpine` satisfies pgvector 1.0.0's PG 15+ requirement, but the
  image **does not ship pgvector** — an image swap (`pgvector/pgvector` `1.0.0-pg19`) or
  extension installation plus `CREATE EXTENSION vector` privileges are required, neither
  automatic (§D.4 REV-03). 1024 dims fits pgvector's 2,000 indexed-dimension range
  (§D.4). The existing asyncpg/SQLAlchemy stack covers the PG client need (§D.4); the exact
  implementation footprint is settled at implementation time and may add optional Python
  dependency groups (`code-memory[pgvector]`, §E.1), a client library, or direct SQL
  integration — no dependencies are added by this decision.
- **Operational/licensing implications:** PostgreSQL License (permissive). Shared-server
  resource implications must be evaluated: HNSW index builds contend with app-table
  workloads, VACUUM/REINDEX load, `--shm-size` ≥ `maintenance_work_mem`, and backup/recovery
  coupling (§D.4, §F.4, §I.2). **Logically isolated pgvector schemas still share the server's
  WAL and PITR recovery timeline with metadata**; whether metadata and vector data must always
  be restored together, or whether an independently recoverable vector-storage lifecycle is
  required, is an owner decision informed by technical investigation (UQ-11). Exact-by-default
  recall differs from Qdrant's ANN posture (UQ-1). Tension with ADR-005's single-schema
  posture is limited to the vector schema family and should be recorded when the ADR set is
  next touched (not by this task).
- **Dependencies/prerequisites:** MBR-02 and MBR-01 (interface + Qdrant adapter extraction)
  before any pgvector adapter; separate schema design approval before implementation;
  benchmark evidence (§H.4) before any capacity claim. **Adoption prerequisites (all
  required before the pgvector adapter is accepted for production use):**
  - filtered vector-search behavior verified against the mandatory provider contract tests
    (§H.1) — metadata filtering is a mandatory capability (MBR-09), and pgvector's filtered
    execution path (B-tree/partial indexes; pre-filter vs post-filter terminology [unverified
    in assessment §D.4]) must pass the shared suite before production acceptance;
  - an explicit index decision covering both HNSW trade-offs (no training step; `m`,
    `ef_construction`, `ef_search`; build contention) and IVFFlat trade-offs (training data
    required; `lists` sizing; `ivfflat.probes` default -1 = sqrt(lists), a default introduced
    in pgvector 1.0 — pgvector README, Upgrade Notes → 1.0 → IVFFlat, tag v1.0.0
    (https://github.com/pgvector/pgvector/blob/v1.0.0/README.md#upgrade-notes, entry commit
    1335dcf5e5c344349b76bb06df719bba90c6b2ce), retrieved 2026-12-21) (UQ-1);
  - extension **upgrade** readiness, which installation alone does not establish: PostgreSQL
    server upgrade compatibility, pgvector extension version upgrades, the privileges
    required for `CREATE/ALTER EXTENSION ... UPDATE`, and a tested upgrade and rollback path.
- **Risks/rollback:** Index-maintenance contention (Medium/Medium, §K); recall posture
  change (UQ-1); WAL/PITR coupling with metadata (UQ-11). Rollback: switch `VECTOR_BACKEND`
  back to qdrant — old backend remains operational until cutover is verified (§G.1 steps
  11–12); the extension upgrade path must be tested with a rollback before production.
- **References:** Assessment §D.4, §F.4, §I.2, §J Phase 6; ADR-001, ADR-005.
- **Authorization distinction:** Approving pgvector support is a direction; it does not
  authorize the image swap, `CREATE EXTENSION`, schema creation, or adapter code.
- **Cross-reference:** Assessment MB-4.

### MBR-04 — Support LanceDB as an embedded/single-node backend

- **Question:** Should LanceDB be supported as an embedded, in-process single-node backend?
- **Recommended option:** **Defer** until a demonstrated single-node/local-profile
  requirement exists; do not build the adapter now.
- **Alternatives:** (a) Build now as the "second backend" (§D.7 summary) — rejected by
  this review: no current requirement at ~1.2k chunks, and it adds in-process coupling
  before value; (b) never support — acceptable if embedded profile is not on the roadmap.
- **Technical rationale:** Strongest single-node story: zero operational surface, native
  FTS with client-side RRF, prefilter default (better-aligned filtering than payload
  filtering) (§D.2). Costs are structural, not incidental: the adapter runs **in-process**
  with the MCP server (a crash takes both down, §I.4); optimistic concurrency requires
  caller retry logic (today `indexing_workers=1` but the write path is not retry-hardened
  for OCC conflicts); **no OSS backup tooling** — backup is filesystem/object-store level;
  below ~100K rows the default is brute force, so current scale needs no index at all
  (§D.2). At 1.2k chunks, a brute-force LanceDB offers no functional advantage over Qdrant
  and no measured latency advantage (§H.4 — nothing run).
- **Operational/licensing implications:** Apache-2.0 core (PyPI license field [unverified
  in assessment]); `lancedb-compat` variant exists for pre-AVX2 CPUs; Enterprise features
  separately licensed. RAM/disk usage moves into the MCP server process (§I.2).
- **Dependencies/prerequisites:** MBR-02 interface; MBR-09 capability model; contract
  suite before adoption. Requires an explicit owner decision to un-defer.
- **Risks/rollback:** Embedded write model and concurrency retries (Medium/Medium, §K);
  no OSS backup path. Rollback: remove the backend; data is a directory copy.
- **References:** Assessment §D.2, §I.2, §I.4, §J Phase 9; §D.7 summary vs §L MB-8
  inconsistency (observation 1, §3).
- **Authorization distinctions (explicit, four-way):**
  1. **Long-term technical suitability** — LanceDB is technically suitable for single-node
     profiles (§D.2); no decision below changes that assessment.
  2. **Immediate implementation priority** — recommended deferral until a demonstrated
     requirement exists; suitability does not imply priority.
  3. **Architectural compatibility approval** — MBR-02/MBR-09 approval makes LanceDB
     compatible with the contract baseline; it commits to no LanceDB adapter.
  4. **Adapter implementation authorization** — a separate future owner decision is required
     to un-defer, and implementation requires its own authorization. Deferring today
     authorizes neither, and suitability alone authorizes neither.
- **Cross-reference:** Assessment MB-8 (partial).

### MBR-05 — Keep Vespa as a specialized advanced-search option

- **Question:** Should Vespa remain a **specialized escalation option** for native hybrid
  search and multi-phase ranking, rather than a near-term supported backend?
- **Recommended option:** Keep as specialized option; defer the adapter until first-phase
  filtering plus reranking becomes a demonstrated requirement.
- **Alternatives:** (a) Build now — rejected: highest operational weight (§D.7); (b) drop
  entirely — forfeits the only native multi-phase ranking story if requirements escalate.
- **Technical rationale:** Strongest native hybrid/ranking of the six (rank profiles,
  multi-phase rerank, filtered ANN in OSS) but the heaviest: server application model,
  4 GB+ RAM floor, config-driven multinode topology, support-mediated restore, Cloud-only
  automated backups (§D.3, §I.2, §I.3). Not proportionate at ~1.2k chunks. Current
  pipelines use dense-only search with payload filters (§A.2); no hybrid requirement is
  stated anywhere in the repository.
- **Operational/licensing implications:** Apache-2.0 (OSS); commercial tiers exist.
  `pyvespa` client; 4 GB RAM dedicated on Docker desktop is the only official footprint
  statement (§D.3).
- **Dependencies/prerequisites:** A demonstrated requirement for first-phase filtering +
  reranking; capacity benchmark (§H.4) before footprint claims.
- **Risks/rollback:** Operational complexity if adopted early (High operational cost,
  Medium impact); rollback: remove service profile.
- **References:** Assessment §D.3, §I.2–I.3, §J Phase 12.
- **Authorization distinction:** Direction only; no service, config, or code change implied.
- **Cross-reference:** Assessment MB-8 (partial).

### MBR-06 — Keep MongoDB Vector Search as a supported candidate

- **Question:** Should MongoDB Vector Search remain a supported candidate backend?
- **Recommended option:** **Defer** (candidate status only; no adapter now).
- **Alternatives:** (a) Build now — rejected: two structural mismatches below; (b) drop —
  acceptable; no current requirement depends on it.
- **Technical rationale:** Viable (ANN/ENN verified against official docs 2026-12-20, 8192
  dims) but: (1) **SSPL v1** for Community since 2018-10-16 — acceptable for internal use
  under Section 13 analysis, but not OSI-approved and a stated owner decision point;
  (2) **eventually consistent index sync** weakens the "PG authoritative + immediate
  visibility" contract unless the adapter blocks on convergence — an adapter complexity
  Qdrant does not need (§D.5); (3) self-managed Vector Search requires the **Atlas CLI**
  [verified 2026-12-20], adding a deployment dependency (§D.5, §I.4); Enterprise
  availability not re-confirmed on the current overview page [secondary].
- **Operational/licensing implications:** Drivers Apache-2.0; Atlas users not licensees.
  Search Nodes recommended for production vector workloads (§D.5). Self-managed footprint
  specifics [unverified].
- **Dependencies/prerequisites:** MBR-02; a demonstrated requirement that outweighs the
  visibility-semantics cost; owner acceptance of SSPL posture.
- **Risks/rollback:** Atlas-only features assumed for self-managed (Medium/Medium, §K).
  Rollback: remove backend; `mongodump --oplog` preserves data.
- **References:** Assessment §D.5, §I.1, §I.4; SSPL Section 13 interpretation (§I.1).
- **Authorization distinction:** Direction only.
- **Cross-reference:** Assessment MB-6 (licensing acceptance), MB-8 (partial).

### MBR-07 — Keep Redis 8 as a supported candidate with mandatory deployment isolation

- **Question:** Should Redis 8 Search remain a supported candidate, **only** as an
  independent deployment that neither reuses the repository's Compose `redis:8-alpine`
  cache/coordination instance nor touches the owner's separately named Redis Sentinel
  infrastructure (terminology note below)?
- **Recommended option:** Keep as candidate with mandatory isolation; defer the adapter
  until a demonstrated requirement exists.
- **Alternatives:** (a) Reuse the existing `redis:8-alpine` instance — rejected: its
  AOF/`noeviction` cache config is unsuitable for vector workloads and the owner mandate
  requires independence (§E.4); (b) drop entirely — acceptable; no current requirement.
- **Terminology note:** the repository contains a single `redis:8-alpine` Compose service
  (cache/coordination; AOF, `noeviction`) and **no Sentinel topology** [repo fact,
  `compose.yaml` L126–148; no Sentinel usage in `src/`]. The owner's authorization wording
  refers to "existing Redis Sentinel infrastructure," which is not present in this
  repository. The isolation mandate covers **both**: a vector-backend Redis must be an
  independent deployment that neither connects to, reuses, modifies, nor reconfigures either
  existing deployment. The external infrastructure was not inspected, connected to, or
  modified (UQ-10 asks whether it exists outside this repository).
- **Technical rationale:** Lowest operational overhead for small deployments (§D.6) but
  the cost model is binding: **vectors and the HNSW graph are RAM-resident**; the graph is
  rebuilt on RDB load/replication and compressed fields retrained from source vectors —
  it is not a persisted reusable artifact (§D.6, §I.2). `FT.HYBRID` OSS availability is
  verified against the 8.4.0 GA release (§D.6). Cluster `FT.SEARCH` covers the entire
  cluster and is rejected inside MULTI/EXEC/Lua on multi-shard (§D.6) — a query-model
  constraint the adapter must document. Tri-license (RSALv2/SSPLv1/AGPLv3) verified against
  official `LICENSE.txt` [verified 2026-12-20].
- **Operational/licensing implications:** AGPLv3 obligations attach to the Redis server
  itself; internal infrastructure use does not impose disclosure on Code Memory's own code
  [interpretation — confirm with counsel before any redistribution]. Memory sizing is the
  dominant constraint (§I.2). `redis-py` already a dependency (`redis>=6.0`) [repo fact].
- **Dependencies/prerequisites:** MBR-02; own container, own `./data/<name>-redis` volume,
  own maxmemory/config, own lifecycle (§E.4); memory budget before any adoption; UQ-10
  resolved (whether the owner's Sentinel infrastructure exists outside this repository)
  before any Redis adoption.
- **Risks/rollback:** Memory pressure (Medium/Medium, §K); restart rebuild cost. Rollback:
  stop the isolated instance; production cache untouched throughout.
- **References:** Assessment §D.6, §E.4, §I.1–I.3, §J Phase 11.
- **Authorization distinction:** Direction only; no compose change implied by this review.
- **Cross-reference:** Assessment MB-6 (partial), MB-8 (partial).

### MBR-08 — Accept the proposed migration architecture (§G)

- **Question:** Is the §G migration architecture acceptable as the design baseline: explicit
  migration mode (source + target, no permanent dual-write), transfer-first vector movement
  via `get_by_ids(with_vectors=True)`, exact id-set verification (§G.1 step 5 as corrected by
  MB-REV-01), all-points migration including historical/shared chunks, no deletion during
  migration, resumable progress tracked in PG behind a separate schema approval?
- **Recommended option:** Accept as design direction.
- **Alternatives:** (a) Re-index instead of transfer at migration time — simpler but pays
  full embedding cost and violates the transfer-first principle (§G step 3); (b) permanent
  dual-write — rejected (§E.1); (c) count-based verification — rejected by §G.1 step 5
  (PG-first write path legitimately leaves chunks without vectors).
- **Technical rationale:** Transfer is feasible because point ids equal chunk UUIDs and
  Qdrant supports vector retrieval by id (§A.4). The step-5 verification model (Expected /
  Retrieved / Transferred / Missing source vectors / Unexpected source points / Preservation,
  pass = transferred == expected − exception-handled missing) is consistent with OD-8/OD-9
  and §7.6 semantics; unexpected points are enumerated, never deleted (§G.1).
- **Operational/licensing implications:** Migration progress record needs its own PG table —
  separate approval mirroring OD-7 (§G.10, §L MB-5). No MCP surface change; operator-run
  tool/CLI (§G.2).
- **Dependencies/prerequisites:** MBR-02; a target backend exists (MBR-03 first); separate
  approval for the progress-table schema; **formal ADR-001 clarification or superseding ADR
  before the first migration implementation or execution** (UQ-2) — see observation 2 (§3)
  for the four-operation distinction and the two formal paths.
- **Risks/rollback:** Interrupted transfers (Medium impact) — idempotent re-transfer by
  chunk id; re-run. Historical-chunk loss (Low/High) — mitigated by step 9 all-points
  migration. ADR-001 does not literally prohibit transfer-first provider migration when
  model/dimensions/metric match (observation 2, §3), but its Qdrant-specific Consequences
  wording needs formal clarification or supersession before the first migration
  implementation or execution (UQ-2); that clarification is not an approval of migration
  implementation.
- **References:** Assessment §E.1, §G.1–G.3, §K; plan §7.4–7.6; ADR-001.
- **Authorization distinction:** Design-direction approval; migration **execution** (first
  real transfer) requires its own owner authorization, mirroring OD-7.
- **Cross-reference:** Assessment MB-5.

### MBR-09 — Accept the capability model and optional provider-specific operations

- **Question:** Is the §C.2 capability model acceptable: mandatory dense search, metadata
  filtering, CRUD, batch interface; **optional** partial update, sparse vectors, hybrid
  search, FTS, quantization, advanced ranking, distributed search, replication; extension
  protocols (`HybridSearchBackend`, `SparseVectorBackend`, `PartialUpdateBackend`) extend
  but never replace the mandatory contract; unsupported operations raise `CapabilityError`
  with no silent downgrade?
- **Recommended option:** Accept as specified.
- **Alternatives:** (a) Mandatory partial update — rejected: sync semantics require only
  idempotent upsert (§C.2, MB-REV-02); forcing it would disqualify or over-constrain
  providers. (b) Capability probing at runtime instead of declaration — rejected:
  declared capabilities keep the startup report deterministic (§E.3).
- **Technical rationale:** Matches the MB-REV-02 correction: `update()` is optional with
  `PartialUpdateBackend`, `CapabilityError` on unsupported, never a claimed support (§C.1,
  §C.2). Mandatory set is exactly what the write path, reconciliation, and §7.6 deletion
  rule need — nothing more.
- **Operational/licensing implications:** None directly; the capability report in startup
  logs aids operations (§E.3).
- **Dependencies/prerequisites:** MBR-02.
- **Risks/rollback:** Premature capability taxonomy (Medium impact, §J Phase 3) —
  mitigated by "extend, not replace"; rollback by protocol extension.
- **References:** Assessment §C.2, §E.3, §H.1–H.2, §J Phase 3.
- **Authorization distinction:** Contract-baseline direction; no code implied.
- **Cross-reference:** Assessment MB-1 (capability-model half).

### MBR-10 — Accept the test and benchmark strategy (§H)

- **Question:** Is the §H strategy acceptable: one parameterized shared contract suite
  (mandatory capabilities only; partial update tested per-provider in §H.2), isolated
  compose test environments with separate data volumes, Redis test isolation, destructive
  tests only on test volumes, and §H.4 benchmarks (identical workloads, no universal-winner
  claim, no results claimed until executed)?
- **Recommended option:** Accept.
- **Alternatives:** (a) Per-backend bespoke test suites — rejected: drifts and hides
  cross-backend contract gaps; (b) benchmark before contract suite — rejected: an adapter
  is only as trustworthy as its contract suite (§J ordering rationale).
- **Technical rationale:** Contract suite gates adoption (§K mitigation). §H.4 correctly
  notes ~1.2k chunks is too small for scalability conclusions (1184 points, [repo fact]);
  generated corpora at 100k/1M/10M are the only basis for capacity claims.
- **Operational/licensing implications:** Test infra uses compose profiles; production data
  never mutated (§H.3).
- **Dependencies/prerequisites:** MBR-02/MBR-09 for the mandatory suite; hardware
  recording per run.
- **Risks/rollback:** Flaky cross-backend tests — isolate per provider (§J Phase 7).
- **References:** Assessment §H.1–H.4, §J Phases 7, 13–14.
- **Authorization distinction:** Methodology approval; test execution/CI wiring later.
- **Cross-reference:** Assessment MB-7.

### MBR-11 — Approve the implementation roadmap for detailed planning

- **Question:** Should the §J roadmap (15 phases; mandatory core Phases 2–8: interface,
  capability model, Qdrant adapter extraction, factory/config, pgvector adapter, shared
  contract tests, migration tooling; optional Phases 9–12 per provider; benchmarking Phase
  14 before any capacity claim) be approved **for detailed planning** — not for immediate
  execution?
- **Recommended option:** Approve for detailed planning, with the ordering corrections
  noted in this review: keep the assessment's reordering (contract tests and migration
  tooling earlier than adapter count grows), and defer optional adapters (MBR-04…07) until
  un-deferred by decision.
- **Alternatives:** (a) Approve for execution now — premature: no implementation
  authorization has been given; (b) reject the roadmap — would still leave the decisions
  above unimplementable.
- **Technical rationale:** Phase ordering is risk-driven: extraction pinned by tests
  (Phase 4), pgvector first as lowest-infrastructure-risk alternate (Phase 6), migration
  tooling before optional adapters (Phase 8). Bundling rule keeps pipeline/MCP/stage work
  out of these phases (§J).
- **Operational/licensing implications:** None until phases execute.
- **Dependencies/prerequisites:** All decisions above; per-phase implementation
  authorizations remain separate.
- **Risks/rollback:** Scope creep into incremental-indexing stages (Low/Medium, §K) —
  bundling rule + separate approvals.
- **References:** Assessment §J, §K.
- **Authorization distinction:** Planning approval only; each phase's implementation needs
  its own authorization.
- **Cross-reference:** Assessment §L (proposed to be superseded as the owner-decision record
  if the owner accepts this document).

---

## 5. Recommended decision sequence and dependencies

```
MBR-01 (Qdrant default)  ─┐
MBR-02 (interface)        ├─→ foundation; decide together, no ordering dependency
MBR-09 (capability model) ┘
        │
        ▼
MBR-10 (test/benchmark strategy) ──→ gates every adapter's adoption
        │
        ▼
MBR-03 (pgvector) ──→ first alternate backend; needs MBR-02 + UQ-3 + UQ-11 resolved
        │
        ▼
MBR-08 (migration architecture) ──→ design direction now; execution later behind
                                    its own approval; needs UQ-2 (ADR-001 wording) resolved
                                    before first real migration
        │
        ▼
MBR-11 (roadmap for detailed planning) ──→ last; synthesizes all above

MBR-04 (LanceDB), MBR-05 (Vespa), MBR-06 (MongoDB), MBR-07 (Redis)
    ──→ independent; recommend defer-until-required; un-deferring is a separate future
        owner decision each. No dependency on the above except MBR-02 for any future adapter.
```

Rationale for the sequence: the interface and capability model are the only decisions that
shape **all** later work; the test strategy is the adoption gate; pgvector is the only
alternate with a plausible near-term requirement (consolidation); migration design can be
approved as a direction but its execution waits on the ADR-001 clarification (UQ-2) and a
target backend.

**Grouping note:** the groupings above indicate **related topics with no ordering
dependency** — not a bundled vote. Every MBR decision is independently approvable,
rejectable, or deferrable; deciding one row does not bind any other row.

---

## 6. Risks and consequences of approving or rejecting each major direction

| Direction | If approved | If rejected |
| --- | --- | --- |
| MBR-01 Qdrant default | Zero migration cost; extraction regression risk contained by Phase 4 tests. | Forces an immediate backend choice with no measurement basis; higher short-term churn. |
| MBR-02 interface | All future options open at bounded cost; over-generalization risk mitigated by minimal contract. | Each provider becomes a bespoke integration; later options get progressively more expensive. |
| MBR-03 pgvector | Consolidation path exists; shared-server contention must be benchmarked (UQ-3); WAL/PITR restore-coupling policy (UQ-11); recall posture change needs an explicit index decision covering HNSW and IVFFlat (UQ-1). | Dual-store consistency problem (PG-first write path) persists permanently; every provider decision stays a second-service decision. |
| MBR-04 LanceDB (defer) | No in-process coupling added now; un-defer remains cheap after MBR-02 exists. | (If instead approved-for-build now) embedded crash coupling and no-OSS-backup accepted before any demonstrated need. |
| MBR-05 Vespa (specialized) | Escalation path preserved at zero current cost. | Losing native multi-phase ranking option if requirements escalate later (recoverable: re-open decision). |
| MBR-06 MongoDB (defer) | SSPL, visibility-semantics, and Atlas CLI questions stay unresolved until needed. | (If approved-for-build now) eventual-consistency adapter complexity accepted without requirement. |
| MBR-07 Redis (defer, isolated) | RAM-residency and tri-license questions deferred; isolation mandate stands either way. | (If approved-for-build now) memory-budget question accepted without requirement; isolation still mandatory. |
| MBR-08 migration design | Transfer-first migration becomes the baseline; execution still gated (OD-7 pattern). | Re-index-everything becomes the only migration path; embedding cost paid on every provider change. |
| MBR-09 capability model | Providers judged on declared capabilities; `CapabilityError` keeps failures explicit. | Silent-downgrade bugs become possible; per-provider special-casing returns. |
| MBR-10 test strategy | Adoptions gated by one contract suite; benchmarks gate capacity claims. | Adoptions proceed on anecdote; cross-backend drift undetected. |
| MBR-11 roadmap | Planning proceeds; implementation stays gated per phase. | Decisions without an implementation path; re-planning later anyway. |

---

## 7. Unresolved technical questions

- **UQ-1 — pgvector recall posture and index choice.** Qdrant search today is ANN
  (HNSW-backed). pgvector defaults to exact NN. If pgvector is adopted, the index decision
  must cover both options explicitly:
  - **HNSW** — no training step; parameters `m`, `ef_construction`, `ef_search`; index-build
    contention with app tables; `--shm-size` ≥ `maintenance_work_mem` (§D.4).
  - **IVFFlat** — requires representative training data; `lists` sizing (≈ rows/1000 for
    ≤1M rows, sqrt(rows) otherwise); `ivfflat.probes` default -1 = sqrt(lists), a default
    introduced in pgvector 1.0 (pgvector README, Upgrade Notes → 1.0 → IVFFlat, tag v1.0.0:
    https://github.com/pgvector/pgvector/blob/v1.0.0/README.md#upgrade-notes, entry commit
    1335dcf5e5c344349b76bb06df719bba90c6b2ce; retrieved 2026-12-21; prior default was
    1 probe).
  Filtered vector search is an **adoption prerequisite**: the pgvector adapter must pass the
  mandatory contract tests (§H.1, MBR-09) on filtered queries before production acceptance.
  No performance or superiority claim may be made without executed benchmarks (§H.4).
  The choice is an owner-visible engineering decision at MBR-03 implementation time.
- **UQ-2 — ADR-001 clarification or supersession.** ADR-001's "never vector migration"
  sentence is scoped to embedding-model changes, so it does not literally prohibit §G
  transfer-first provider migration when model/dimensions/metric are compatible (observation
  2, §3). Its Consequences wording is nonetheless Qdrant-specific and scoped ambiguously.
  Before the first provider-migration implementation or execution the owner must choose a
  formal path: (a) amend ADR-001's Consequences to scope the rule to model changes and
  generalize "Qdrant" to "the selected vector backend," or (b) adopt a superseding ADR
  permitting transfer-first migration while preserving ADR-001's derived/rebuildable-state
  principle. This clarification is **not** an approval of migration implementation. ADR-001
  itself is **not modified** here.
- **UQ-3 — pgvector shared-server resource envelope.** HNSW build contention,
  `--shm-size`, VACUUM/REINDEX load, and backup coupling on the authoritative PG server
  (§D.4, §F.4) have no measurements yet; §H.4 benchmarks must precede adoption execution.
  The WAL/PITR restore-coupling policy is tracked separately as **UQ-11** and is answerable
  independently of this question.
- **UQ-4 — pgvector isolation topology.** Dedicated schema vs dedicated database on the
  same server (§F.4 allows either); interaction with ADR-005's single-schema posture must be
  recorded when ADRs are next touched.
- **UQ-5 — LanceDB metric fallback.** Indexed LanceDB search silently falls back to brute
  force when the index metric mismatches (§D.2); the future adapter must verify the index
  metric explicitly. Applies only if MBR-04 is un-deferred.
- **UQ-6 — MongoDB index-convergence blocking.** Whether the adapter blocks writes on index
  convergence or accepts eventual visibility (§D.5) is an adapter-design decision for an
  eventual MBR-06 un-deferral.
- **UQ-7 — Redis memory budget.** No corpus-size memory model exists for the RAM-resident
  graph (§D.6, §I.2); required before any MBR-07 un-deferral.
- **UQ-8 — Migration progress record schema.** §G.10 needs a PG progress table; schema
  design requires its own approval mirroring OD-7 (assessment MB-5).
- **UQ-9 — OD-9 confirmation.** Whether OD-9 (no `run_id` payload) remains deferred under
  the multi-backend architecture: this review recommends **keeping it deferred** — no
  decision below introduces `run_id` by implication — but the confirmation belongs to the
  owner. (Assessment MB-9.)
- **UQ-10 — Redis Sentinel infrastructure location.** The owner's authorization wording
  names "existing Redis Sentinel infrastructure," but no Sentinel topology exists in this
  repository (single `redis:8-alpine` Compose service; no Sentinel usage in `src/`). Whether
  that infrastructure exists outside this repository — and where — is an owner question. The
  isolation mandate applies to it either way; it was not inspected, connected to, or
  modified.
- **UQ-11 — pgvector WAL/PITR restore coupling.** Logically isolated pgvector schemas still
  share the server's **WAL and PITR recovery timeline** with metadata: whether metadata and
  vector data must always be restored together, or whether an independently recoverable
  vector-storage lifecycle is required, is an owner decision informed by technical
  investigation. Answerable independently of UQ-3 (resource envelope).

---

## 8. Owner approval section

**All statuses below are PROPOSED. Nothing is marked APPROVED or DEFERRED on the owner's
behalf.** The owner records decisions by annotating each row (or by written instruction),
with the direction/implementation distinction stated per row.

| ID | Decision | Proposed recommendation | Owner decision (to record) | Implementation authorization (separate) |
| --- | --- | --- | --- | --- |
| MBR-01 | Retain Qdrant as default backend | Retain | ______ | Not implied |
| MBR-02 | Adopt provider-independent interface (§C.1) | Adopt | ______ | Phase 2 execution separate |
| MBR-03 | pgvector on existing PG server, logical isolation | Adopt as first alternate | ______ | Image swap / extension / adapter separate |
| MBR-04 | LanceDB embedded backend | Defer until demonstrated requirement | ______ | Un-defer is a future owner decision |
| MBR-05 | Vespa specialized option | Keep specialized; defer adapter | ______ | Re-open when ranking requirement arises |
| MBR-06 | MongoDB Vector Search candidate | Defer (candidate only) | ______ | Un-defer is a future owner decision |
| MBR-07 | Redis 8 candidate, isolated deployment | Defer; isolation mandate stands | ______ | Un-defer + compose profile separate |
| MBR-08 | Migration architecture (§G) | Accept as design direction | ______ | Execution gated (OD-7 pattern); progress table separate (UQ-8) |
| MBR-09 | Capability model + optional operations | Accept as specified | ______ | Phase 3 execution separate |
| MBR-10 | Test and benchmark strategy (§H) | Accept | ______ | Test execution/CI wiring separate |
| MBR-11 | Roadmap approved for detailed planning | Approve for planning | ______ | Per-phase authorizations remain separate |

**Preserved decisions (recorded, not re-decided here):** OD-1 … OD-8 APPROVED; OD-9 DEFERRED
(Revision 4.3). UQ-9 asks the owner to confirm OD-9 stays deferred under the multi-backend
architecture.

---

*This document modifies no existing file. The assessment document, Revision 4.3 plan, and
ADRs are unchanged. No source code, dependency, compose, database, or vector-store change
was made. Nothing here is committed or pushed without separate owner authorization.*