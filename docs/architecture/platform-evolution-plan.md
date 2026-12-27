# Code Memory Platform Evolution Plan

**Status:** Design proposal — no implementation, no runtime changes.
**Date:** 2026-12-21
**Revision 2 (2026-12-21):** baseline `611c3a6e9cb22aac6f7e15bf5e0e599414582b3f`. Architecture-correction
pass: clarifies the canonical application contract versus OpenAPI/Protobuf transport roles (§7.4);
records the three independent Dashboard communication boundaries (§5.2, §7.5); replaces the broad
Incremental Stage 0 dependency with capability-level precision (§5.4, §8). PD-6 remains **Deferred**; no
owner-decision status changed. Documentation-only.
**Scope:** Architecture evolution for an independent Dashboard, an independent Rust Core, semantic
chunking, async/incremental indexing, retrieval efficiency, multiple providers, identity/tenancy,
deployment bundles, multi-user/multi-branch operation, and optional multi-Core orchestration.
**Companion:** [platform-evolution-owner-decisions.md](platform-evolution-owner-decisions.md) —
individually answerable decisions, roadmap matrix, and explicit conflicts. This plan proposes; it
does not approve.

---

## 1. Purpose and boundaries

This document describes a *target architecture* and the *path* to it. It is documentation only.
Nothing in this plan modifies application source, tests, dependencies, migrations, schemas, Docker/
Compose files, the database, the vector store, Kilo settings, the multi-backend assessment, the
incremental-indexing plan, or any existing owner decision.

The plan must be read together with the binding contracts it inherits:

- **ADR-001** — embedding-model changes require full re-embedding ("never vector migration").
- **ADR-002** — exactly three Qdrant collections (`code_chunks`, `agent_memories`,
  `documentation_chunks`) with payload-based isolation.
- **ADR-003** — application-generated UUIDv7 ids are the Qdrant point ids.
- **ADR-004 / OQ-11** — `canonical_key` (`host/org/repo`) repository identity, globally unique,
  one remote repository belongs to exactly one project (owner-approved 2026-12-16).
- **ADR-005 / OQ-4** — row-level logical isolation; physical separation only if compliance requires.
- **ADR-006** — explicit Alembic migrations; the service verifies the pinned revision and never
  auto-applies.
- **Incremental-indexing plan, Revision 4.3** — OD-1…OD-8 APPROVED, OD-9 DEFERRED; Stage 0/1
  boundaries; §7.6 three-condition deletion rule.
- **Multi-backend assessment + owner-decision review** — MBR-01…MBR-11 Proposed; UQ-1…UQ-11 open;
  six-provider scope (Qdrant, LanceDB, Vespa, PostgreSQL/pgvector, MongoDB Vector Search,
  Redis 8 Search).

Where this plan and those documents disagree, the disagreement is recorded explicitly in §10 and
the owner-decisions document, never silently resolved.

---

## 2. Verified current architecture (baseline)

Facts below were verified against the repository on 2026-12-21 (git `main` @ `cbd9dc0`, clean tree;
the earlier baseline `1ddb116` cited here was superseded by `db1cd64` and `bbd3396`, both of which
are documentation-only commits that add no runtime behaviour). The vector-backend abstraction was
subsequently introduced in `7df73fc` and hardened in `d8ea78e`, both of which add runtime behaviour;
see vector-backend-compatibility-and-tuning.md §8. The Rust Core was subsequently built up through
Stage C in `93c9261` (Stage B), `23cfdec` (Stage C foundation), `1602a42` (Stage C implementation),
and `cbd9dc0` (Stage C documentation); see rust-core-stage-c-notes.md.

The canonical consolidated statement of the approved service, transport, reactive, and UI
architecture is
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md).

### 2.1 Services

| Component | Status | Evidence |
| --- | --- | --- |
| FastMCP server, 10 tools | Implemented | `services/code-memory/src/code_memory/mcp_server.py` |
| PostgreSQL metadata store, 8 tables | Implemented | `db_models/registry.py`, `alembic/versions/0001_baseline.py` |
| Schema compatibility gate (pinned `0001_baseline`, fail-closed) | Implemented | `database/schema.py`, `application.py` |
| Project/repository/branch registry services | Implemented | `registry/*.py` |
| Indexing pipeline (discovery → line-window chunking → embed → persist → sync) | Implemented | `indexing/*`, `repository_indexer.py` |
| PG-first write path into Qqrant (embed → upsert, failure marking, mirrored delete) | Implemented | `sync/writepath.py` |
| Qdrant collection bootstrap (3 collections, 1024 dims, Cosine, payload indexes) | Implemented | `sync/collections.py` |
| Qdrant reconciler (Scope A/B skeleton) | **Partial** — implemented, unwired (`reconcile_interval_seconds=0`), not §7.6-equivalent | `sync/reconcile.py` |
| Retrieval (Qdrant filter → PG hydration re-check) | Implemented | `retrieval/search.py` |
| Agent-memory and documentation pipelines | Implemented at service layer, **not exposed via MCP** | `memory/service.py`, `documentation/*` |
| Unsloth embedding provider (OpenAI-compatible, 1024 dims) | Implemented | `embeddings/unsloth.py`, `config/settings.py` |
| Docker Compose stack (code-memory, postgres:19-alpine, redis:8-alpine, qdrant:latest, unsloth GPU) | Implemented | `compose.yaml` |
| Rust Core domain services (registry, runs, chunks, sync, indexing, search, reconcile) | Implemented — Stage C | `services/code-memory-rs/src/` |
| Rust Core HTTP/JSON surface (Axum, 8 route registrations / 10 method endpoints, health/live+ready) | Implemented — HTTP only | `services/code-memory-rs/src/transport/rest/`, `src/main.rs` |
| Rust Core gRPC surface (Tonic/Protobuf) | **Not implemented** — no `tonic`/`prost` dependency | `services/code-memory-rs/Cargo.toml` |
| Rust Core shared application layer | **Implemented** — P4a; thin REST handlers over a transport-independent `ApplicationService` (PD-27) | `services/code-memory-rs/src/application/`, `src/transport/rest/` |
| Rust Core durable async jobs and event streaming | **Not implemented** — indexing awaits inline | `services/code-memory-rs/src/application/service.rs` (`index_repository`) |
| Rust Core reconciliation (non-destructive, backfill only) | Implemented — no deletes | `services/code-memory-rs/src/reconcile.rs` |
| Dashboard (Dioxus UI + Rust BFF) | **Not implemented** — `services/dashboard` absent | §5.2, PD-29 |

### 2.2 MCP tool surface (10 tools)

`stack_info`, `embedding_diagnostic`, `project_create`, `project_list`, `project_get`,
`repository_register`, `repository_list`, `repository_get`, `repository_index`, `code_search`.
Plus custom routes `/health/live` and `/health/ready`. Transport: Streamable HTTP on
`0.0.0.0:8000` (`MCP_HOST`/`MCP_PORT`). No authN/authZ: caller-asserted project identity only
(ownership doc Layer 1; OQ-1 open).

