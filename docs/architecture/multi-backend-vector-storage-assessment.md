# Code Memory — Multi-Backend Vector Storage Assessment

**Status:** Proposed assessment — **not** an approved architecture decision record.
**Owner authorization (2026-12-20):** the assessment scope and this documentation artifact
are authorized. Confirmed scope: (1) all six candidates included (Qdrant, LanceDB, Vespa,
PostgreSQL/pgvector, MongoDB Vector Search, Redis 8 Search); (2) pgvector evaluated on the
existing Code Memory PostgreSQL server with logical isolation between vector-storage
responsibilities and existing metadata/application responsibilities; (3) any Redis
deployment is independent of the existing Redis Sentinel infrastructure — do not connect
to, modify, reuse, or reconfigure it; (4) no implementation, dependency changes,
migrations, infrastructure changes, database modifications, vector-store modifications,
re-indexing, Git commit, or Git push are authorized. This authorization does **not**
approve any proposed multi-backend architecture, provider selection, migration strategy,
implementation phase, or new owner decision; those remain subject to subsequent review
and explicit owner approval.
**Date:** 2026-12-20
**Repository baseline:** `main` @ `8b2d20b7b712ec93f57c42033e7d9c0d776be94a`
(verified at task start; working tree clean; incremental-indexing plan at Revision 4.3).
**Scope:** Architecture assessment and implementation planning only. No implementation
authorization is granted by this document.

This document evaluates a provider-independent vector-storage architecture for Code Memory
supporting six candidate backends (Qdrant, LanceDB, Vespa, PostgreSQL/pgvector, MongoDB
Vector Search, Redis 8 Search) while preserving the existing Python application, indexing
pipeline, synchronization semantics, PostgreSQL metadata ownership, MCP interface, and the
approved incremental-indexing decisions (OD-1…OD-8 APPROVED, OD-9 DEFERRED).

Evidence classes used throughout: **[repo fact]** verified in this repository;
**[vendor fact]** from official documentation consulted 2026-12-20; **[recommendation]**
technical judgment of this assessment; **[assumption]** explicitly stated; **[unverified]**
cannot be confirmed without a prohibited runtime operation or further evidence.

A 2026-12-20 review-correction pass applied REV-01 (primary-source re-verification of the
Redis licensing, Redis 8.4 `FT.HYBRID` OSS-availability, and MongoDB Vector Search
availability claim clusters), REV-02 (existing-reconciler accuracy note, §A.2), and REV-03
(pgvector operational prerequisites, §D.4). Corrected claims are marked
**[verified 2026-12-20]** when confirmed directly against a current official source, and
**[secondary]** when only a Wayback capture or search snippet was available (the official
page returned HTTP 403 or similar). Search snippets and Wayback captures are not treated as
equivalent to current official documentation.

A subsequent 2026-12-20 pass applied MB-REV-01 (migration verification criteria, §G.1
step 5), MB-REV-02 (partial update as an optional capability, §C.1/C.2 and §H.1/H.2), and
MB-REV-03 (Redis version consistency between §D.6 and the §D.7 matrix).

**Commit/push authorization history:** the original assessment authorization above did not
authorize Git commit or Git push of this artifact, and that restriction stands as issued.
A subsequent, separate owner authorization (2026-12-20) explicitly permitted the
documentation-only MB-REV-01 through MB-REV-03 correction pass to be committed and pushed
(commit `ddc8672`, pushed to `origin/main`). That permission covered documentation
corrections only: it did not approve provider selection, architecture implementation,
migrations, infrastructure changes, database changes, or any other work, and every other
restriction of the original authorization remains in force. This clarification is itself
documentation-only and is not committed or pushed without separate owner approval.

---

## A. Actual current-state assessment [repo fact]

### A.1 Git state

- HEAD `8b2d20b7b712ec93f57c42033e7d9c0d776be94a` == `origin/main`; working tree clean.
- Authoritative plan: `docs/architecture/incremental-indexing-plan.md`, Revision 4.3
  (final owner decisions recorded: OD-1–OD-8 APPROVED, OD-9 DEFERRED).

### A.2 Implemented components (verified in code)

| Component | Status | Evidence |
| --- | --- | --- |
| FastMCP server, 10 tools | Implemented | `src/code_memory/mcp_server.py` |
| PostgreSQL metadata store (8 tables, SQLAlchemy 2.x async, Alembic `0001_baseline`) | Implemented | `db_models/registry.py`, `alembic/versions/0001_baseline.py` |
| Schema compatibility gate (pinned `0001_baseline`, fail-closed) | Implemented | `database/schema.py`, `application.py` |
| Project/repository/branch registry services | Implemented | `registry/*.py` |
| Indexing pipeline (discovery → chunking → embed → persist → sync) | Implemented | `indexing/*.py`, `repository_indexer.py` |
| PG-first write path into Qdrant (embed → upsert, failure marking, retry, mirrored delete) | Implemented | `sync/writepath.py` (`QdrantSyncService`) |
| Qdrant collection bootstrap (3 collections, 1024 dims, Cosine, payload indexes) | Implemented | `sync/collections.py` |
| Qdrant reconciler (Scope A/B logic) | **Partial** — implemented but unwired in production (`reconcile_interval_seconds=0`) | `sync/reconcile.py`, `config/settings.py` |
| Retrieval (Qdrant `query_points` with payload filters → PG hydration re-check) | Implemented | `retrieval/search.py` |
| Agent-memory and documentation pipelines on the same sync service | Implemented | `memory/service.py`, `documentation/*.py` |
| Unsloth embedding provider (OpenAI-compatible, fixed 1024 dims, 300 s timeout) | Implemented | `embeddings/unsloth.py`, `config/settings.py` |
| Docker Compose stack (code-memory, postgres:19-alpine, redis:8-alpine, qdrant:latest, unsloth GPU) | Implemented | `compose.yaml` |

**Reconciler accuracy note (REV-02).** The existing `sync/reconcile.py` skeleton is **not
equivalent** to the approved Revision 4.3 §7.6 contract [repo fact]:

1. `_is_orphan` (`sync/reconcile.py` L91–95) classifies a point as orphaned when its id is
   **absent from the source record set or** its payload `content_hash` is missing or
   stale — so a stale-hash point is **deleted**, not merely reported.
2. `_scroll_points` (L97–109) traverses the **full collection** with no payload scope
   pre-filter; scope isolation depends entirely on the caller-supplied source set.

The §7.6 rule instead requires **all three** conditions — id absent from the reconciled
scope's expected set, **no** `code_chunks` row, and payload scope matching — plus
PG-authoritative resolution of unexpected ids before any deletion (§7.4–§7.5). The
skeleton is unwired in production (`reconcile_interval_seconds=0`; no references in
`application.py` or `mcp_server.py`), so there is no runtime behavior gap today. The
provider-independent Scope A/B reconciliation contract (§B module table, `sync/reconcile.py`
row; §F.1 "Reconciliation" row) replaces this skeleton at Stage 1 with §7.6 semantics
unchanged. Existing implementation behavior and the required future contract must not be
conflated.

### A.3 Planned but not implemented (design only)

- Incremental-indexing Stages 0–4 (active-snapshot pointer `active_run_id`, snapshot
  membership tables, embedding reliability, Git-ancestry incremental, historical search) —
  Revision 4.3 design; **no Stage 0 migration executed, no `active_run_id` column exists**.
- Failed-sync activation (§3.7), durable reconciliation record (§7.7), Stage 1 Scope A/B
  reconciliation wiring.
- Provider abstraction, `VECTOR_BACKEND` configuration, migration tooling, contract tests —
  this assessment proposes them.

### A.4 Critical embedding-storage facts [repo fact]

1. **PostgreSQL does not store embedding vectors.** `code_chunks`
   (`db_models/registry.py` L144–164) has no vector column; PG holds metadata, content,
   hashes, and provenance only.
2. **Vectors live only in Qdrant**, written by `sync/writepath.py` L126–141 with payload
   `id`, `embedding_model`, `embedding_dimensions` plus caller scope fields.
3. **Existing vectors are retrievable by point id** without re-embedding: point ids equal
   `code_chunks.id` (UUIDv7), and the qdrant client supports scroll/retrieve with vectors
   (`with_vector=True`). **Transfer without re-embedding is therefore feasible** for a
   provider migration from Qdrant.
4. Re-embedding is genuinely necessary only when: the embedding model or dimensions change
   (`REQUIRED_EMBEDDING_DIMENSIONS = 1024`, validator-locked in `config/settings.py`),
   vectors are missing/corrupt in the source, or content changed (new chunks).
5. Compatibility verification hooks already exist: payload carries `embedding_model` and
   `embedding_dimensions`; collection config pins size=1024 and Cosine
   (`sync/collections.py` L18–19, L66–73).