### 2.3 Notable baseline facts relevant to this plan

1. **`tree-sitter-language-pack>=0.10` is a declared dependency but unused** in `src/` and
   `tests/`. The current chunker is pure line-window (`indexing/chunker.py`,
   `DEFAULT_CHUNK_LINES=80`, `MAX_CHUNKS_PER_FILE=200`, `CHUNK_KIND="file"`). The dependency is
   pre-positioned for semantic chunking (§5.3).
2. **PostgreSQL holds no vectors.** `code_chunks` has no vector column; vectors live only in
   Qdrant (assessment §A.4).
3. **Embedding abstraction already exists** (`embeddings/base.py` `EmbeddingProvider` ABC:
   `model`, `dimensions`, `embed`, `check`, `close`). Multiple providers (§5.6) extend this, not
   replace it.
4. **`EmbeddingProvider` is provider-agnostic but the settings pin one provider**
   (`EMBEDDING_BASE_URL`, `EMBEDDING_MODEL=unsloth/Qwen3-Embedding-0.6B`,
   `REQUIRED_EMBEDDING_DIMENSIONS=1024`).
5. **`services/code-memory-rs` exists** (Stage C implemented) and serves HTTP/JSON over Axum.
   **`services/dashboard` does not exist** and remains new. The Rust Core has no gRPC surface, no
   shared application layer, and synchronous indexing inside the HTTP request. See §5.1 and
   [application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md).
6. **Incremental-indexing Stages 0–4 are design-only.** No `active_run_id` column, no Stage 0
   migration executed.
7. **Redis is used only as a cache/queue in the current stack**; no Sentinel topology exists in
   the repo. A Redis 8 Search backend (if built) is an independent deployment.
8. **`compose.gpu.yaml` is a 35-byte fragment** adding `gpus: all` to unsloth. Deployment bundles
   (§5.8) formalize what exists ad hoc.

---

## 3. Design principles

1. **Additive, never destructive.** New components are added alongside the existing Python Core;
   nothing existing is rewritten or removed by this plan.
2. **Contracts are inherited, not reinvented.** Every component honours ADR-001…ADR-006, the
   Rev 4.3 incremental plan, and the multi-backend MBR/UQ register.
3. **PostgreSQL remains authoritative** for ownership, provenance, snapshot membership, and
   content; vector stores are derived state.
4. **The Python Core stays the reference implementation.** The Rust Core (§5.1) is a performance/
   concurrency path, not a second source of truth.
5. **Every owner decision is individually answerable.** No bundled approvals.

---

## 4. Target architecture overview

```mermaid
graph TB
    subgraph Clients
        IDE[IDE / Kilo / MCP clients]
        WEB[Browser users]
    end

    subgraph Edge
        GW[API Gateway / Reverse Proxy]
    end

    subgraph Dashboard["services/dashboard (NEW)"]
        DASHUI[Dioxus UI - PD-29]
        DASHBFF[Rust BFF - framework-independent]
    end

    subgraph CorePython["services/code-memory (EXISTING Python Core)"]
        MCP[MCP server, 10 tools]
        IDX[Indexing pipeline]
        RET[Retrieval]
        MEM[Memory / Documentation services]
    end

    subgraph CoreRust["services/code-memory-rs (Rust Core)"]
        RREST[REST/JSON - Axum - implemented]
        RPC[gRPC/Protobuf - Tonic - PD-26]
        APP[Shared application layer - PD-27]
        RSVC[Domain services - Stage C]
        RPROV[Provider adapters]
    end

    subgraph Stores
        PG[(PostgreSQL - authoritative)]
        QDRANT[(Qdrant - primary vector)]
        ALT[(Alt vector backend - MBR)]
        REDIS[(Redis cache)]
    end

    subgraph Embed
        UNSLOTH[Unsloth embeddings]
        VOYAGE[Voyage AI embeddings]
    end

    IDE --> GW
    WEB --> GW
    GW --> DASHUI
    GW --> MCP
    DASHUI --> DASHBFF
    DASHBFF -->|REST JSON| RREST
    DASHBFF -->|gRPC Protobuf| RPC
    RREST --> APP
    RPC --> APP
    APP --> RSVC
    MCP --> IDX
    MCP --> RET
    MCP --> MEM
    IDX --> PG
    IDX --> QDRANT
    RET --> QDRANT
    RET --> PG
    MEM --> PG
    MEM --> QDRANT
    RSVC --> PG
    RSVC --> QDRANT
    RSVC --> ALT
    RSVC --> RPROV
    RPROV --> UNSLOTH
    RPROV --> VOYAGE
    MCP --> REDIS
    RSVC -.check-only.-> REDIS
    APP -.SSE / gRPC stream.-> DASHBFF
```

**Boundary rules:**

- The Dashboard never writes PostgreSQL directly; it goes through the Core(s).
- The Rust Core never owns schema; migrations stay in the Python Alembic baseline (ADR-006).
- Both Cores share the same PostgreSQL and the same primary vector collection set (ADR-002).
- REST and gRPC are two interfaces to one application layer (PD-27); no transport type reaches the
  domain services, and neither transport duplicates business logic.
- Durable job state lives in PostgreSQL, not in an in-memory channel or Redis notification (PD-28).
- The Rust Core's Redis access remains check-only (TCP reachability probe); it never reads or writes Redis.
- Embedding providers are pluggable behind `EmbeddingProvider`; the active provider is a
  deployment-time choice, not a per-request choice (preserves ADR-001).

---

## 5. Component specifications

### 5.1 Independent Rust Core (`services/code-memory-rs`)

**Purpose.** A performance- and concurrency-oriented worker for indexing and retrieval, sharing the
existing PostgreSQL store and Qdrant collections. It does **not** replace the Python Core; it
runs alongside it (multi-Core orchestration, §5.10).

**Proposed responsibilities:**

- High-throughput chunk embedding dispatch and Qdrant upsert (the hot path today bounded by
  `INDEXING_WORKERS=1`).
- Incremental-indexing execution per Rev 4.3 (Stage 1+), using PG-authoritative snapshot
  membership (§5.4).
- Provider adapters for vector backends beyond Qdrant (MBR-01…MBR-11) behind a
  `VectorBackend` trait mirroring the assessment's §B module table.
- Retrieval fan-out: parallel query embedding + multi-collection search, with PG hydration
  re-check identical to `retrieval/search.py`.

**What it must NOT do:**

- Own migrations or schema (ADR-006).
- Introduce a second canonical identity scheme (ADR-004 / OQ-11 unchanged).
- Change the three-collection contract (ADR-002) unless the owner approves MBR decisions.
- Decide embedding model per request (ADR-001).

**Interface (PD-26, approved).** The Rust Core exposes **two first-class interfaces** over one
application contract:

- **REST/JSON over Axum** — implemented. Route registration lives in
  `transport::rest::router` (`src/transport/rest/mod.rs`); handlers in
  `src/transport/rest/handlers.rs`; 8 route
  registrations covering 10
  method endpoints, `/health/live` and
  `/health/ready`. JSON payloads, structured error responses, HTTP status mapping documented in
  [application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md) §7.3.