### A.5 Qdrant-specific boundaries that must remain unchanged when extracting an adapter

- Point id == `code_chunks.id` UUID string (`writepath.py` L128).
- Payload scope fields and payload indexes: `project_id`, `repository_id`, `branch_id`
  (UUID) and `commit_sha`, `scope`, `content_hash` (keyword) (`collections.py` L21–23).
- 1024 dimensions, Cosine distance, collection validation on mismatch
  (`CollectionConfigError`).
- PG-first ordering: PG row committed before vector upsert; failures are non-fatal and
  tracked for retry; deletes mirror PG and are retried (`writepath.py`).
- Search: payload-filtered `query_points`, `with_payload=False`, PG hydration re-check
  (`retrieval/search.py` L160–193).
- MCP tool definitions unchanged; per-call client construction retained
  (`mcp_server.py` L194, L314).

### A.6 Contradictions or gaps identified

- None found between this assessment's scope and Revision 4.3. The multi-backend workstream
  is independent of the Stage 0–4 staging: it adds a selection layer, not new pipeline
  stages. One dependency to note: **Stage 0's `active_run_id` activation contract is
  provider-independent by design** (PG-only), so backend selection does not interact with
  snapshot activation. [repo fact + recommendation]

---

## B. Proposed architecture [recommendation]

A single mandatory `VectorStoreBackend` interface sits between the existing services and
provider clients. One backend is selected by configuration in normal operation; PostgreSQL
metadata ownership is untouched. A separate, explicit migration mode may initialize a source
and a target backend.

```mermaid
graph TB
    subgraph App["Code Memory (unchanged contracts)"]
        MCP["FastMCP tools"]
        IDX["Indexing pipeline"]
        RET["Retrieval"]
        SYNCSVC["Sync service (provider-neutral boundary)"]
    end

    subgraph Select["Backend selection layer (new)"]
        FAC["Backend factory (VECTOR_BACKEND)"]
        PROTO["VectorStoreBackend protocol (mandatory interface)"]
        CAP["Capability model + CapabilityError"]
    end

    subgraph Providers["Vector backends (one active in normal mode)"]
        QD["Qdrant adapter (extracted, behavior preserved)"]
        PGV["pgvector adapter"]
        LDB["LanceDB adapter"]
        MDB["MongoDB adapter"]
        VSP["Vespa adapter"]
        RDS["Redis 8 adapter"]
    end

    PG[("PostgreSQL — authoritative metadata, ownership, chunks")]
    MIG["Migration mode (explicit source+target, no dual-write)"]

    MCP --> RET
    MCP --> SYNCSVC
    IDX --> SYNCSVC
    SYNCSVC --> PROTO
    RET --> PROTO
    FAC --> PROTO
    PROTO --> CAP
    PROTO --> QD
    PROTO --> PGV
    PROTO --> LDB
    PROTO --> MDB
    PROTO --> VSP
    PROTO --> RDS
    MIG -.-> FAC
    IDX --> PG
    RET --> PG
    SYNCSVC --> PG
```

Principles:

1. **PostgreSQL remains authoritative** for chunk ownership, snapshot membership, and run
   state — independent of `VECTOR_BACKEND` (OD-8 binding).
2. **One pipeline, one interface.** No per-provider indexing or synchronization pipeline;
   adapters implement the same contract.
3. **Capabilities are declared, not assumed.** Unsupported operations raise
   `CapabilityError` explicitly; no silent downgrade.
4. **Provider-specific extensions** hang off the common contract via optional extension
   protocols, so the mandatory contract stays stable.
5. **Migration is a distinct operational mode**, not permanent dual-write.

Modules likely to change (identified, not modified by this task):

| Module | Change |
| --- | --- |
| `config/settings.py` | Add `VECTOR_BACKEND` + per-provider settings; keep existing Qdrant settings as defaults |
| `application.py` | Factory wiring; startup capability report |
| `database/qdrant.py` | Becomes `backends/qdrant.py` adapter (connection/lifecycle part) |
| `sync/collections.py` | Backend-neutral `ensure_collection` via interface |
| `sync/writepath.py` | `QdrantSyncService` → provider-neutral sync service over the interface; Qdrant behavior preserved |
| `sync/reconcile.py` | Provider-neutral reconciliation using interface read paths (Scope A/B semantics unchanged) |
| `retrieval/search.py` | Query through interface; PG hydration unchanged |
| `mcp_server.py` | Client construction via factory; tool definitions unchanged |
| `health/checks.py` | Backend health check via interface |
| New: `backends/base.py`, `backends/factory.py`, `backends/{qdrant,pgvector,lancedb,mongodb,vespa,redis}.py` | Interface, factory, adapters |
| `compose.yaml` | Profiles per optional backend (separate data dirs; Redis isolation) |

---

## C. Common interface and capability model [recommendation]

### C.1 Mandatory interface (`VectorStoreBackend`, async)

| Operation | Contract |
| --- | --- |
| `connect()` / `initialize()` | Establish client; idempotent |
| `health()` | Reachability + configured index/collection status; never creates |
| `ensure_collection(name, vector_config)` | Create or validate (size, distance); mismatch → explicit error (mirrors `CollectionConfigError`) |
| `upsert(collection, records)` | Idempotent by id; batch accepted |
| `delete(collection, ids)` | Mirrors PG delete; idempotent |
| `get_by_ids(collection, ids, with_vectors=True)` | Retrieve by id incl. vector values — **required for migration transfer** |
| `batch(collection, ops)` | Batched upsert/delete where supported |
| `search(collection, vector, filters, limit, ...)` | Dense ANN with metadata filtering |
| `collection_info(collection)` | Name, dimensions, distance, point/row count, index status |
| `close()` | Resource cleanup; idempotent |

Error normalization: all provider exceptions map to `VectorStoreError` subclasses
(`BackendUnavailable`, `CollectionConfigError`, `CapabilityError`, `SyncError`) carrying
collection, record ids, and stage — preserving `SyncFailure`/`DeleteSummary` semantics.

### C.2 Capability model

| Capability | Class | Notes |
| --- | --- | --- |
| Dense vector search | **Mandatory** | All six providers |
| Metadata filtering | **Mandatory** | Scope isolation depends on it (OD-8) |
| CRUD (upsert/delete/get-by-id) | **Mandatory** | Write path and reconciliation depend on it |
| Partial update (`update(collection, id, vector/payload)`) | Optional | Sync semantics require only idempotent `upsert` (`sync/writepath.py`); exposed via an extension interface where the provider supports it; unsupported → `CapabilityError`, never a silent downgrade or a claimed support |
| Batch operations | **Mandatory interface**; batched *performance* optional | Correctness via per-record fallback |
| Sparse vectors | Optional | Provider-specific (Qdrant sparse, Redis sparse?) |
| Hybrid search | Optional | Qdrant query API, Vespa, Redis FT.HYBRID, MongoDB $rankFusion |
| Full-text search | Optional | Not used by current pipelines |
| Quantization | Optional | Qdrant, Redis |
| Advanced ranking | Optional | Vespa rank profiles |
| Distributed search | Optional | Qdrant cluster, Vespa, Redis cluster query policies |
| Replication/HA | Optional | Provider-specific mechanisms |

Rules: `capabilities()` reports per-backend support; unsupported operations raise
`CapabilityError` naming the operation and backend — never a silent fallback or a fake
success. Mandatory synchronization semantics rely on idempotent `upsert` and `delete`
alone; partial update is never required for correctness. Extension interfaces (e.g.
`HybridSearchBackend`, `SparseVectorBackend`, `PartialUpdateBackend`) extend, never
replace, the mandatory contract.

---

## D. Detailed six-provider comparison [vendor fact unless marked]

All facts below were gathered from official documentation, repositories, or package
registries on 2026-12-20. Anything not confirmed by an official source is marked
[unverified]. Version numbers are as observed on that date.

### D.1 Qdrant (current backend)

- **License / versions:** Apache-2.0 core. Server v1.20.4 (2026-12-15); Python client
  `qdrant-client` 1.20.1 (repo pins `>=1.15` [repo fact]).
- **Deployment:** single Docker container (`qdrant/qdrant`); clustering (shards +
  replicas) available in the open-source core; automatic resharding is cloud-only.
  Guidance: a single node comfortably serves ~100M vectors [vendor fact].
- **Vector capabilities:** dense vectors 1–65,536 dimensions; sparse vectors (dynamic
  vocabulary); multivector (MaxSim, v1.10+); named vectors (v1.18+). Metrics: Dot,
  Cosine (auto-normalized Dot), Euclid, Manhattan. Current Code Memory uses a single
  unnamed 1024-dim Cosine vector [repo fact].
- **Quantization:** scalar int8, binary (1/1.5/2-bit), product, TurboQuant (4×–32×),
  all with query-time `rescore` and `oversampling` (documented example: binary
  quantization recall 0.605 → 0.988 vs 0.957 for float32 at Recall@10 with
  rescore+oversampling).
- **Filtering:** per-field payload indexes (keyword/integer/float/geo/text), filters
  applied server-side during search. Code Memory relies on this for repository/branch/
  scope isolation [repo fact].
- **Hybrid search:** native via the `query` API with `prefetch` stages and fusion
  (RRF, DBSF, Formula, MMR) plus BM25 `TextQuery`. Not used today [repo fact].
- **Batch / incremental indexing:** batch upsert (list input), dedicated batch-query
  endpoint, per-collection and per-shard snapshots, snapshot restore endpoints,
  collection aliases for atomic switching [vendor fact].
- **Persistence / backup / recovery:** on-disk storage volume; snapshot-based backup;
  Raft-based metadata replication in clustered mode [vendor fact; Raft claim was
  surfaced by docs, implementation detail unverified].
- **Code Memory fit:** the incumbent. Any alternative must preserve observable
  behavior: point ID = chunk UUID, payload fields (`project_id`, `repository_id`,
  `branch_id`, `commit_sha`, `scope`, `content_hash`), 1024-dim Cosine collections,
  and the PG-first write path [repo fact: sync/writepath.py, sync/collections.py].

### D.2 LanceDB

- **License / version:** Apache-2.0 core (repo LICENSE); PyPI package license field
  [unverified]. Current `lancedb` 0.42.1 (2026-11-30).
- **Deployment:** **embedded library — no server process.** `lancedb.connect(path)`
  for local directories, or `s3://`/`gs://`/`az://` object storage. `lancedb-compat`
  variant for pre-AVX2 x86_64 CPUs. Enterprise adds a distributed query/indexing fleet
  and UDFs; SQL access is Enterprise-only [vendor fact].
- **Vector capabilities:** indexes IVF_FLAT, IVF_PQ, IVF_SQ, IVF_RQ, IVF_HNSW_{FLAT,
  PQ, SQ}; brute-force below ~100K rows. Tunables: `m`, `ef_construction` (start 150),
  `refine_factor`, `nprobes`/`search_effort`, `bypass_vector_index`. Metrics: L2
  (default), cosine, dot, Hamming; an indexed search must match the index metric or it
  silently falls back to brute force.
- **Filtering:** SQL-like `where()` expressions; **prefilter is the default** (post
  filter available) [vendor fact]. This is materially better aligned with Code Memory's
  isolation model than Qdrant's payload filtering in terms of expressiveness, but the
  filter syntax must be translated by the adapter.
- **Hybrid search:** native BM25 full-text indexes (`create_fts_index`, tokenizers
  including icu/jieba/lindera, stemming, `with_position`); hybrid = vector + FTS fused
  client-side by a default RRF reranker (no server-side fusion) [vendor fact].
- **Batch / incremental indexing:** `merge_insert` on primary key for upserts;
  `table.delete(predicate)`; `create_index` + `wait_for_index`; schema enforcement with
  ACID schema evolution and `add_columns` [vendor fact].
- **Concurrency:** optimistic concurrency control — atomic transactions per table with
  consistent snapshots; write conflicts must be retried by the caller. This is **not**
  a single-writer restriction, but Code Memory's write path (single `indexing_workers=1`
  today [repo fact]) would still need retry logic [recommendation].
- **Persistence / backup / recovery:** data lives in the table directory/object store;
  **no OSS backup tooling** — backup is filesystem/object-store level. Enterprise adds
  managed recovery features [vendor fact].
- **Python client:** `lancedb` (embedded). No network API; the adapter runs in-process
  with the MCP server.
- **Code Memory fit:** strongest candidate for single-node / local deployment: zero
  operational surface (no container), native FTS, prefiltering. Risks: embedded
  in-process model couples vector-store lifetime to the MCP server process; no OSS
  backup story; retry-on-conflict required; brute-force default below 100K rows means
  current 1.2k chunks need no index at all [recommendation].

### D.3 Vespa

- **License / version:** Apache-2.0 (confirmed in `pom.xml`). Latest release v8.804.15
  (2026-12-09); releases Mon–Thu, ~one major every 2 years. Commercial tiers: Vespa
  Cloud, Enclave, Enterprise, Startup [vendor fact].
- **Deployment:** server application (`vespaengine/vespa:8.804.15`). Single-node Docker
  requires **at least 4 GB RAM** (only official footprint statement found).
  Self-managed multinode: control plane (configserver, cluster-controller, slobrok,
  adminserver) + stateless container clusters (search, document-api) + content clusters
  (distributor, proton). Applications defined in `services.xml` / `deployment.xml`
  [vendor fact].
- **Vector capabilities:** dense `tensor<float>(d[n])` with the `nearestNeighbor`
  operator and `distance-metric` (e.g. `angular`; full metric enumeration
  [unverified]). Sparse vectors [unverified]. HNSW: modified variant supporting
  filtering, multi-field and multi-vector indexing; binarization quantization with
  online migration; int8/bbq [unverified]. Exact search also supported via ranking
  expressions [vendor fact].
- **Hybrid search:** `nearestNeighbor` combined with keyword filters/query terms
  (official BM25 + embeddings tutorial); rank profiles with first-phase expressions
  (e.g. `closeness(field, d_vector)`) and dynamic drop thresholds; multi-phase ranking
  and reranking confirmed across all offerings; second-phase expression details
  [unverified]. Strongest native hybrid/ranking story of the six, at the highest
  operational cost.
- **Filtering:** filtered vector search supported in all offerings including OSS
  [vendor fact].
- **Batch / incremental indexing:** `vespa feed` (JSON Lines), Document API
  `/document/v1`; real-time indexing and partial updates in all offerings; streaming
  feed details [unverified] [vendor fact].
- **Persistence / backup / recovery:** content clusters keep replicas (max 1 per
  content node, `redundancy` in `services.xml`); writes wait until all replicas persist
  within a timeout and fail otherwise; distributor maintains bucket coverage. Automated
  backups are **Cloud-only** (`<backup frequency="7d"/>`, retain 3 intervals);
  self-managed restore goes through Vespa Support with redistribution; manual export
  via `vespa visit` [vendor fact].
- **Python client:** `pyvespa` (hybrid-search quickstarts for local and Cloud,
  querying, read/write, ANN tuning) [vendor fact].
- **Code Memory fit:** most capable (native hybrid, ranking, multi-phase rerank) but
  heaviest: server application model, 4 GB+ RAM floor, complex multinode topology,
  support-mediated restore. Not justified at current scale (~1.2k chunks) [recommendation];
  keep as the escalation path if first-phase filtering plus reranking become mandatory.

### D.4 pgvector

- **License / version:** PostgreSQL License (permissive). pgvector **1.0.0** (2026-12-08);
  requires **PostgreSQL 15+** (1.0.0 dropped PG 13/14) — Code Memory runs
  `postgres:19-alpine` [repo fact], so version compatibility is satisfied; the Docker
  image would change from `postgres:19-alpine` to `pgvector/pgvector` (tags
  `1.0.0-pg19`, `-trixie` default) [vendor fact].
- **Deployment:** standard PostgreSQL extension (Docker `pgvector/pgvector`, APT/Yum,
  PGXN, conda-forge, cloud providers). HNSW parallel builds need `--shm-size` at least
  `maintenance_work_mem` [vendor fact].
- **Operational prerequisites (REV-03):** the existing `postgres:19-alpine` image does
  **not** itself establish that pgvector is installed — it ships PostgreSQL only
  [repo fact]. Adoption requires a pgvector-enabled image (`pgvector/pgvector`, tag
  `1.0.0-pg19`) or another supported installation method (APT/Yum, PGXN, conda-forge).
  `CREATE EXTENSION vector` requires appropriate database privileges. Shared-server
  resource and operational implications — HNSW index-build contention with app tables,
  VACUUM/REINDEX load, `--shm-size`, backup coupling — must be evaluated before adoption
  (§F.4, §I.2). Neither the image swap nor the extension installation is automatic.
  [repo fact + vendor fact + recommendation]
- **Vector capabilities:** `vector` (float32, 16,000 dims stored / **2,000 indexed** —
  1024 dims fits indexed range [vendor fact]); `halfvec` (4,000 indexed); `bit`
  (64,000 dims, Hamming/Jaccard); `sparsevec` (1,000 nonzero indexed). Operators: L2
  `<->`, negative inner product `<#>`, cosine `<=>`, L1 `<+>` (0.7.0+), Hamming `<~>`,
  Jaccard `<%>`. NULL/zero vectors not indexed.