- **gRPC/Protobuf over Tonic** — approved, **not implemented**. No `tonic`, `prost`, `futures`, or
  `tokio-stream` dependency today; Axum is built with `http1` only, so gRPC requires HTTP/2 and
  cannot be served by the current Axum configuration.

Both interfaces invoke the **same application layer** (PD-27), which sits above the domain services in
`src/registry.rs`, `src/runs.rs`, `src/chunks.rs`, `src/sync.rs`, `src/indexing.rs`, `src/search.rs`,
and `src/reconcile.rs`. The shared application layer now exists (P4a): `src/application/service.rs`
owns the use cases, maps domain results into transport-independent result contracts in
`src/application/results.rs`, and the REST handlers are thin adapters over it. The gRPC adapter (P4c)
invokes the same `ApplicationService` and the same result contracts.

The MCP tool surface remains in the Python Core; the Rust Core is invisible to MCP clients. Parity is
behavioural (PD-14), enforced through shared conformance fixtures, not transport-level equivalence.
`stack_info` and `embedding_diagnostic` have no Rust equivalent.

**Open decision:** whether the Rust Core is introduced at all, and if so whether it is
performance-only or eventually supersedes the Python indexing path. See owner-decisions PD-1.

### 5.2 Independent Dashboard (`services/dashboard`)

**Purpose.** A user-facing web surface for projects, repositories, indexing runs, search, memory,
and documentation — plus operational visibility (health, schema state, reconciliation status).

**Approved stack (PD-29).** Independent service directory with:

- **Dioxus (Rust) strictly for the UI**, with Dioxus **Fullstack** approved for the web deployment.
  No Leptos, React, or Vue in the Dashboard. Dioxus server functions may serve UI-specific
  interactions but must not be the sole interface to Dashboard capabilities.
- **A framework-independent Rust backend (BFF)** whose application layer and public API stay
  decoupled from Dioxus. It consumes Core capabilities over **REST/JSON and gRPC/Protobuf** (PD-26),
  not through Dioxus server functions alone.
- **No direct PostgreSQL access from the frontend.**

**Three independent communication boundaries (PD-29).** The Dashboard has three boundaries that must not
be conflated — see §10.2 of
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md)
for the full specification and the ten mandatory rules:

1. **Dashboard UI ⇄ Dashboard server** — Dioxus Fullstack for UI-specific server interactions. Server
   functions are an implementation mechanism, not the sole definition of Dashboard capabilities.
2. **External clients ⇄ Dashboard** — framework-independent REST/JSON and gRPC/Protobuf, consumable
   **without Dioxus**. A Leptos client, or any other HTTP/gRPC client, must not require Dioxus
   server-function compatibility.
3. **Dashboard backend ⇄ Core services** — REST/JSON and gRPC/Protobuf with appropriate streaming, via
   service interfaces only; no direct Core PostgreSQL table or vector-collection access.

Leptos may consume the Dashboard's REST/JSON as an **external web client**. This does not introduce
Leptos into the Dashboard application, and does not require the Dioxus UI to use REST where Dioxus
Fullstack is the more suitable mechanism.

Dashboard backend requirements: framework-independent application layer; REST/JSON interface;
gRPC/Protobuf interface; Dioxus Fullstack UI integration; Core connection registry; health-check
scheduler; configuration validation and persistence; authentication boundary; bounded asynchronous
operations.

Versions are **verified, not pinned**: confirm the latest stable releases from official Dioxus release
information and crates.io before implementation, prefer the latest stable framework release, and avoid
alpha/beta/RC as the production baseline without explicit owner approval. Verified at 2026-12-21:
`dioxus` max stable 0.7.10, `dioxus-cli` max stable 0.7.12 (0.8.x is alpha-only).

**Relationship to the existing service.** The Dashboard is a *control plane*, not a proxy and not
a fork. It is a genuinely independent service that:

- **owns its own configuration persistence** — provider endpoints, credentials, tuning profiles,
  and registration state are stored by the Dashboard itself, not read from the Core's environment;
- **connects to multiple Cores** — a single Dashboard may drive several Python Cores and/or Rust
  Cores simultaneously, each with its own backend selection;
- **connects to its own databases and providers** — the Dashboard holds its own PostgreSQL (or
  equivalent) connection and its own provider connections, so it does not inherit the Core's
  `Settings`;
- **registers and removes Cores dynamically** — a Core is added or removed at runtime without
  restarting the Dashboard;
- **validates before applying, and replaces safely at runtime** — a configuration change is checked
  against the target Core's declared capabilities before it is applied, and a rejected change leaves
  the previous configuration in effect (no partial application);
- **reports distinct health states** — liveness, connectivity, readiness, and functional health are
  four separate signals, never collapsed into one indicator;
- **degrades when Cores are down** — the Dashboard stays up and usable when one or more Cores are
  unreachable, showing the affected Core as degraded rather than failing the whole surface.

**Agents do not need the Dashboard.** Indexing, retrieval, memory, and documentation operations run
directly against a Core. The Dashboard is an operational and user-facing surface over Cores; it is
not a runtime dependency of agent traffic. A Core therefore remains fully functional with the
Dashboard stopped, and the Dashboard remains functional (in degraded mode) with a Core stopped.

**AuthN dependency.** The Dashboard needs an authentication layer because OQ-1 (session
authentication) is open and today every operation trusts a caller-asserted `project_id`. The
Dashboard cannot ship user accounts without resolving OQ-1. See owner-decisions PD-4.

**Open decision:** Dashboard authentication model and whether the Dashboard is user-facing
(team-facing) or operator-facing (admin). See owner-decisions PD-3, PD-4.

**Open question (PD-26 prerequisite):** Dashboard authentication does **not** automatically
authenticate Dashboard→Core calls. The Core service-to-service trust boundary is unresolved — whether
initial service authentication uses scoped API keys, service tokens, mTLS, or another mechanism. See
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md) §9.3.

### 5.3 Semantic chunking

**Current state.** Pure line-window chunking (`indexing/chunker.py`), 80 lines, cap 200/file,
`CHUNK_KIND="file"`, embed text prefixed with a `file:start-end` location header. Deterministic:
same commit → same chunks → stable reconciliation.

**Proposal.** Introduce symbol-aware semantic chunking using the already-declared
`tree-sitter-language-pack` dependency, across a parser family rather than a single chunker:

- **Tree-sitter parsers** for source files: split on top-level and nested symbols — functions,
  classes, methods, traits, and interfaces — so a chunk carries one coherent symbol rather than an
  arbitrary line window.
- **A dedicated Markdown parser** for documentation: headings and structure define boundaries;
  line-window chunking is a poor fit for prose documents.
- **Structured-document parsers** where a format justifies one (for example a manifest or config
  format with real structure), only when the format's structure carries meaning that line windows
  would destroy.
- **Line-window fallback** preserved exactly as today for anything the parser family cannot handle,
  so the existing behaviour remains reachable and the migration is incremental.
- **Configurable parser and chunking profiles**: a deployment selects a parser family and chunking
  profile; the selection is a configuration value, not a code path chosen per file.
- **Deterministic output with version metadata.** Chunk boundaries derive from content plus grammar,
  never from runtime state, so re-indexing the same commit reproduces the same chunks
  (data-model.md §5). Every chunk records the **parser identity and grammar version** that produced
  it, so a chunk's provenance survives a parser upgrade and a re-embedding event can be scoped to
  the chunks affected by a specific grammar change.
- Keep `CHUNK_KIND` extensible: `"file"` (today) vs `"symbol"` (new). Retrieval does not change;
  only chunk granularity does.
- Preserve the determinism invariant: chunk boundaries derive from content + grammar, never from
  runtime state, so re-indexing the same commit reproduces the same chunks (data-model.md §5).
- Preserve byte-exact `content` per chunk so the SHA-256 `content_hash` stays verifiable
  (uuid-qdrant-contract.md §3 step 2).
- Keep `CHUNK_KIND` extensible: `"file"` (today) vs `"symbol"` (new). Retrieval does not change;
  only chunk granularity does.

**Constraint inherited.** ADR-001: changing the chunking strategy changes embeddings, so a
chunker upgrade is a **re-embedding event**, not an in-place migration. This must be an owner-
approved phase, not a silent default. See owner-decisions PD-5.

**Open decision:** adopt semantic chunking now or after incremental-indexing Stage 1. See
owner-decisions PD-5.

### 5.4 Async / incremental indexing integration

The incremental-indexing plan (Revision 4.3) is the authoritative design and is **not modified**
here. This plan only describes how the new components *use* it.

- **Stage 0 (read-only)** stays as designed: snapshot eligibility (§3.4), failed-never-succeeded
  activation (§3.6), explicit activation (§3.7), no `active_run_id` column yet.
- **Stage 1** introduces the active-snapshot pointer and membership tables; the Rust Core (§5.1)
  is the natural executor for Git-ancestry incremental indexing (§4.5) because it can run
  `git merge-base --is-ancestor` checks and parallel embed dispatch without the Python GIL
  constraint.
- **§7.6 three-condition deletion rule** (id absent from expected set **and** no `code_chunks`
  row **and** payload scope matches) is implemented in the Rust Core reconciler and replaces the
  unwired `sync/reconcile.py` skeleton at Stage 1. The skeleton is not deleted; it is superseded.
- **OD-1…OD-8** binding decisions carry over unchanged. OD-9 (no Qdrant `run_id` payload field)
  remains DEFERRED.
- **Watchers are hints, not authority.** A filesystem watcher may trigger re-evaluation of a path,
  but the authoritative decision to re-index comes from a Git snapshot plus content-hash
  reconciliation. A watcher event alone never changes an active snapshot, never deletes a chunk, and
  never activates a run; it only asks the reconciliation path to look again. This keeps incremental
  indexing correct across missed events, restarts, and out-of-order notifications.

**Dependency classification (capability-level).** Incremental Stage 0 migration needs its own owner
approval (OD-7; PD-6 **Deferred**). It does **not** gate all Rust Core work. Only capabilities that
actually consume snapshot state depend on it:

**Not required by Stage 0:**

- the shared Rust application layer (PD-27);
- REST/JSON/OpenAPI contract hardening (PD-26);
- the gRPC/Tonic transport (PD-26);
- REST/gRPC cross-transport conformance (PD-26, PD-27);
- the Dashboard implementation (PD-3, PD-29), including the multi-Core registry;
- a basic durable asynchronous job architecture (PD-28) — job submission, leases, cancellation, and
  observable progress do not require snapshot state.

**Required by Stage 0:**

- **active-snapshot selection** — choosing which snapshot is active;
- **Stage 0 reconciliation and activation** — the reconciliation/activation path that reads and updates
  snapshot membership.

**Separately authorized, not implied by Stage 0:**

- A **new durable job/event schema** requires its own migration authorization under ADR-006, distinct
  from the Stage 0 migration. Approving PD-28 authorizes the job model; it does not authorize a schema
  change by itself.
- **SSE and gRPC streaming** depend on whichever durable event/job capabilities are selected, not on
  Stage 0.
- **Destructive reconciliation** is governed by the exact approved §7.6 three-condition rule **plus** the
  relevant implementation authorization; it is not implied by the existence of Stage 0.

Genuine dependencies that remain:

- REST and gRPC adapters require the **shared application layer** (PD-27).
- **Dashboard Core integration** requires **Core service interfaces** (PD-26).
- **Durable replay** requires a **durable job/event design** (PD-28).
- **Active-snapshot selection** is gated by **Stage 0**.

See `application-transport-and-reactive-event-architecture.md` §14 for the capability-level
dependency map, and §8 below for the revised phase table.

### 5.4.1 Durable asynchronous indexing

**Current state.** Indexing is synchronous within the request: `repository_index` runs discovery,
chunking, embedding, persistence, and vector sync inline and returns the result. There is no job
queue, no worker pool, and no durable record of in-flight or failed jobs. `INDEXING_WORKERS=1` is a
configured value; it does not by itself demonstrate that the GIL is the bottleneck.

**Proposal.** Indexing becomes a durable, asynchronous job with the following obligations:

- **PostgreSQL is the durable job-state store.** Job state (queued, running, succeeded, failed,
  cancelled) lives in PostgreSQL, transactionally, alongside the existing metadata. A job survives a
  Core restart because its state was committed before the work ran.
- **Redis is a signal and coordination layer only.** It may carry wake-up notifications and lease
  hints, but it is **never the sole durable job-state store**: if Redis is lost, jobs are recoverable
  from PostgreSQL. This keeps the existing Redis role (cache/coordination) intact and avoids making
  the durable record volatile.
- **Bounded workers with backpressure.** A fixed worker count consumes jobs; when the queue exceeds
  its bound, producers are slowed or rejected rather than allowed to grow unbounded memory.
- **Parallelism across stages, not within one stage.** Discovery, parsing, embedding, and vector
  writes are pipelined so that different jobs occupy different stages concurrently. Within a single
  job the ordering constraints still hold (PG-first writes, ADR-002 collection pinning).
- **Leases.** A running job holds a lease; an expired lease allows another worker to reclaim the job,
  so a crashed worker does not orphan work.
- **Retry, cancellation, and recovery.** Retries are bounded and idempotent (UUIDv7 chunk ids make
  re-transfer safe); cancellation is explicit; recovery re-enumerates unfinished jobs from
  PostgreSQL at startup.
- **Progress reporting.** Job progress is observable through the same operational surface as health,
  so an operator can see a stalled job without reading logs.

**Constraint.** The MCP tool surface is extended additively (§7.1); existing synchronous behaviour
remains available so current clients are not broken by the change.

**Open decision:** whether durable async indexing lands before or after the Rust Core. See
owner-decisions PD-2.

### 5.5 Retrieval efficiency