- **Indexes:** default is **exact NN with perfect recall**; indexes trade recall for
  speed. **HNSW**: no training step, `m` default 16, `ef_construction` 64,
  `hnsw.ef_search` 40, `hnsw.max_scan_tuples` 20,000. **IVFFlat**: requires training
  data, `lists` ≈ rows/1000 (≤1M rows) or sqrt(rows), `ivfflat.probes` default -1 =
  sqrt(lists) since 1.0. Introduction versions [unverified].
- **Quantization:** `halfvec` expression indexes; **binary quantization** via
  `binary_quantize()` expression index on `bit` with Hamming distance and
  re-ranking against originals for recall (function since 0.7.0), enabling indexing up
  to 64,000 dims [vendor fact].
- **Filtering:** index the filter column (B-tree) for exact search on selective
  filters; HNSW **partial indexes** (`WHERE …`); list partitioning; materialized CTE
  for distance filters. Explicit pre-/post-filter terminology not documented in the
  README [unverified]. For Code Memory, per-(repository, branch) partial indexes or a
  B-tree on isolation keys are the relevant patterns [recommendation].
- **Hybrid search:** no native fusion — combine pgvector with PostgreSQL FTS
  (`plainto_tsquery`, `ts_rank_cd`) and fuse in application code (RRF or cross-encoder)
  [vendor fact]. The common interface's optional `HybridSearchBackend` would be
  implemented in application code for this provider.
- **Batch / incremental indexing:** `COPY … FROM STDIN WITH (FORMAT BINARY)` for bulk
  load, multi-row INSERT, upsert via `ON CONFLICT`; recommended to create indexes
  **after** initial load; `CREATE INDEX CONCURRENTLY` in production; HNSW vacuum can be
  slow (REINDEX first); 1.0 added vacuum progress reporting. Write-amplification
  specifics [unverified] [vendor fact].
- **Persistence / backup / recovery:** it is a normal PG extension — standard PG
  tooling applies: WAL-based replication and point-in-time recovery confirmed by FAQ;
  `pg_dump`/streaming replication are standard PG behavior, not pgvector-specific
  [effectively unverified as pgvector-specific].
- **Python client:** `pgvector-python` (psycopg integration details [unverified]);
  Code Memory already has asyncpg/SQLAlchemy [repo fact], so the adapter would use the
  existing PG stack rather than a new client.
- **Code Memory fit:** architecturally unique — the vector store becomes the same
  PostgreSQL that is already authoritative (ADR-001), collapsing the dual-store
  consistency problem of the PG-first write path (Section F). Costs: HNSW on the shared
  app database competes for resources with app tables; index-build semantics differ
  from Qdrant (build-after-load, CONCURRENTLY); exact-by-default recall differs from
  Qdrant's ANN default. At 1024 dims and current scale, exact search is already
  competitive [recommendation].

### D.5 MongoDB Vector Search

- **License / versions:** Community Server is **SSPL v1** for releases on/after
  2018-10-16 (pre-2018 AGPL v3); SSPL Section 13 (publish service source code) triggers
  only when offering MongoDB itself as a service to third parties — internal use and
  applications that merely use it as a database are unaffected; Atlas/Enterprise users
  are not licensees; drivers are Apache-2.0. SSPL is not OSI-approved. Current stable:
  9.0 (8.3 previous) [vendor fact].
- **Deployment:** Atlas (managed) or self-managed via `mongodb/mongodb-community-server`
  Docker image (Enterprise image recommended for production; 9.0 tags [unverified]).
  Vector Search on self-managed deployments requires the Atlas CLI
  **[verified 2026-12-20 — official docs, see above]**.
- **Vector capabilities:** dense vectors only (no sparse); **ANN (HNSW)** on Atlas
  clusters running v6.0.11/v7.0.2+ and **ENN (exhaustive)** on clusters running
  v6.0.16/v7.0.10/v7.3.2+; up to **8192 dimensions**; one-click Voyage AI embedding
  (`autoEmbed`). Availability **[verified 2026-12-20]** against the official vector-search
  overview (`https://www.mongodb.com/docs/vector-search/`, direct fetch HTTP 200):
  Atlas clusters, plus **self-managed or local Atlas deployments created with the Atlas
  CLI** — the official docs link "self-managed" to the Community Edition installation
  guide. Enterprise availability is **not** stated on the current overview page; the
  earlier "spans Atlas, Community, and Enterprise" claim rests on a prior Wayback capture
  [secondary] and is not re-confirmed here.
- **Filtering:** prefiltering via MQL match expressions on boolean/date/objectId/numeric/
  string/UUID fields (including arrays); the aggregation pipeline **must start with
  `$vectorSearch`**; exact `$and`-combinator semantics [unverified]. Index sync is
  asynchronous/eventually consistent — the collection is the source of truth, the index
  a derived copy; dedicated Search Nodes recommended for production [vendor fact].
  This eventual-consistency model is a semantic difference from Qdrant's synchronous
  upsert visibility and must be handled by the adapter's post-write verification
  (Section F).
- **Hybrid search:** `$rankFusion` (8.0+), `$scoreFusion` and `$rerank` (8.3+); RRF with
  `rank_constant` 60; sub-pipelines run serially; single collection only; views require
  8.0+ [vendor fact].
- **Quantization:** documented page exists; content [unverified].
- **Batch / incremental indexing:** standard writes feed the index asynchronously;
  batch-ingest specifics and delete propagation latency [unverified]; PyPI utility
  `pymongo-search-utils` exists [vendor fact].
- **Persistence / backup / recovery:** Cloud Backups on Atlas; self-managed
  `mongodump`/`mongorestore` with `--oplog` (consistent replica-set dump) and
  `--oplogReplay` restore [vendor fact].
- **Python client:** `pymongo` (Apache-2.0).
- **Code Memory fit:** viable but two structural mismatches: (1) SSPL licensing for
  self-hosted Community (acceptable for internal use per Section 13 analysis, but a
  decision point — MB-6 in Section L); (2) eventual-consistent index sync weakens the
  "PG authoritative + immediate search visibility" contract unless the adapter blocks
  on index convergence. Self-managed deployment adds Atlas CLI dependency.

### D.6 Redis 8 Search (independent deployment)

- **License / version:** Redis 8+ offers **RSALv2, SSPLv1, or AGPLv3** — tri-license
  **[verified 2026-12-20]** against the official repository license text
  (`https://raw.githubusercontent.com/redis/redis/unstable/LICENSE.txt`, direct fetch
  HTTP 200): "Starting with Redis 8, Redis Open Source is moving to a tri-licensing
  model … (a) the Redis Source Available License v2 (RSALv2); or (b) the Server Side
  Public License v1 (SSPLv1); or (c) the GNU Affero General Public License v3 (AGPLv3)",
  with "Redis Open Source 7.2 and prior releases remain subject to the BSDv3 clause
  license". The AGPLv3 addition date (2025-05-01, "return to open source") and the
  Redis 7.4 BSD → dual RSALv2/SSPLv1 move rest on redis.io announcements via Wayback
  capture (redis.io returned 403 on direct fetch) [secondary]. Redis Open Source
  (community edition) **includes RediSearch**. Latest OSS: 8.12.0 GA (2026-11-22) and
  patch 8.12.2 (2026-12-08) — both **[verified 2026-12-20]** against the official
  `redis/redis` GitHub releases API. Redis Stack dual-licensing announced 2022-11-15
  [secondary — Wayback].
- **Deployment:** official `redis` Docker image (`redis:8` valid); legacy
  `redis/redis-stack` / `redis/redis-stack-server` dev images. **Must be an independent
  deployment** from the existing `redis:8-alpine` cache/coordination instance
  (own storage, memory, config, lifecycle) — existing AOF/noeviction cache config is
  unsuitable for vector workloads [repo fact + mandate].
- **Vector capabilities (RediSearch):** index types **FLAT, HNSW, SVS-VAMANA** (SVS
  since Redis 8.2, Intel project; Intel proprietary LVQ/LeanVec not in OSS → scalar
  fallback). Vector types BFLOAT16, FLOAT16 (v2.10+), FLOAT32, FLOAT64, INT8, UINT8
  (8.0+). Metrics L2 / IP / COSINE. HNSW defaults: M=16, EF_CONSTRUCTION=200,
  EF_RUNTIME=10, EPSILON=0.01. KNN via `FT.SEARCH` requires `DIALECT 2`; metadata
  filtering via TEXT/TAG/NUMERIC/GEO fields [vendor fact].