**Current state.** `retrieval/search.py`: embed query → Qdrant `query_points` with payload
`must` filters → resolve every UUID through PostgreSQL → drop out-of-scope hits.
`DEFAULT_SEARCH_LIMIT=10`, validated `1..MAX_SEARCH_LIMIT`. No implicit cross-project fallback.

**Proposal (additive, no contract change):**

- **Search controls.** Add explicit, validated controls: a **minimum score** threshold, an explicit
  **result count**, **per-file and per-symbol limits** so one file cannot dominate a result set, a
  **maximum context/snippet token budget** for the assembled result, and **parent-context expansion**
  so a matched child chunk can be returned together with its enclosing symbol or heading. Each
  control is bounded and validated at the same layer as the existing limit validation.
- **Active-snapshot-only default.** Ordinary search returns hits from the active snapshot only;
  historical chunks remain stored and retrievable by explicit request, never silently mixed in. This
  depends on Stage 0/Stage 1 existing (§5.4) and does not change today's behaviour.
- **Optional hybrid retrieval.** Lexical and dense retrieval may be combined when a backend declares
  hybrid capability (assessment §C.2 lists it as optional), with reranking applied afterwards.
  Hybrid is an extension capability, never a mandatory contract obligation, so a backend without it
  still serves ordinary dense search.
- **Query caching.** Cache query embeddings keyed by `(provider, model, query_text)` in Redis with
  a short TTL, to avoid re-embedding identical queries. Redis is already in the stack; this uses
  it as a cache only, never as a vector store.
- **Parallel multi-collection retrieval.** For cross-scope queries (future), fan out to the three
  collections concurrently and merge-ranked; today each search is single-collection.
- **PG hydration stays authoritative.** No change to the resolve-through-PG re-check; it is the
  isolation guarantee (ownership doc Layer 1–3).
- **Optional FTS.** OQ-7 proposes `tsvector`+GIN later; this plan keeps it as a future additive
  option, not a current change.

**Constraint.** Retrieval never falls back to another project's scope (ownership doc §Layer 1).
Any efficiency work must preserve that.

**Detailed design.** The full retrieval-efficiency, context-optimization, and token-reduction
architecture — multi-representation indexing, adaptive chunking, hierarchical summaries, the Context
Assembly Engine, tokenizer/budget adapters, cache architecture, async performance, memory separation,
and the benchmark suite — is specified in
[retrieval-efficiency-and-context-optimization.md](retrieval-efficiency-and-context-optimization.md).
That document proposes new owner decisions PD-18…PD-24 (all Proposed, none approved) and changes no
source, test, dependency, schema, migration, Compose file, vector-store data, or Git history.

### 5.6 Multiple providers

Five provider categories exist. This plan separates them; conflating them is the source of most
provider-config confusion.

| Category | Role | Today | Status |
| --- | --- | --- | --- |
| **Embedding** | Turns text into vectors | Unsloth (OpenAI-compatible, `unsloth/Qwen3-Embedding-0.6B`, 1024 dims) | Implemented |
| **Generation** | Turns prompts into text | none in Core | Not implemented |
| **Reranking** | Re-scores candidate hits | none in Core | Not implemented |
| **Vector storage** | Stores and searches vectors | Qdrant | Implemented |
| **Metadata databases** | Authoritative ownership/provenance | PostgreSQL | Implemented |

**Anthropic is a generation provider, not an embedding provider.** Anthropic exposes no embedding
API; it cannot satisfy the embedding category. Any discussion of "adding Anthropic" refers to
generation only. This is a standing constraint, not an open question.

**Embedding providers** (behind `EmbeddingProvider`, `embeddings/base.py`):

- Today: Unsloth (OpenAI-compatible, `unsloth/Qwen3-Embedding-0.6B`, 1024 dims).
- Proposed additions: **Voyage AI** (the embedding provider). Any new provider must expose 1024 dims
  or trigger an ADR-001 re-embedding event.
- Provider selection is deployment-time (`EMBEDDING_BASE_URL`/`EMBEDDING_MODEL`), never
  per-request, so ADR-001 holds.

**Generation and reranking providers** are new categories with no current implementation. They are
out of scope for the current slice and are recorded here so that provider configuration is not
modelled as a single "provider" abstraction covering all five categories.

**Vector backends** (per the multi-backend assessment, MBR-01…MBR-11 Proposed):

- Primary: Qdrant (existing).
- Proposed alternatives: LanceDB, Vespa, PostgreSQL/pgvector, MongoDB Vector Search,
  Redis 8 Search — six-provider scope retained.
- Each backend must honour ADR-002 (three logical collections), ADR-003 (UUIDv7 point ids), and
  the payload scope contract (uuid-qdrant-contract.md §2).
- **pgvector** would change ADR-002's "pgvector out of scope" rejection row — an explicit conflict
  recorded in §10 and owner-decisions.
- **Redis 8 Search** is AGPLv3; its licensing posture is an open MBR question. If built, it is an
  independent deployment; the existing Compose `redis:8-alpine` and the owner's external Sentinel
  infrastructure are not reused, modified, or reconfigured. No Sentinel topology exists in the repo.

**Open decisions:** which embedding providers to add, and which vector backends to pursue. See
owner-decisions PD-7, PD-8, and the MBR/UQ register.

### 5.7 Identity and tenancy model

**Identity (unchanged):** ADR-004 `canonical_key` (`host/org/repo`), globally unique
(OQ-11 owner-approved). Path is metadata. `local:` prefix reserved (OQ-9 local-only scheme open).

**Tenancy (unchanged today, extended in design):**

- ADR-005 / OQ-4: row-level logical isolation. Owner may escalate to per-project schemas only if
  compliance requires.
- Ownership layers 1–4 (ownership-and-isolation.md) are unchanged: caller-asserted context,
  Qdrant payload filters, DB constraints, tests.

**Multi-user extension (new):** Today there is no authN; `project_id` is caller-asserted. The
evolution adds an **identity layer** between the client and the Core:

- AuthN (session/token) binds the caller to an authenticated identity.
- AuthZ maps identity → permitted projects/repositories (the ownership lattice).
- This resolves OQ-1 (session scope cryptographic binding) and enables the Dashboard (§5.2) and
  multi-user operation (§5.9).

**Constraint:** the identity layer is additive; it does not change the eight-table schema or the
ownership lattice. It sits at the edge (gateway/dashboard), not inside the Core's data model.

### 5.8 Deployment bundles

**Current state.** `compose.yaml` (5 services) + `compose.gpu.yaml` (35-byte GPU fragment) +
`.env` + `setup.sh`. `setup.sh` writes `WORKSPACE_ROOT` as `${HOME}/.workspace`.

**Proposal.** Formalize deployment bundles as versioned, named configurations:

| Bundle | Contents | Purpose |
| --- | --- | --- |
| `bundle-minimal` | code-memory + postgres + qdrant (+ embedding provider URL) | Single-user local, no GPU |
| `bundle-gpu` | bundle-minimal + unsloth GPU (today's `compose.gpu.yaml`) | Local GPU embeddings |
| `bundle-team` | + dashboard + rust core + auth gateway | Multi-user team deployment |
| `bundle-prod` | + external PG/Qdrant, no compose volumes | Production, operator-managed stores |

Bundles are additive overlays on the existing Compose files; they do not replace them. Each bundle
declares which `.env` keys it requires (names only, no secrets in repo).

**Constraint:** bundles do not change the Redis independent-deployment rule (§5.6) or the
Sentinel-non-reuse rule.

### 5.8.1 Independent component deployment

Beyond bundles, each component is deployable on its own so a deployment can scale or replace one
component without redeploying the others:

| Component | Deployment unit | Depends on |
| --- | --- | --- |
| Dashboard | Its own service and its own database | Cores (optional — degraded mode when absent) |
| Python Core | Its own service | PostgreSQL, vector backend, embedding provider |
| Rust Core | Its own static binary | PostgreSQL, vector backend, embedding provider |
| Vector storage | Its own service or embedded library, per backend | — |
| Embedding provider | Its own service (or external endpoint) | — |

The Core is the only component that must be co-located with a vector backend under the current
design; the Dashboard and the two Cores are independently deployable, and storage and embedding
providers are independently replaceable behind their contracts.

### 5.8.2 Provider health, capability changes, and configuration versioning

**Provider health.** Every provider category reports health through the same four-signal model as
the Dashboard (§5.2): liveness, connectivity, readiness, and functional health. A provider that is
reachable but misconfigured (wrong dimensions, unsupported capability) reports a distinct state from
one that is unreachable, so an operator can distinguish "down" from "wrong".

**Capability changes affecting a running deployment.** A provider may change its declared
capabilities while a Core is running — a backend upgrade, a provider migration, or a configuration
edit. The Core must:

- **version its configuration** — every applied configuration carries a version, and the active
  version is recorded;
- **rollback** — a rejected or failed configuration change restores the previous version rather than
  leaving a half-applied state;
- **drain connections safely** — before a provider switch, in-flight work completes or is
  cancelled explicitly, and no request observes two provider configurations at once.

**Constraint.** Configuration versioning is additive to the existing startup-validated `Settings`
(PD-13). No provider change is applied without passing the target's declared capability check.

**Open decision:** when configuration versioning and rollback land relative to the Dashboard. See
owner-decisions PD-3, PD-13.

### 5.9 Multi-user / multi-branch operation

**Multi-user:** requires the identity layer (§5.7) and the Dashboard (§5.2). Until authN lands,
the system is single-tenant-by-convention (caller-asserted `project_id`).

**Multi-branch:** the current indexing pipeline records one named branch per run and rejects
detached HEAD (`repository_index` docstring; OD-4). Multiple branches per repository are already
supported at the data model (`repository_branches`). Multi-branch operation in the evolution means:

- Concurrent indexing of multiple branches of one repository (Rust Core parallelism, §5.1).
- Per-branch retrieval scope already exists (`code_search` accepts `branch`).
- Historical branch search (Rev 4.3 historical search) remains design-only.

**Constraint:** OD-4 (reject detached-HEAD indexing initially) and OD-5 (same-commit re-index is a
no-op unless forced) carry over.

### 5.10 Optional multi-Core orchestration

**Purpose.** Run the Python Core and the Rust Core together, each doing what it is best at:
Python for MCP surface + registry + memory/documentation; Rust for high-throughput indexing +
retrieval fan-out + non-Qdrant backends.

**Orchestration model:**

- A coordinator (in the gateway or a small orchestrator service) dispatches indexing/retrieval
  jobs to the appropriate Core.
- Both Cores share PostgreSQL and Qdrant; no Core owns schema.
- The MCP surface is unchanged; orchestration is invisible to clients.

**Open decision:** whether multi-Core orchestration is in scope for this evolution or a later
phase. See owner-decisions PD-2.

---

## 6. Data flows

### 6.1 Indexing flow (today → target)

```mermaid
sequenceDiagram
    participant C as MCP client
    participant P as Python Core
    participant R as Rust Core (new)
    participant PG as PostgreSQL
    participant V as Vector backend

    C->>P: repository_index(project, repo, branch)
    P->>PG: create run (authoritative)
    P->>P: discover + chunk (line-window today)
    P->>R: dispatch embed/upsert jobs (target)
    R->>V: upsert vectors (payload scope)
    R->>PG: mark sync result
    P->>PG: finalize run status
    Note over P,V: On vector failure: run=failed, rows intact (§7.6 reconciliation later)
```

### 6.2 Retrieval flow (unchanged contract)

```mermaid
sequenceDiagram
    participant C as MCP client
    participant P as Python Core
    participant V as Vector backend
    participant PG as PostgreSQL

    C->>P: code_search(project, query, scope)
    P->>P: embed query (provider)
    P->>V: query_points (must: scope filters)
    V-->>P: ranked UUIDs
    P->>PG: resolve + re-check scope
    PG-->>P: authoritative rows
    P-->>C: search results
```

### 6.3 Memory / documentation flow (service layer exists, MCP exposure pending)

`memory/service.py` and `documentation/*` are implemented and tested but not exposed via MCP tools.
The evolution exposes them through new MCP tools and the Dashboard, reusing the same
`QdrantSyncService` write path and the same three-collection contract.

---

## 7. API and provider contracts

### 7.1 MCP tool surface (existing, extended additively)

Existing 10 tools unchanged. Proposed additive tools (future phases, each owner-approved):

- `memory_create` / `memory_search` / `memory_sweep` (expose `memory/service.py`).
- `document_source_create` / `document_search` (expose `documentation/*`).
- `reconciliation_status` (expose reconciler state once wired).

### 7.2 Embedding provider contract (`embeddings/base.py`)

`EmbeddingProvider` ABC unchanged. New providers implement `model`, `dimensions`, `embed`,
`check`, `close`. Dimension must equal `REQUIRED_EMBEDDING_DIMENSIONS` (1024) or trigger ADR-001
re-embedding. Anthropic has no embedding API; Voyage AI is the embedding provider.

### 7.3 Vector backend contract (assessment §B)

Each backend implements the provider-independent reconciliation contract (Scope A/B, §7.6
semantics), payload scope fields (uuid-qdrant-contract.md §2), and UUIDv7 point ids (ADR-003).
The Rust Core's `VectorBackend` trait mirrors this.

### 7.4 Rust Core worker API (PD-26, PD-27)

The Rust Core exposes **one canonical application contract projected onto two transports**. The
canonical application contracts and the shared behavioral specification define what the system does;
OpenAPI describes the REST wire representation and Protobuf definitions describe the gRPC wire
representation. Neither transport specification is independently authoritative for application
behaviour (§7.1 of
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md)).

- **REST/JSON (Axum)** — implemented. Resource-oriented paths under a versioned prefix, cursor
  pagination, structured error responses with stable application codes, and HTTP status mapping
  documented in that document §7.3.