- **Hybrid search:** `FT.HYBRID` "available since Redis Open Source 8.4.0" with
  SEARCH (QUERY/SCORER) + VSIM (FIELD/VECTOR/KNN) clauses; batch policies BATCHES/
  ADHOC_BF; cluster `$SHARD_K_RATIO` 0.1–1.0. OSS availability
  **[verified 2026-12-20]** against the official `redis/redis` GitHub release 8.4.0
  (GA published 2025-11-18), which lists "Redis query engine: FT.HYBRID — hybrid search
  and fused scoring" among the major changes of the Redis Open Source 8.4 GA release.
  Clause-level details remain [secondary — redis.io docs returned 403].
- **Storage:** vectors as binary in hash fields or as arrays in JSON documents
  (`FT.CREATE … ON HASH|JSON`); `INDEXALL ENABLE|DISABLE` since 8.0.0.
- **Quantization / memory:** SQ8 HNSW compression (Redis 8.12+, FLOAT32/FLOAT16 only,
  **in-memory only**, rebuilt on index reload) plus INT8/UINT8/BFLOAT16 vector types.
  **The HNSW graph is RAM-resident**: on RDB load or replication the index is rebuilt
  and compressed fields retrained from source vectors — the graph is not persisted as a
  reusable artifact. RDB/AOF persist the underlying data; persistence-config specifics
  [unverified]. **Memory sizing is the dominant constraint** — vectors + graph live in
  RAM [vendor fact].
- **Batch / incremental indexing:** incremental indexing on writes is standard RediSearch
  behavior; pipeline/`JSON.SET` batch ingestion details [unverified] [vendor fact].
- **Replication / HA / cluster:** Sentinel (HA without sharding: monitoring,
  notifications, client config provider); Redis Cluster (sharding + HA); asynchronous
  replication is the base for both. `FT.SEARCH` returns results for the **entire
  cluster**, not just the queried node; search commands inside MULTI/EXEC or Lua are
  rejected in multi-shard deployments [vendor fact].
- **Python client:** `redis-py` with `r.ft().create_index(...)` (schema fields,
  `IndexDefinition`, `Query`); `redisearch-py` as the dedicated RediSearch client;
  RedisVL for vector search [vendor fact]. Repo already depends on `redis>=6.0`
  [repo fact].
- **Code Memory fit:** lowest operational overhead for small deployments but RAM-bound
  cost model, RAM-resident index (restart rebuilds), eventual durability posture for
  the graph, and cluster query-policy constraints. Reasonable for local/small-team
  profiles; not for large corpora without memory budgeting.

### D.7 Comparison matrix

| Criterion | Qdrant | LanceDB | Vespa | pgvector | MongoDB | Redis 8 |
|---|---|---|---|---|---|---|
| License | Apache-2.0 | Apache-2.0 core (PyPI [unverified]) | Apache-2.0 | PostgreSQL License | SSPL v1 (Community); drivers Apache-2.0 | AGPLv3 / RSALv2 / SSPLv1 (tri-choice) |
| Deployment | Docker server | Embedded library | Docker server (4 GB+ RAM) | PG extension | Docker server / Atlas | Docker server (independent instance) |
| Current version | 1.20.4 | 0.42.1 | 8.804.15 | 1.0.0 (PG 15+) | 9.0 | 8.12.2 |
| Max dense dims | 65,536 | not stated [unverified] | not stated [unverified] | 2,000 indexed (16,000 stored); 64,000 via bit | 8,192 | not stated [unverified] |
| ANN index | HNSW (OSS cluster) | IVF_*, IVF_HNSW_* | HNSW (modified) | HNSW, IVFFlat; exact default | HNSW (ANN) / ENN | HNSW, FLAT, SVS-VAMANA |
| Quantization | scalar/binary/product/TurboQuant + rescore | IVF_PQ/SQ/RQ (index-level) | binarization; int8/bbq [unverified] | halfvec, binary_quantize + rerank | [unverified] | SQ8 (in-memory), INT8/BFLOAT16 types |
| Filtered ANN | payload indexes | SQL `where`, prefilter default | supported | B-tree/partial indexes; terminology [unverified] | MQL prefilter, `$vectorSearch` first | TEXT/TAG/NUMERIC fields |
| Native hybrid (FTS fusion) | query API + RRF/DBSF/MMR fusion | FTS + client-side RRF | rank profiles, multi-phase | no fusion (app-side RRF) | `$rankFusion`/`$scoreFusion` | `FT.HYBRID` |
| Batch ingest | batch upsert endpoint | merge_insert | feed / Document API | COPY BINARY; index after load | async index sync | pipelines [unverified] |
| Index visibility | synchronous upsert | transactional | real-time | transactional (PG) | **eventually consistent** | incremental on write |
| Persistence / backup | volumes + snapshots + restore endpoints | filesystem/object store; no OSS tooling | replicas; Cloud-only auto-backup; support-mediated restore | standard PG (WAL, PITR) | mongodump --oplog; Atlas Cloud Backups | RDB/AOF data; **graph RAM-resident, rebuilt on restart** |
| HA / replication | OSS clustering (resharding cloud-only) | optimistic concurrency (retry) | redundancy + replicas | PG replicas; Citus/PgDog | replica sets / Atlas | Sentinel or Cluster; cluster-wide FT.SEARCH |
| Python client | qdrant-client (already pinned) | lancedb | pyvespa | pgvector-python / existing asyncpg | pymongo | redis-py ft() / redisearch-py |
| Operational weight | medium | low (embedded) | high | low (same PG) | medium-high (Atlas CLI for self-managed) | low-medium (RAM-bound) |

Version-column note: the "Current version" row lists the latest OSS release verified
2026-12-20 (Redis 8.12.2, patch 2026-12-08 — §D.6). Capability claims cite their own
independently verified versions and are not implied by this row — e.g., Redis `FT.HYBRID`
OSS availability is verified against the 8.4.0 GA release (§D.6), not against 8.12.2.

**Summary assessment** [recommendation]: Qdrant remains the default; LanceDB is the
recommended second backend for single-node profiles; pgvector is the recommended path
when consolidating onto the authoritative PostgreSQL; Vespa is the escalation path for
native hybrid/ranking needs; MongoDB and Redis 8 are viable niche options with the
structural caveats above. No provider is disqualified outright; the differentiators are
operational model, licensing posture, and index-visibility semantics.

---
## E. Configuration and provider lifecycle [recommendation]

### E.1 Selection