- **gRPC/Protobuf (Tonic)** — unary implemented (P4c). Tonic server over HTTP/2 serving the
  versioned `code_memory.v1` contract, mapped to the shared `ApplicationService`; streaming methods
  (P4f, dependent on P4e) with the same application commands, queries, events, and results; gRPC
  status mapping in §7.4 of that document.

Both transports bind to the **shared application layer** (PD-27): identical validation,
authorization, cancellation, and error semantics; transport-specific DTOs mapping to shared commands,
queries, and results; no transport type reaching the domain layer. The wire representations are not
required to be identical; the application semantics are. REST DTOs and Protobuf messages are transport
representations, not canonical domain or application models, and no business logic is duplicated between
the adapters.

Job operations (`index_job`, `retrieval_job`, `reconcile_job`) remain idempotent and PG-authoritative,
with no schema ownership. Durable asynchronous jobs and event subscriptions per PD-28 require schema
additions under ADR-006 and are not yet implemented; indexing is synchronous inside the HTTP request
today.

### 7.5 Dashboard-to-Core interface

The Dashboard backend consumes Core capabilities through REST/JSON and gRPC/Protobuf clients sharing
the same domain/application semantics, via **service interfaces** only — no direct Core PostgreSQL table
or vector-collection access. Dioxus server functions serve UI-specific interactions only and are never
the sole interface to Dashboard capabilities (PD-29).

The Dashboard has **three independent communication boundaries**, specified in §10.2 of
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md):

1. **Dashboard UI ⇄ Dashboard server** — Dioxus Fullstack for UI-specific interactions; server functions
   are an implementation mechanism, not the sole definition of capabilities.
2. **External clients ⇄ Dashboard** — framework-independent REST/JSON and gRPC/Protobuf, consumable
   without Dioxus; a Leptos or other HTTP/gRPC client must not require Dioxus server-function
   compatibility.
3. **Dashboard backend ⇄ Core services** — REST/JSON and gRPC/Protobuf with appropriate streaming; no
   direct Core data access.

The Dashboard is a control plane, not a proxy: agent traffic reaches Cores directly. The Dashboard
operates without any Core; Cores operate without the Dashboard.

---

## 8. Implementation phases

Phases are ordered by dependency. Each phase is **proposed**, not approved; each requires the
owner decisions listed.

| Phase | Name | Depends on | Owner decisions | Acceptance criteria |
| --- | --- | --- | --- | --- |
| **P0** | Identity/auth layer | — | PD-4 (OQ-1) | AuthN binds caller; AuthZ maps identity→projects; existing tools unchanged |
| **P1** | Dashboard (read-only) | P0 | PD-3, PD-4, **PD-29** | Dioxus UI over a framework-independent Rust BFF; Dashboard shows projects/repos/runs/search read-only; no direct PG; REST and gRPC available as explicit service interfaces |
| **P2** | Semantic chunking | — | PD-5 | tree-sitter symbol chunks; determinism preserved; ADR-001 re-embedding event approved |
| **P3** | Incremental Stage 0 | — | PD-6 (OD-7) | Stage 0 migration executed; read-only; no `active_run_id` yet |
| **P4** | Rust Core (perf path) | — | PD-1, PD-2, **PD-26**, **PD-27** | Rust worker executes embed/upsert fan-out; shared application layer above domain services; REST/JSON and gRPC/Protobuf both serve the same capabilities; Python Core unchanged in behavior. **Not gated by P3** — only active-snapshot selection and Stage 0 reconciliation/activation require Stage 0 |
| **P4a** | Shared application layer extraction | — | **PD-27** | Handlers are thin adapters; domain services accept application types only; behaviour-preserving refactor. Not gated by P3 |
| **P4b** | REST/JSON/OpenAPI contract hardening | P4a | **PD-26** | OpenAPI published; versioning, pagination, idempotency, and error mapping specified and tested. Not gated by P3 |
| **P4c** | Unary gRPC runtime (gRPC/Protobuf surface) | P4a | **PD-26** | Tonic server (and client where applicable to the approved Core API) over HTTP/2 serving the versioned `code_memory.v1` Protobuf contract; unary RPCs only, mapped to the shared `ApplicationService` with the same application semantics and stable error codes as REST. **No streaming RPC** — streaming, replay, and reconnection are P4f scope. Not gated by P3 |
| **P4d** | Cross-transport conformance | P4b, P4c | **PD-26**, **PD-27** | Same fixtures pass through both adapters; equivalent application semantics asserted. Not gated by P3 |
| **P4e** | Durable async jobs and event persistence | P4a | **PD-28** | Job/lease/cancellation/sequence/event schema under ADR-006; subscription disconnect does not cancel the job. **Requires its own migration authorization under ADR-006 — distinct from the Stage 0 migration.** Not gated by P3 |
| **P4f** | SSE and gRPC streaming with replay | P4e | **PD-28** | SSE and gRPC streaming with durable event replay and reconnection: per-job monotonic sequence; `Last-Event-ID` and gRPC resume; at-least-once with `(job_id, sequence)` deduplication; bounded channels with backpressure and cancellation boundaries. Depends on the separately authorized P4e durable job/event foundation. Not gated by P3 |
| **P5** | Incremental Stage 1 + reconciler §7.6 | **P3**, P4 | PD-6 | Active-snapshot pointer; §7.6 three-condition rule; skeleton superseded. **Gated by P3**: active-snapshot selection and Stage 0 reconciliation/activation require the Stage 0 migration |
| **P6** | Multiple providers | P2, P4 | PD-7, PD-8 | Voyage AI embedding provider; vector backend per MBR approval |
| **P7** | Multi-Core orchestration | P4, P5 | PD-2 | Coordinator dispatches jobs; MCP surface unchanged |
| **P8** | Deployment bundles | P1, P4 | PD-9 | Versioned bundles; additive overlays; `.env` names-only |

**Critical path (capability-level).** P0 → P1 (Dashboard needs auth). P4a → P4b/P4c → P4d → P4e → P4f
(transport and reactive stages depend on the shared application layer). P4a–P4f are **not gated by P3**;
only P5's active-snapshot selection and Stage 0 reconciliation/activation require the Stage 0 migration.
P3 and P4 therefore progress **partially independently**: the shared application layer, REST/JSON and
gRPC surfaces, cross-transport conformance, the Dashboard foundation, and a basic durable job
architecture may proceed without Stage 0. P2 (semantic chunking) is independent but triggers ADR-001
re-embedding. P4b and P4c are independent of each other once P4a lands and may proceed in parallel.