- `VECTOR_BACKEND=qdrant|lancedb|vespa|pgvector|mongodb|redis` (default `qdrant`, matching
  today's behavior).
- **Normal mode:** exactly one selected provider is initialized; all other provider clients
  are never constructed. Optional Python dependencies are extra requirement groups
  (`code-memory[lancedb]`, etc.) so unselected providers need not be installed.
- **Migration mode:** explicitly configured source **and** target
  (`VECTOR_MIGRATION_SOURCE`, `VECTOR_MIGRATION_TARGET`), initialized side by side for the
  duration of the migration only. No permanent dual-write unless a demonstrated requirement
  and a separately approved design justify it.

### E.2 Provider-specific settings

Per-provider env groups (e.g. `QDRANT_URL`/`QDRANT_API_KEY` — existing names preserved;
`LANCEDB_URI`, `VESPA_URL`, `MONGODB_URI`, `REDIS_URL` + isolated-instance settings).
Validation mirrors the existing `Settings` validators: URL scheme checks, required
dimensions locked at 1024 (`REQUIRED_EMBEDDING_DIMENSIONS`), explicit errors without
secrets (`ConfigError` sanitization already exists).

### E.3 Lifecycle and startup reporting

- `Application.startup()` constructs the selected backend through the factory; dependency
  verification loop gains a generic "vector backend" check instead of a Qdrant-specific one
  (existing per-dependency budgets/deadline preserved).
- Startup logs a **capability report**: backend name, version where available, declared
  capabilities, configured collections/indices and their status (present/missing), embedding
  model + dimensions. Missing indices are reported, not silently created by `health()`
  (existing bootstrap semantics preserved via `ensure_collection`).
- Credentials: env/`.env` only, consistent with the current pattern; no secret logging.

### E.4 Docker Compose

- Compose **profiles** per optional backend (`--profile lancedb`, `--profile vespa`, …),
  each with its own named volume/data directory under `./data/` so existing Code Memory data
  and other application infrastructure are untouched.
- **Redis isolation is mandatory:** a Redis selected as vector backend must be an independent
  deployment (own container, own `./data/<name>-redis` volume, own maxmemory/config, own
  lifecycle). The existing `redis:8-alpine` service (cache/coordination, AOF, `noeviction`)
  is never reused or modified for vector search. [repo fact + owner constraint]

### E.5 PostgreSQL independence

PG metadata storage is initialized and verified regardless of `VECTOR_BACKEND`; the schema
gate, registry, runs, and chunks are provider-independent. For `VECTOR_BACKEND=pgvector`
the vector index lives in a **separate schema/database or separate table family** with its
own lifecycle, sharing the server only — see §F.4.

---

## F. PostgreSQL and vector consistency design [recommendation]

### F.1 Preserved semantics (existing boundaries, verified)

The current write path is PG-first, non-two-phase, with in-memory failure tracking and
reconciliation as the repair mechanism (`sync/writepath.py`, Revision 4.3 §3/§7). The
provider-neutral boundary must preserve, not reinvent:

| Concern | Existing semantics | Multi-backend design |
| --- | --- | --- |
| PG/vector write coordination | PG row committed first; vector upsert follows; no distributed transaction | Unchanged; adapter upsert after PG commit |
| Partial failures | Per-record `SyncFailure` marking (embedding/upsert/delete stages); PG authoritative, nothing rolls back | Adapter errors normalized to `SyncError`; marking identical |
| Retries | `retry_failed()` re-embeds preserved records; pending deletes retried; delete supersedes failed upsert | Identical; adapters only execute |
| Idempotency | Point id == `code_chunks.id` (UUIDv7); upsert is idempotent | Adapters must accept stable external ids (contract requirement) |
| Deletion propagation | Mirrored delete, non-fatal failure, retry until done | Unchanged |
| Reconciliation | Scope A (candidate) / Scope B (active); §7.6 three-condition deletion rule: id absent from expected set **and** no PG row **and** payload scope matches | Unchanged; reconciler resolves ids against PG **before** any delete, for every backend |
| Historical chunks | All runs/chunks retained (`ON DELETE RESTRICT`); historical points preserved (OD-3, OD-8) | Unchanged |
| Duplicate prevention | UUIDv7 chunk id from PG; per-run ordinal uniqueness | Unchanged |
| Embedding model/version changes | Payload carries `embedding_model`/`embedding_dimensions`; collection pins size/distance | Unchanged; migration §G handles model change explicitly |
| Interrupted operations | PG-first ordering means an interrupted sync leaves PG rows without vectors → reconciliation backfills | Unchanged |

### F.2 Why a generic abstraction is safe here

The existing code already isolates Qdrant behind two seams: `QdrantSyncService` (write path)
and `retrieval/search.py` read path. Extraction renames these seams to a protocol; no
semantic change is required. The one Qdrant-specific behavior that must be **preserved, not
generalized**: payload filters provide *scope-level* isolation only (no `run_id` in payload —
OD-9 deferred), so membership authority stays in PG for every backend. [repo fact + OD-8/OD-9]

### F.3 Embedding vector storage determination

1. Vectors are stored **only in the vector backend** (Qdrant today); PG has no vector column
   (§A.4). [repo fact]
2. The Qdrant adapter can retrieve existing vectors by point id (`scroll`/`retrieve` with
   `with_vector=True`); point id == chunk id. [repo fact]
3. **Existing vectors transfer without re-embedding** when model/dimensions/metric match.
   Re-embedding is the exception, not the default (§G).
4. Verification of dimensions/metric/model identity: collection config (size=1024, Cosine)
   plus payload `embedding_model`/`embedding_dimensions` fields; adapter `collection_info()`
   exposes the same checks generically. [recommendation]

### F.4 pgvector shared-server caveat

If `VECTOR_BACKEND=pgvector`, metadata and vectors may share the PostgreSQL **server** but
must remain logically separated: vectors in a dedicated schema (or dedicated database) with
independent tables, indexes, and lifecycle. No shared tables, no shared transactions with
metadata writes, no shared backup lifecycle assumptions without explicit design
justification. Rationale: avoids coupling vector index maintenance (VACUUM, index builds)
to metadata transactions, and keeps the OD-8 authority model intact. [recommendation]

---

## G. Safe provider migration design [recommendation]

Migration is an explicit operational mode (§E.1), distinct from:

- **Provider migration** — move vectors+payloads from backend A to backend B (this section).
- **Source repository re-indexing** — rerun the indexing pipeline (regenerates chunks/runs).
- **Embedding model migration** — change model/dimensions; requires re-embedding.
- **Snapshot activation** — PG-only pointer update (Revision 4.3 §3.4/§3.7); unaffected.

These are separate operations and must not be conflated; no permanent dual-write shortcut.

### G.1 Migration steps (all six providers, Qdrant → each)

1. Read authoritative metadata and ownership from PostgreSQL (runs, chunks, branches).
2. Obtain existing vectors from the source provider via `get_by_ids(with_vectors=True)`.
3. Regenerate embeddings **only** for chunks with missing/unavailable vectors or after an
   explicit model/dimension change.
4. Transfer vectors + payload metadata (id, scope fields, `embedding_model`,
   `embedding_dimensions`) to the target backend; preserve point/chunk ids exactly.
5. Verify by **exact id-set comparison**, not aggregate counts. The PG-first write path
   can legitimately leave chunks without vectors (failed embedding or upsert recorded as
   `SyncFailure`), so `source vector count == target vector count == PG code_chunks count`
   is **not** the pass criterion. The verification model distinguishes:
   - **Expected set** — all `code_chunks` ids within the migration scope, read from
     PostgreSQL (authoritative per OD-8), including historical and shared chunks (OD-3).
   - **Retrieved set** — expected ids for which step 2 returned vectors.
   - **Transferred set** — expected ids confirmed present on the target backend **by id**
     (`get_by_ids` against the target), not merely counted.
   - **Missing source vectors** — expected ids without a source vector: re-embedded per
     step 3 or explicitly exception-handled; never silently passed as verified.
   - **Unexpected source points** — points present in the source but absent from the
     expected set: enumerated and flagged for reconciliation against PG (§7.6 semantics);
     PG remains authoritative (OD-8/OD-9 — membership authority stays in PG, no `run_id`
     payload). No deletion during migration (step 9, §G.3); reconciliation itself is a
     separate later operation, not part of migration verification.
   - **Preservation** — historical and shared chunks migrated and preserved (OD-3/OD-8);
     no point deleted during migration.
   Pass criterion: transferred set == expected set − explicitly exception-handled missing
   set, with unexpected source points enumerated (not deleted).
6. Verify vector dimensions and distance metric on the target index config.
7. Verify embedding model compatibility (payload model field == configured model).
8. Verify retrieval correctness: sample queries against target return PG-hydrated results
   matching source behavior (same scope filters, PG re-check).
9. Preserve historical chunks and snapshot semantics: migrate **all** points, including
   historical and shared ones (OD-3/OD-8); no deletion during migration.
10. Resume interrupted migration: migration progress tracked in PG (migration state table or
    run-like record — separate approval required for its schema); idempotent re-transfer by
    chunk id.
11. Keep the existing backend operational (readable) until verification succeeds; no cutover
    of reads until step 8 passes.
12. Switch the selected backend (`VECTOR_BACKEND`) only after explicit owner authorization;
    the old backend remains until decommissioned by a separate decision.

### G.2 Migration mode mechanics

- Both source and target initialized; source read-only for this purpose (no writes to source
  during transfer, or writes tolerated with idempotent re-transfer).
- Batched transfer with per-record fallback (mirrors existing indexing batch semantics).
- No MCP tool changes; migration is an operator-run tool/CLI, not an MCP surface change.

### G.3 What is explicitly **not** authorized here

No migration execution in this task; no Stage 0 implementation; no schema changes to
existing tables (a migration-progress record would need its own approval, §L).

---

## H. Testing and benchmark methodology [recommendation]

### H.1 Shared provider contract test suite

One parameterized suite executed against every backend in isolated environments:

- Connection and health (missing vs present index reporting).
- CRUD: upsert, delete, get-by-id (with vectors), idempotent re-upsert. Partial update
  is an optional capability (§C.2), tested per provider in §H.2 — not in this shared
  mandatory suite.
- Batch operations and per-record fallback on partial failure.
- Metadata filtering: scope fields (`project_id`, `repository_id`, `branch_id`,
  `commit_sha`) enforce isolation exactly as Qdrant payload filters do today.
- Vector dimensions (1024) and distance metric (Cosine) validation; mismatch → explicit error.
- Search correctness: known-vector nearest-neighbor sanity; filtered search never returns
  out-of-scope hits.
- Upsert overwrites and deletes propagate; deleted ids not retrievable.
- Duplicate handling: same id upserted twice → single record.
- Partial failures: embedding failure and store failure produce `SyncFailure` equivalents;
  retry succeeds and clears tracking (mirrors `retry_failed` semantics).
- Reconnection: client restart mid-session; operations resume.
- Historical data preservation: pre-existing points survive index creation/verification.
- Snapshot ownership compatibility: PG hydration re-check drops stale hits (mirrors
  `retrieval/search.py` behavior); no backend may serve a chunk absent from PG.

### H.2 Provider-specific integration tests

Per-backend tests for declared capabilities only (sparse, hybrid, FTS, quantization,
partial update, cluster/distributed behavior where the provider supports them), plus
persistence/recovery
tests (e.g. Redis RDB/AOF reload; pgvector index rebuild; Qdrant snapshot restore).

### H.3 Isolated Docker Compose test environments

- Each backend test stack uses compose profiles and **separate** data directories/volumes
  (`./data/test-<backend>/…`), never the production `./data/postgres`, `./data/qdrant`,
  `./data/redis`.
- Redis backend tests use an independent Redis instance (mandatory isolation; existing
  Sentinel-style deployment untouched).
- Destructive tests run only against test volumes; existing Code Memory data is never
  mutated by tests.

### H.4 Benchmark methodology

Reproducible benchmarks, **not** a universal-winner claim. Identical across providers:

- Dataset, embeddings (same model, 1024 dims), distance metric (Cosine), filters,
  recall targets, query workloads, hardware allocation.
- Measurements: initial ingestion, incremental ingestion, updates, deletions,
  P50/P95/P99 latency, QPS, Recall@K, CPU, RAM, disk, concurrent-query performance,
  recovery overhead.
- Deployment classes: (1) single-node/local dev, (2) larger single-node, (3) distributed
  where supported.
- Dataset sizes: current Code Memory data (~1.2k chunks — too small for scalability
  conclusions [repo fact: 1184 points]) plus generated corpora at ~100k, ~1M, and ~10M
  chunks, reproducible from a seeded script.
- Hardware: benchmark on the actual development host; record CPU/RAM/disk allocation per
  run. **No benchmark results are claimed in this document** — none have been executed.
  [unverified until executed]

---

## I. Licensing, resources and deployment analysis [vendor fact unless marked]

### I.1 Licensing posture

| Provider | License | Internal use | Distribution/SaaS implications |
|---|---|---|---|
| Qdrant | Apache-2.0 (core) | unrestricted | permissive; keep attribution |
| LanceDB | Apache-2.0 core (PyPI license field [unverified]) | unrestricted | permissive; Enterprise features separately licensed |
| Vespa | Apache-2.0 | unrestricted | permissive; Cloud/Enclave/Enterprise tiers commercial |
| pgvector | PostgreSQL License | unrestricted | permissive, no copyleft |
| MongoDB Community | SSPL v1 (releases ≥ 2018-10-16) | unaffected — Section 13 triggers only when offering MongoDB *itself* as a service to third parties; applications that merely use it as a database are not subject | SSPL is **not OSI-approved**; Atlas users are not licensees; drivers Apache-2.0 |
| Redis 8 | Tri-license RSALv2 / SSPLv1 / **AGPLv3** **[verified 2026-12-20 — official repository LICENSE.txt]** (AGPL added 2025-05-01 [secondary — Wayback]) | Redis Open Source under AGPLv3 is OSI-approved | AGPL obligations attach to the Redis server itself (network use of a modified server); running it as infrastructure alongside Code Memory does not impose source disclosure on Code Memory's own code [interpretation — confirm with counsel before any redistribution decision] |

Licensing conclusions: pgvector, Qdrant, Vespa, LanceDB are unproblematic for any use.
MongoDB SSPL is acceptable for internal use but is a stated decision point (Section L,
MB-6). Redis AGPLv3 is acceptable for internal infrastructure; if Code Memory were ever
redistributed with Redis bundled, confirm the AGPL interpretation above.

### I.2 Resource footprint (deployment-relevant facts)

- **Qdrant**: single-node guidance ~100M vectors [vendor fact]; memory scales with
  vector count × dims (+ quantization options to reduce footprint). Current compose
  service already sized for it [repo fact].
- **LanceDB**: embedded — RAM/disk used by the MCP server process itself; no separate
  container. `lancedb-compat` for pre-AVX2 CPUs [vendor fact].
- **Vespa**: minimum 4 GB RAM dedicated on Docker/Podman desktop (only official
  footprint statement; multinode sizing examples exist, min prod RAM/CPU [unverified])
  [vendor fact]. Heaviest footprint of the six.
- **pgvector**: no extra process — runs inside existing PostgreSQL. HNSW build needs
  `--shm-size` ≥ `maintenance_work_mem` and benefits from parallel maintenance workers
  (default 2) [vendor fact]. Compose change: `postgres:19-alpine` → `pgvector/pgvector`
  image (tag `1.0.0-pg19`) or extension installation into the existing image. Neither path
  is automatic: the current image does not ship pgvector, and `CREATE EXTENSION vector`
  requires appropriate database privileges; shared-server resource implications must be
  evaluated before adoption (§D.4, REV-03).
- **MongoDB**: self-managed Community via `mongodb/mongodb-community-server` image;
  Vector Search on self-managed requires Atlas CLI; Search Nodes recommended for
  production vector workloads [vendor fact]. Footprint specifics [unverified].
- **Redis 8**: **RAM-resident** vectors and HNSW graph — the graph is rebuilt on RDB
  load/replication and compressed fields retrained from source vectors; memory sizing is
  the binding constraint, not disk. SQ8 compression is in-memory only [vendor fact].
  Independent deployment required (Section E) — separate from the existing
  `redis:8-alpine` cache instance [repo fact].

### I.3 Replication, clustering, backup and recovery

| Provider | Replication / HA | Backup | Recovery |
|---|---|---|---|
| Qdrant | OSS clustering (shards/replicas); resharding cloud-only; Raft metadata replication | per-collection/shard/storage snapshots, snapshot targets (S3/GCS/Azure) | snapshot restore endpoints; collection aliases for atomic switching |
| LanceDB | none built-in (single process); object-storage backends provide their own durability | filesystem/object-store copy; **no OSS backup tooling** | re-copy table directory; Enterprise managed recovery |
| Vespa | content-cluster replicas (`redundancy`, max 1 per node); writes fail if replicas don't persist in time | automated backups **Cloud-only**; `vespa visit` manual export | restore via Vespa Support (same node count + disk, redistribution usually required) |
| pgvector | PG streaming replication, PITR (standard PG) | `pg_dump`, base backups, WAL archiving — standard PG | standard PG PITR |
| MongoDB | replica sets / Atlas | `mongodump`/`mongorestore --oplog` (self-managed); Atlas Cloud Backups | replica-set restore tutorial; `--oplogReplay` |
| Redis 8 | Sentinel (HA, no sharding) or Redis Cluster (sharding + HA); cluster-wide `FT.SEARCH`; search commands rejected in MULTI/EXEC/Lua on multi-shard | RDB/AOF persist **data only** | on restart the index rebuilds from persisted vectors; compressed fields retrained |

### I.4 Docker limitations summary

- Qdrant: single container; clustering works in OSS but resharding is cloud-only.
- LanceDB: no container at all (embedded) — eliminates container orchestration but also
  the independent-restart lifecycle; a crash takes the MCP server with it.
- Vespa: container runs a full application server; 4 GB RAM floor; multinode topology
  is config-driven, not compose-trivial.
- pgvector: image swap required (`pgvector/pgvector`, non-alpine base); `--shm-size`
  must be raised for parallel HNSW builds.
- MongoDB: Community image available; production recommendation is the Enterprise
  image; self-managed Vector Search needs Atlas CLI.
- Redis 8: `redis:8` image valid; must run as its own service with its own volume and
  memory budget; existing cache service untouched.

### I.5 Sources (all accessed 2026-12-20)

- Qdrant: github.com/qdrant/qdrant LICENSE; GitHub releases API; qdrant.tech docs
  (quickstart, scaling, collections, vectors, indexing, quantization, snapshots,
  pricing); api.qdrant.tech; PyPI qdrant-client JSON.
- LanceDB: github.com/lancedb/lancedb LICENSE; GitHub releases API; PyPI lancedb JSON;
  docs.lancedb.com (oss/v0-42-1: quickstart, vector-search, fts-index, vector-index,
  create-table, guarantees, embedded-vs-enterprise, hybrid-search, table, merge).
- Vespa: github.com/vespa-engine/vespa `pom.xml` + releases API; docs.vespa.ai
  (releases, deploy-an-application-local, deployment, content-nodes, node-resources,
  sizing-examples, multinode-systems, nearest-neighbor-search, approximate-nn-hnsw,
  binarizing-vectors, faq, hybrid-search tutorial); github.com/vespa-engine/pyvespa.
- pgvector: raw.githubusercontent.com pgvector `master/LICENSE`, `CHANGELOG.md`,
  `README.md`; hub.docker.com/r/pgvector/pgvector.
- MongoDB: **[verified 2026-12-20 — primary]** www.mongodb.com/docs/vector-search/ and
  its `.md` markdown variant (direct fetch HTTP 200): ANN/ENN version spans,
  self-managed/local Atlas via Atlas CLI, 8192 dimensions.
  Secondary (mongodb.com 403 on some paths; Wayback captures/snippets):
  mongodb.com/legal/licensing/server-side-public-license/faq (capture 2026-12-13);
  SSPL full text (capture 2026-11-21); docs/manual/release-notes (capture 2026-12-18);
  docs/vector-search (capture 2026-12-18); hybrid-search docs (capture 2026-11-20);
  backup-and-restore-tools docs; mongodb/mongodb-community-server on Docker Hub.
- Redis: **[verified 2026-12-20 — primary]**
  raw.githubusercontent.com/redis/redis/unstable/LICENSE.txt (tri-license text; ≤7.2
  BSDv3); api.github.com/repos/redis/redis/releases (8.4.0 GA 2025-11-18 — FT.HYBRID
  listed; 8.12.0 GA 2026-11-22; 8.12.2 2026-12-08).
  Secondary (redis.io returned 403 on direct fetch; Wayback captures/snippets):
  redis.io/legal/licenses; download.redis.io/redis-stable/LICENSE.txt;
  redis.io/blog/agplv3 (2025-05-01 date); redis.io docs (vectors, ft.create, ft.hybrid,
  ft.search, transactions, sentinel, persistence, docker, redis-py queryjson,
  whats-new/8-12); hub.docker.com/_/redis; github.com/RediSearch/redisearch-py.

---

## J. Bounded implementation roadmap [recommendation]

The proposed order is evaluated, not assumed. Recommended sequence with justification:
contract tests and migration tooling move **earlier** than the task-listed order suggests,
because every additional adapter is only as trustworthy as the contract suite that
validates it, and migration is the riskiest operation (data movement). Adapters 7–10 are
ordered by expected value/risk, not by novelty.

| Phase | Objective | Modules likely to change | Dependencies | Schema impact | Backward compat | Tests | Acceptance | Risks | Rollback |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1. Current-state inspection (done by this assessment) | Facts established | none | — | none | — | — | this document | facts drift if code changes | re-inspect |
| 2. Common storage interface | `VectorStoreBackend` protocol + error normalization | new `backends/base.py`; `sync/writepath.py` seam | Phase 1 | none | full — Qdrant behavior unchanged | contract suite skeleton | interface frozen; existing tests pass | over-generalization | revert seam |
| 3. Capability model | `capabilities()` + `CapabilityError` | `backends/base.py` | Phase 2 | none | full | capability unit tests | unsupported ops fail explicitly | premature capability taxonomy | extend, not replace |
| 4. Qdrant adapter extraction | Move existing Qdrant code behind the interface **with identical behavior** | `database/qdrant.py`, `sync/*.py`, `retrieval/search.py`, `application.py`, `mcp_server.py` | Phases 2–3 | none | full — default backend | existing suite + contract suite | all existing tests pass unchanged | extraction regressions | git revert; behavior pinned by tests |
| 5. Provider factory and configuration | `VECTOR_BACKEND` selection, startup capability report, compose profiles | `config/settings.py`, `application.py`, `compose.yaml`, `health/checks.py` | Phase 4 | none | default `qdrant` = today | settings/validation tests | one provider initialized in normal mode | config sprawl | remove env var |
| 6. pgvector adapter | First alternate backend (lowest infra risk: PG already present) | new `backends/pgvector.py`; `pyproject.toml` extras | Phases 4–5 | separate schema only (no change to existing tables) | full | contract suite vs pgvector; migration Qdrant→pgvector | 1024-dim/Cosine enforced; migration verified | index maintenance contention | switch back to qdrant |
| 7. Shared contract tests (full) | Parameterized suite across all implemented backends | new `tests/backends/*`; compose test profiles | Phases 5–6 | none | full | suite itself | green on qdrant+pgvector | flaky cross-backend tests | isolate per provider |
| 8. Migration tooling | §G steps as operator tool; resume support | new migration module; PG progress record (approval §L) | Phases 6–7 | new progress table (separate approval) | additive | resume/partial-failure tests | resumable, idempotent, verified cutover | interrupted transfers | re-run idempotently |
| 9. LanceDB adapter | Embedded option | new `backends/lancedb.py`; extras | Phases 7–8 | none | full | contract suite | concurrency limits documented | embedded write model | remove backend |
| 10. MongoDB adapter | Atlas/self-managed option | new `backends/mongodb.py`; extras | Phases 7–8 | none | full | contract suite | availability matrix documented | Atlas-only features | remove backend |
| 11. Redis adapter | Isolated Redis 8 instance only | new `backends/redis.py`; compose profile | Phases 7–8 | none | full | contract + persistence tests | RAM/persistence semantics documented | memory residency | remove backend |
| 12. Vespa adapter | Heaviest option, last unless required | new `backends/vespa.py`; compose profile | Phases 7–8 | none | full | contract suite | proportionality re-checked | operational complexity | remove backend |
| 13. Provider-specific integration tests | Capability-specific + recovery tests | new tests | Phases 9–12 | none | full | per-provider suites | declared capabilities verified | — | — |
| 14. Benchmarking | §H.4 executed on dev hardware | benchmark scripts (new, non-runtime) | Phases 6–12 | none | full | — | measured results, no universal winner | hardware variance | re-run |
| 15. Documentation and operations | Runbooks, ops docs | docs only | all | none | full | — | operator can migrate and switch back | — | — |

Mandatory vs optional: Phases 2–8 are the mandatory core (interface, Qdrant extraction,
factory, pgvector, contract tests, migration tooling). Phases 9–12 are optional per
provider need. Phase 14 is optional but required before any capacity claims.

Do not bundle unrelated improvements: no pipeline changes, no MCP surface changes, no
incremental-indexing stage work inside these phases.

## K. Risk assessment [recommendation]

| Risk | Likelihood | Impact | Mitigation |
| --- | --- | --- | --- |
| Adapter extraction changes Qdrant behavior | Medium | High | Phase 4 pins behavior with existing tests; no semantic edits |
| Backend lacks required filtering/CRUD semantics | Medium | High | Capability model + explicit `CapabilityError`; contract suite gates adoption |
| Migration loses historical/shared chunks | Low | High | §G step 9: migrate all points; PG-authoritative verification |
| Re-embedding performed unnecessarily (cost) | Medium | Medium | §G step 3: transfer-first; re-embed only on model/dimension change |
| Redis vector backend memory pressure | Medium | Medium | Isolated instance, documented RAM residency, persistence vs RAM distinction (§I) |
| pgvector index maintenance contends with metadata workload | Medium | Medium | Separate schema/lifecycle (§F.4); benchmark phase |
| Embedded backend (LanceDB) concurrency limits | Medium | Medium | Document single-writer constraint; contract tests |
| Atlas-only features assumed for self-managed MongoDB | Medium | Medium | Availability matrix (§D/§I); no Atlas-only claims |
| Scope creep into incremental-indexing stages | Low | Medium | Roadmap bundling rule; separate approvals (§L) |
| Benchmark claims without execution | Low | Medium | §H.4: no results claimed until run |

## L. Explicit owner decisions required [recommendation]

| ID | Decision | Proposed answer |
| --- | --- | --- |
| MB-1 | Approve the common interface + capability model (§C) as the contract baseline | Approve |
| MB-2 | Approve Qdrant adapter extraction with behavior preservation (Phase 4) | Approve |
| MB-3 | Approve `VECTOR_BACKEND` configuration with `qdrant` default (normal mode) | Approve |
| MB-4 | Approve pgvector as first alternate backend, separate schema/lifecycle (§F.4) | Approve |
| MB-5 | Approve migration-progress record schema (new table) for resumable migration (§G.10) | Approve with separate migration review (mirrors OD-7) |
| MB-6 | Approve isolated Redis deployment if Redis backend is selected (§E.4) | Approve |
| MB-7 | Approve benchmark execution on dev hardware before capacity claims (§H.4) | Approve |
| MB-8 | Which optional backends are actually wanted (LanceDB/MongoDB/Vespa/Redis) — or defer all | Defer until a demonstrated requirement exists |
| MB-9 | Confirm OD-9 remains deferred: no `run_id` payload for any backend at this stage | Keep deferred |

No decision beyond these nine is inferred. This assessment does not supersede or amend
Revision 4.3 owner decisions; the multi-backend workstream proceeds independently of
Stages 0–4.

---