**Phase status.** P4 is **partially implemented**: the Rust Core exists with domain services and a
REST/JSON surface (Stage C), **P4a (shared application layer extraction) is implemented and
completed** — handlers are thin REST adapters over a transport-independent `ApplicationService`
(PD-27); every use case returns an application result contract from `src/application/results.rs`,
and the production route table is owned by `transport::rest::router` (also the router integration
tests serve; see `rust-core-stage-c-notes.md` §9 and the architecture doc §4.4) — and
**P4b (REST/JSON/OpenAPI contract hardening) is implemented and completed**: the REST wire contract
is specified by the hand-maintained OpenAPI 3.1 document
`services/code-memory-rs/openapi/code-memory-rest.openapi.json` and validated in both directions by
`tests/rest_contract.rs` (route-table parity, `$ref`/parameter resolution, documented error and
framework-rejection bodies, and a PG-gated success-schema drift test; a correction pass hardened the
suite to 11 tests, pinning the `text/plain`/dual-media-type declarations for framework rejections
against the actual Axum router — the OpenAPI document itself needed no change, the finding did not
reproduce). Error mapping is specified and tested; versioning, pagination, and idempotency remain
**specified-but-unimplemented** future-evolution rules (architecture doc §5.2–§5.4) — the current
surface has no URL version prefix, cursor pagination, or idempotency keys, and P4b deliberately
preserved the existing behaviour rather than adding them — and **P4c (gRPC/Protobuf surface) is
specified and its unary runtime is implemented**: the versioned wire contract exists at
`services/code-memory-rs/proto/code_memory/v1/`
(package `code_memory.v1`, 9 unary RPCs mirroring `ApplicationService`, structured error detail per
§7.4, validated by `tests/proto_contract.rs` with the system `protoc`), and a Tonic server serves
it over HTTP/2 from `services/code-memory-rs/src/transport/grpc/` (loopback-only,
`CORE_GRPC_HOST`/`CORE_GRPC_PORT`, defaults `127.0.0.1:8002`), mapped to the shared
`ApplicationService` with the deterministic §7.4 error projection; there is no streaming RPC —
streaming, replay, and reconnection remain P4f scope. A correction pass hardened
`tests/proto_contract.rs` to 12 tests — descriptor-level wire-identity pinning (field name, tag
number, cardinality, type, reserved-number/name reuse) and a deterministic gRPC error projection
that splits `Conflict` by stable error code into `ALREADY_EXISTS` (uniqueness) vs
`FAILED_PRECONDITION` (state), with the table pinned in both directions against the `.proto` header
and `src/application/errors.rs` (architecture doc §7.4, §15.6). **Phase boundary (corrected):** P4c is the **unary** gRPC runtime — Tonic
server/client over HTTP/2 against the versioned `code_memory.v1` contract, unary RPCs mapped to the
shared `ApplicationService` with the same application semantics and stable error codes as REST; it
does **not** include streaming. Streaming RPC, SSE, durable event replay, and reconnection are
**P4f** scope and depend on the separately authorized P4e durable job/event foundation; no streaming
implementation has moved into P4c. The standard gRPC Health Checking Protocol is
**deferred/unassigned**: it is distinct from the application-level `GetReadiness` RPC (part of the
P4c unary surface, mapping REST `GET /health/ready`), requires googleapis imports outside
`code_memory.v1`, and no phase has been authorized to implement it. **P4d (cross-transport
conformance) is implemented and completed**:
`services/code-memory-rs/tests/transport_conformance.rs` drives one shared fixture table through a
real Axum listener and a real Tonic listener backed by the same `ApplicationService`, asserting that
both transports report the same stable application error code, error category, and message and
differ only in transport status representation (HTTP status vs `tonic::Code`), plus readiness
equivalence and — gated on `CODE_MEMORY_TEST_DATABASE_URL` — not-found/conflict projection and a
successful cross-transport round trip. No production code, wire contract, Protobuf, OpenAPI, schema,
or dependency changed. **P4e–P4f are not started.** P1 is
**not started** (`services/dashboard` absent). Approving PD-26…PD-29 authorizes the architecture
only; each phase still requires its own implementation authorization. Approving PD-28 authorizes the
job model but does not by itself authorize the job/event schema migration, which requires separate
authorization under ADR-006. PD-6 remains **Deferred**.

---

## 9. Risks and alternatives

| Risk | Likelihood | Mitigation |
| --- | --- | --- |
| Two Cores diverge in behavior | Medium | Rust Core is performance-only; Python Core stays reference; contract tests shared |
| Dashboard exposes unauthenticated data | Medium | P0 auth layer before P1 Dashboard ships |
| Semantic chunking breaks reconciliation determinism | Low | Grammar-derived boundaries; same-commit → same-chunks invariant tested |
| ADR-001 re-embedding cost on provider/chunker change | Low | Batched, rate-limited backfill; owner-approved as explicit event |
| Multi-backend complexity exceeds need | Medium | Start with Qdrant only; add backends per MBR approval |
| Rust Core adoption is premature | Medium | PD-1 gates it; Python Core remains fully functional without it |

**Alternatives considered:**

- *Replace Python Core with Rust entirely* — rejected; additive is lower-risk and preserves the
  tested MCP surface.
- *Dashboard writes PG directly* — rejected; preserves PG-authoritative and Core boundary.
- *Per-request embedding provider* — rejected; violates ADR-001 determinism.
- *Semantic chunking without tree-sitter* — rejected; the dependency is already declared.

---

## 10. Explicit conflicts with existing documents

These are recorded, not resolved. Resolution lives in the owner-decisions document.

1. **ADR-002 "pgvector out of scope" vs pgvector as a proposed backend (§5.6).** The assessment
   proposes pgvector; ADR-002's rejected-alternatives row excludes it. Conflict requires owner
   decision (PD-8).
2. **ADR-001 full re-embedding vs semantic chunking (§5.3).** Changing chunking changes embeddings;
   ADR-001 says never migrate vectors. Adopting semantic chunking is a re-embedding event (PD-5).
3. **OQ-1 session authN deferred vs Dashboard needs auth (§5.2, §5.7).** The Dashboard cannot ship
   user accounts while OQ-1 is open. PD-4 resolves.
4. **OQ-4 logical isolation vs multi-user hard tenancy (§5.7, §5.9).** Multi-user operation may
   pressure physical separation. Owner decision required.
5. **Existing reconciler skeleton vs §7.6 contract (§5.4).** `sync/reconcile.py` is not
   §7.6-equivalent and is unwired. Stage 1 supersedes it; it is not deleted.
6. **ADR-004/OQ-11 global canonical uniqueness vs multi-Core identity (§5.1).** The Rust Core must
   not introduce a second identity scheme; OQ-11 holds across Cores.
7. **Compose Redis cache vs Redis 8 Search backend (§5.6).** The existing Compose Redis is a
   cache; a Redis 8 Search backend is an independent deployment. They are not the same instance.

---

## 11. What this plan does NOT do

- No application source or test changes.
- No new `services/dashboard` or `services/code-memory-rs` directories (design only).
- No dependency additions (tree-sitter is already declared).
- No migration or schema changes (Stage 0 migration is proposed, not executed).
- No database or vector-store content changes.
- No Docker/Compose/runtime changes.
- No indexing/re-indexing/reconciliation/migrations run.
- No Kilo settings changes.
- No changes to the multi-backend assessment, the incremental-indexing plan, or any existing
  owner decision.
- No staging, committing, or pushing.

---

*End of platform-evolution-plan.md*