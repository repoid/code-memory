# Code Memory — Application, Transport, and Reactive Event Architecture

**Status:** Architecture approved; implementation largely **not** started. This document is
**documentation-only**. No Rust source, Python source, dependency, schema, migration, container, or
runtime behaviour changed as part of producing it.

**Date:** 2026-12-21
**Baseline verified at authoring time:** git `main` @ `cbd9dc0e68beddf012fbf4fe144e4ff4549ea5f1`,
clean tree, no untracked files, `HEAD == origin/main`.

**Companions:**
- [platform-evolution-plan.md](platform-evolution-plan.md) — target architecture and phases.
- [platform-evolution-owner-decisions.md](platform-evolution-owner-decisions.md) — decision register.
- [rust-core-stage-c-notes.md](rust-core-stage-c-notes.md) — Stage C implementation facts.
- [provider-independent-execution-path-plan.md](provider-independent-execution-path-plan.md) — vector contract.
- [incremental-indexing-plan.md](incremental-indexing-plan.md) — OD register and §7.6 deletion rule.

---

## 1. Scope

This document consolidates the approved service, transport, reactive, and UI decisions into one
canonical architecture, and reconciles that architecture against what is actually implemented in
`services/code-memory-rs`.

It separates three things that are easy to conflate:

| Layer | Meaning in this document |
| --- | --- |
| **Approved** | The owner has decided. Binding. |
| **Recommended** | The author's suggestion. Not binding until approved. |
| **Open** | An unresolved question. Not decided. |

An approved decision here does **not** authorize implementation. Every stage in §12 still requires
its own implementation authorization.

---

## 2. Approved owner decisions

These are recorded in
[platform-evolution-owner-decisions.md](platform-evolution-owner-decisions.md) with the same IDs.

| Decision | Subject | Status |
| --- | --- | --- |
| **PD-26** | First-class REST and gRPC interfaces | **Approved** |
| **PD-27** | Shared application layer and transport independence | **Approved** |
| **PD-28** | Reactive asynchronous application and durable events | **Approved** |
| **PD-29** | Frontend framework policy | **Approved** |

### 2.1 PD-26 — First-class REST and gRPC interfaces

Every applicable Core implementation and service must support **both** interfaces:

**REST** — HTTP API; JSON request and response payloads; `application/json`; an OpenAPI
specification; browser and generic HTTP client compatibility; HTTP status codes with stable
structured error responses; SSE where browser-friendly event streaming is appropriate.

**gRPC** — Protocol Buffers; Tonic in Rust; versioned `.proto` definitions; unary and streaming RPC
as appropriate; HTTP/2; strongly typed service contracts.

REST uses JSON, **not** Protobuf payloads and **not** mandatory Protobuf transcoding. gRPC uses
Protobuf messages. Both are first-class supported interfaces, not a temporary compatibility bridge.

The Dashboard backend communicates with Core implementations through these interfaces. Applicable
services expose both interfaces for their own capabilities. REST consumers must not be required to
use Rust, Tonic, or Protobuf tooling.

### 2.2 PD-27 — Shared application layer and transport independence

REST and gRPC are **two interfaces to the same application capabilities**, not separate
implementations of business logic. This is a **binding architectural invariant**.

An explicit application/use-case layer sits between transport adapters and domain services:

```text
                 REST adapter
                 JSON / HTTP
                      |
                      |
                 gRPC adapter
                 Protobuf
                      |
                      v
             Shared Application Layer
                      |
             Application Use Cases
                      |
                Domain Services
                      |
             Persistence / Providers
```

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

### 2.3 PD-28 — Reactive asynchronous application and durable events

A reactive, asynchronous, event-driven application architecture.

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

### 2.4 PD-29 — Frontend framework policy

**Dashboard.** The Dashboard UI uses **Rust Dioxus strictly**. Leptos, React, Vue, and other UI
frameworks are not substitutes for the Dashboard. Dioxus **Fullstack** capabilities are approved for
the Dashboard's web deployment. The Dashboard backend application layer and its public API remain
framework-independent. Dioxus server functions may serve UI-specific interactions but must **not** be
the only interface to Dashboard capabilities. REST JSON and gRPC Protobuf remain available as
explicit service interfaces.

**Other applications.** Leptos is approved for other web-first implementations. Dioxus may also be
used for web applications where cross-platform UI reuse is valuable. Dioxus is the approved framework
direction for desktop and mobile implementations where appropriate.

Do not use both Leptos and Dioxus inside the same Dashboard application.

**Version policy.** The recorded baseline (Dioxus framework **0.7.10**, CLI **0.7.12**) is **not a
permanent pin**. Before implementation, verify the latest stable compatible releases from official
Dioxus release information and crates.io. Prefer the latest stable framework release; avoid alpha,
beta, RC, or development releases as the production baseline without explicit owner approval. Record
framework and CLI versions independently, and update architecture and dependency records together.

**Verified at authoring time (2026-12-21, crates.io):**

| Crate | Latest stable | Latest pre-release | Production baseline |
| --- | --- | --- | --- |
| `dioxus` | 0.7.10 | 0.8.0-alpha.4 | 0.7.10 |
| `dioxus-cli` | 0.7.12 | 0.8.0-alpha.4 | 0.7.12 |

The recorded baseline is still current. It remains a verification point, not a pin.

### 2.5 Preserved statuses

No status below changed in this task.

- PD-1 Approved; PD-3 Approved; PD-4 Approved; PD-8 Approved; PD-10 Approved.
- **PD-6 Deferred.**
- MBR-01 … MBR-11 **Proposed**.
- OD-1 … OD-8 **Approved**; **OD-9 Deferred**.
- **PD-25 unchanged** — not implicitly approved by this task.

Preserved invariants: ADR-001 (embedding-model change requires full re-embedding), ADR-002 (three
collections), ADR-003 (application-generated UUIDv7 point IDs), ADR-004 (canonical repository
identity), ADR-005 (logical ownership/isolation), ADR-006 (explicit migrations and schema gate).
PostgreSQL remains the authority for ownership, provenance, snapshot membership, and durable job
state. The §7.6 three-condition deletion rule stands. Incremental Indexing Stage 0, its migration,
active-snapshot activation, and destructive reconciliation are **not** authorized.

---

## 3. Logical component architecture

```text
                         ┌──────────────────────────────┐
                         │   Dashboard (Dioxus UI)      │
                         │   Dioxus Fullstack web       │
                         └──────────────┬───────────────┘
                                        │
                         ┌──────────────▼───────────────┐
                         │  Dashboard BFF (Rust)        │
                         │  framework-independent app   │
                         │  REST + gRPC to Cores        │
                         └──────────────┬───────────────┘
                     REST/JSON          │          gRPC/Protobuf
              ┌─────────────────────────┴─────────────────────────┐
              ▼                                                   ▼
   ┌────────────────────┐                            ┌────────────────────┐
   │  Python Core       │                            │  Rust Core         │
   │  MCP (10 tools)    │                            │  REST + gRPC       │
   │  raw clients today │                            │  shared app layer  │
   └─────────┬──────────┘                            └─────────┬──────────┘
             │                                                 │
             └──────────────────┬──────────────────────────────┘
                                ▼
                 PostgreSQL (authority) · Qdrant (vectors)
```

The Dashboard is a **control plane**, not a proxy for agent traffic. It is independently deployable
and does not require a Core instance to start or serve its operator interface.

---

## 4. Shared application layer (PD-27)

### 4.1 Target shape

The application layer owns use cases. Transports adapt; they do not decide.

```text
transport/
  rest/      # axum handlers  → DTO ⇄ command/query/result
  grpc/      # tonic services → protobuf ⇄ command/query/result
application/
  commands/  # intent objects, transport-free
  queries/   # read intents, transport-free
  results/   # outcome types, transport-free
  errors/    # application error taxonomy, transport-free
  events/    # application event definitions, transport-free
domain/      # existing services: registry, runs, chunks, sync, indexing, search, reconcile
```

### 4.2 Leakage rule

Transport types stop at the adapter boundary. Concretely, today's `api.rs` handler signatures accept
`State<Arc<AppState>>`, `Path<String>`, and `AxumJson<T>` and return `Response`. Under PD-27 those
types must be confined to `transport/rest/`, and the application layer must accept and return only
application types.

This is a **future refactor**, not a current fact. `api.rs` today is a transport binding that calls
domain services directly; there is no separate application façade yet (§11.3).

### 4.3 Shared semantics

Both transports must share:

- domain validation and authorization rules (enforced in the application layer, §9.4);
- cancellation semantics (§8.5);
- error semantics and the application error taxonomy (§7.8);
- the same application event definitions (§6.1).

---

## 5. REST / JSON / OpenAPI architecture (PD-26)

### 5.1 Contract

REST is the browser-friendly interface. It is specified by an **OpenAPI** document generated from
annotated handler types, and served as the authoritative contract. JSON payloads only — no Protobuf
transcoding requirement for REST consumers.

### 5.2 Versioning and compatibility

- Version the surface with an URL prefix (`/v1/...`) so additive evolution does not break clients.
- Treat added optional response fields as non-breaking.
- Treat removed or re-typed fields as breaking, requiring a new version.
- Deprecate with a documented window before removal (§12.6).

### 5.3 Pagination and filtering

List operations use cursor pagination with an opaque cursor and a bounded page size. Filtering is
expressed as explicit query parameters validated in the application layer, never interpreted from
free-form strings.

### 5.4 Idempotency

Retryable write operations accept an idempotency key so a retried submission does not duplicate work.
Job submission is idempotent per (§8.2) so a retry cannot create a second durable job for the same
work item.

### 5.5 Health

`/health/live` and `/health/ready` remain distinct (§11.6). Health responses must not expose provider
credentials, keys, or internal secrets (§9.5).

---

## 6. Reactive application model (PD-28)

### 6.1 Application event model

Application services publish **transport-independent** event definitions. Example events:

`IndexingQueued`, `IndexingStarted`, `FilesDiscovered`, `FilesParsed`, `ChunksCreated`,
`EmbeddingsGenerated`, `VectorsStored`, `IndexingProgressUpdated`, `IndexingCompleted`,
`IndexingFailed`, `IndexingCancelled`.

These are examples, **not** a final exhaustive registry.

**Event envelope** (versioned, transport-independent):

| Field | Purpose |
| --- | --- |
| Event type | Which event this is |
| Event schema version | Envelope and payload versioning |
| Job/run ID | Durable job identity |
| Sequence number | Monotonically increasing per job |
| Occurrence time | When the event happened |
| Progress data | Relevant progress payload |
| Correlation/trace IDs | Cross-service tracing (§12.1) |

Events must not carry credentials, secrets, or unnecessary source content.

### 6.2 Durable state vs ephemeral notification

Three distinct things, which must not be collapsed:

| Tier | Storage | Authority |
| --- | --- | --- |
| Durable job/run state | PostgreSQL | Yes |
| Durable progress/event history | PostgreSQL | Yes |
| Ephemeral live notification | Tokio channel / Redis | **No** |

An in-memory channel or Redis notification must **never** be the only record of job state or
progress. If the process dies, PostgreSQL must be able to answer "what happened to job X" and "where
did the client get to".

### 6.3 Transactional outbox (recommended, not approved)

**Recommendation.** Use a transactional-outbox pattern so a state change and its event publication
commit atomically.

Guarantees: a run-state transition and its event rows commit in the same transaction, so an event can
never be published for a state that did not commit, and a committed state cannot lose its events.

Trade-offs: an extra table and rows per event; a publisher/dispatcher component that reads the outbox
and forwards to live channels; potential duplicate delivery if the publisher crashes after commit
before marking dispatched — which is precisely why at-least-once plus sequence deduplication (§6.5)
is required rather than exactly-once.

**Open.** Outbox adoption is a recommendation, not an approved decision.

### 6.4 Existing schema does not implement this

The current `indexing_runs` table
(`services/code-memory/alembic/versions/0001_baseline.py`) has columns:
`id`, `repository_id`, `branch_id`, `commit_sha`, `status`, `files_total`, `files_indexed`,
`chunks_total`, `error_message`, `started_at`, `finished_at`, `created_at`, `updated_at`.

It carries **four nullable counters and a status string**. It is not a durable job, lease,
cancellation, progress, or event-replay model.

**Exact missing capabilities:**

| Missing capability | Why it is required |
| --- | --- |
| Lease/ownership (`worker_id`, `leased_at`, `lease_expires_at`) | A crashed worker must release its job; without a lease the job is stuck `running` forever. |
| Cancellation request flag (distinct from `status`) | Cancel must be requestable while running, then observed by the worker. A status column alone cannot express "asked to cancel, not yet stopped". |
| Per-job sequence / resume cursor | Subscriptions resume from a known sequence (§6.5). |
| Attempt / retry counter | Bounded retries and crash recovery. |
| Deadline / timeout | Bounded job execution (§8.4). |
| Trace/correlation ID | Links job events to request traces (§12.1). |
| Event history table | Durable progress and replay (§6.2). None of the eight baseline tables is an event log. |
| Outbox table | Atomic state+event publication (§6.3). |
| Skipped-file breakdown | `IndexResult` reports `skipped_reasons`, but the table stores only `files_total`/`files_indexed`/`chunks_total`. |

**ADR-006 constraint.** Any new schema or migration requires **separate implementation
authorization**. No migration is created or executed by this task.

### 6.5 Reconnection and replay

Subscriptions key on the durable job ID plus sequence number.

**REST/SSE:** honour `Last-Event-ID`; deliver JSON event payloads; resume from a known sequence.

**gRPC:** a subscription request carrying the job ID and last processed sequence; stream Protobuf
event messages; support resumption after disconnect.

**Delivery semantics — at-least-once, with sequence-based deduplication.**

- **Ordering:** per job, strictly increasing sequence numbers.
- **Duplicate delivery:** expected. A client deduplicates on `(job_id, sequence)`.
- **Replay:** a client that reconnects with its last sequence receives everything after it.
- **Retention:** event history is pruned by policy (§12.7); a client whose cursor falls behind
  retention is told so explicitly rather than silently truncated.

**Exactly-once is not claimed.** No proven mechanism exists today. At-least-once plus
`(job_id, sequence)` deduplication is the selected design.

---

## 7. API contract architecture

### 7.1 Two specifications, one contract

- **OpenAPI** for REST/JSON.
- **Protobuf service definitions** for gRPC.

Both map to the **same** application commands, queries, events, and results. There are **not** two
independently maintained business contracts: the application contract is the source of truth, and
each transport specification is a projection of it.

### 7.2 Contract rules

1. **Resource and operation naming** — resource-oriented REST paths; service/method naming in Protobuf. Names are shared concepts, not shared strings.
2. **API versioning and compatibility policy** — §5.2. Protobuf carries versioning in `.proto` packages and additive field numbers; never re-use a field number.
3. **Request/response field evolution** — additive optional fields are non-breaking; re-types and removals are breaking.
4. **Pagination and filtering** — cursor pagination, bounded page size, explicit validated filters (§5.3).
5. **Idempotency** — idempotency keys on retryable writes; idempotent job submission (§5.4, §8.2).
6. **Deadlines and timeouts** — per-request and per-job deadlines, propagated into the application layer (§8.4).
7. **Cancellation semantics** — §8.5. Request cancellation is distinct from job cancellation.
8. **Stable application error codes** — codes are stable identifiers, not localized text.
9. **HTTP status mapping** — §7.3.
10. **gRPC status mapping** — §7.4.
11. **Structured error details** — a stable error body carrying code, message, and optional field-level detail; no secrets.
12. **Authentication and authorization propagation** — §9. Authentication context is established once and propagated into the application layer; it is not re-derived per transport.
13. **Correlation and trace identifiers** — propagated across transports and into jobs (§12.1).
14. **Streaming and replay semantics** — §6.5.
15. **Contract conformance tests** — §13.

The REST and gRPC interfaces must have **equivalent application behaviour** but may use idiomatic
transport-specific status and payload structures.

### 7.3 HTTP status mapping

The existing Rust mapping is the baseline and must not silently change:

| Category | Status | Examples |
| --- | --- | --- |
| `NotFound` | 404 | `project_not_found`, `repository_not_found`, `branch_not_found`, `run_not_found`, `chunk_not_found`, `search_scope_error` |
| `Conflict` | 409 | `project_slug_conflict`, `repository_identity_conflict`, `branch_already_exists`, `branch_mismatch`, `active_run_exists`, `invalid_run_transition`, `run_not_active`, `chunk_conflict` |
| `InvalidInput` | 422 | `invalid_search_query`, `invalid_search_limit`, `invalid_canonical_key`, `invalid_local_path`, `invalid_run_input`, `invalid_chunk_input`, `tool_input` |
| `Unavailable` | 503 | `application_not_ready`, `schema_incompatible`, `local_only_registration` |
| `Internal` | 500 | `registry_error`, `indexing_error`, `vector_store_error`, `embedding_error` |

Error body shape (existing, unchanged):

```json
{"status": "error", "error_code": "<code>", "message": "<message>"}
```

Two entries are easy to misread and must stay as they are: `search_scope_error` is **404** (a scope
that does not exist), and `branch_mismatch` is **409** (valid branch, wrong checkout).

### 7.4 gRPC status mapping

gRPC uses its own status codes. The mapping is a projection of the same application taxonomy:

| Application category | gRPC status |
| --- | --- |
| `NotFound` | `NOT_FOUND` |
| `Conflict` | `ALREADY_EXISTS` or `FAILED_PRECONDITION` |
| `InvalidInput` | `INVALID_ARGUMENT` |
| `Unavailable` | `UNAVAILABLE` |
| `Internal` | `INTERNAL` |

The application error code travels in the Protobuf error detail so both transports report the same
stable code. Transport-specific status is idiomatic; the application code is not.

### 7.5 Existing API-contract gap (preserved)

Stage C documentation records that `stack_info` and `embedding_diagnostic` have **no Rust
equivalent**. This remains an **explicit API-contract gap**.

- Do **not** claim full API parity.
- Do **not** retire these operations without owner authorization.

**Proposed exposure (recommendation, not implemented):** both are read-only diagnostics over state
the Rust Core already holds. Under PD-27 they would become application use cases — `GetStackInfo` and
`RunEmbeddingDiagnostic` — exposed as REST operations and gRPC methods, with the same
credential-free payload rules as `embedding_diagnostic` today (model, dimensions, token usage; never
vectors). Implementation status stays **not implemented** until built.

---

## 8. Durable job and event model

### 8.1 Current baseline (accurate)

The current Rust HTTP indexing handler **awaits the complete indexing operation**.
`repository_index` in `services/code-memory-rs/src/api.rs` builds `IndexingOptions`, constructs a
`RepositoryIndexer`, and `.await`s `index(...)` before responding. There is no job queue, no worker,
no event stream, and no replay.

The architecture target is to evolve indexing toward durable asynchronous jobs and event
subscriptions. **This is not yet implemented** and is not implemented by this task.

### 8.2 Idempotent job submission

Job submission is idempotent: submitting the same (repository, branch, commit) work item twice must
not create two durable jobs. The existing partial unique index
`uq_indexing_runs_active` on `(repository_id, branch_id) WHERE status IN ('pending','running')`
already prevents concurrent duplicates for the same repository and branch, and the indexer resolves
an active run on the same branch to a structured conflict. That is a useful foundation, but it is
**not** a general idempotency mechanism: it is scoped to repository+branch, carries no client-supplied
idempotency key, and does not survive a completed run.

**Open.** Whether submission idempotency should be generalized (client-supplied idempotency key plus
a stored result) is not decided.

### 8.3 Worker concurrency and leases

Workers claim jobs under a lease. A lease expiring releases the job for recovery. Worker concurrency
is bounded by configuration, not by request arrival.

**Open.** Lease duration, renewal interval, and recovery policy are not decided.

### 8.4 Backpressure

| Concern | Requirement |
| --- | --- |
| Channel capacities | Bounded. Never unbounded. |
| Slow consumer | Bounded buffering, then explicit recovery via sequence replay (§6.5). Never unbounded growth. |
| Producer backpressure | Producers must not outrun durable persistence. |
| Subscriber disconnect | Release subscription resources; the durable job continues unless cancellation is explicit (§8.5). |
| Worker concurrency limits | Configured per worker. |
| Request deadlines | Per-request and per-job deadlines. |
| Job cancellation | Explicit, durable, observed by the worker. |
| Subscription cancellation | Distinct from job cancellation. |

A slow subscriber must not create unbounded memory growth. Important events are never silently
dropped; if a subscriber falls behind, recovery is explicit and sequence-based.

### 8.5 Cancellation: three distinct operations

| Operation | Scope | Effect on durable job |
| --- | --- | --- |
| Disconnect an event subscription | This client only | **None.** The job continues. |
| Cancel an HTTP/gRPC request | This request | Request-scoped; does not by itself cancel the job. |
| Cancel a durable indexing job | The job | Durable cancellation observed by the worker. |

**A disconnected Dashboard client must not accidentally cancel a durable indexing job.** This must be
explicitly defined and authorized, which it is here: subscription disconnect does not cancel the job.

The existing run vocabulary supports durable cancellation: `pending` → `cancelled` and `running` →
`cancelled` are both allowed transitions in the Rust run lifecycle.

---

## 9. Authentication and trust boundaries

### 9.1 Approved

- Dashboard is operator-facing initially (PD-3).
- Token/API-key authentication for the Dashboard (PD-4).

### 9.2 Explicit requirement: Dashboard authentication does not authenticate Dashboard→Core calls

Dashboard authN establishes **who is using the Dashboard**. It does **not** automatically authenticate
the Dashboard's calls to Cores. These are separate boundaries.

### 9.3 Open: Core service-to-service trust boundary

**Unresolved.** Whether initial service authentication uses scoped API keys, service tokens, mTLS, or
another mechanism is **not decided**. This is a design requirement, recorded here as open.

**Open.** Choose the Core service-to-service mechanism before implementing cross-service calls.

### 9.4 Enforcement location

Authorization is enforced in the **application layer**, not only in UI or transport middleware. REST
and gRPC must enforce equivalent authorization semantics — one implementation, two adapters.

### 9.5 Hygiene

- No credentials in logs or event payloads.
- No secrets in OpenAPI examples or Protobuf fixtures.
- Health endpoints must not expose sensitive provider credentials or internal secrets.
- Core services are not exposed publicly without a separately approved security configuration.

### 9.6 Not implemented

Authentication is **not implemented** by this task.

---

## 10. Dashboard framework policy (PD-29)

### 10.1 Invariants

The Dashboard remains:

- independently deployable;
- operator-facing initially;
- independent of Python and Rust Core availability;
- able to connect to multiple Core instances;
- a **control plane**, not a proxy for agent traffic;
- unable to write directly to Core-owned PostgreSQL tables.

### 10.2 Dashboard backend requirements

Its Rust backend must have:

- a framework-independent application layer;
- a REST/JSON interface;
- a gRPC/Protobuf interface;
- Dioxus Fullstack UI integration;
- a Core connection registry;
- a health-check scheduler;
- configuration validation and persistence;
- an authentication boundary;
- bounded asynchronous operations.

**Dioxus server functions must not become the sole service API.** REST JSON and gRPC Protobuf remain
available as explicit service interfaces.

### 10.3 Core consumption

The Dashboard consumes Core REST and gRPC APIs through clients that share the same
domain/application semantics. The Dashboard itself must not require a Core instance to start or serve
its operator interface — it starts, degrades, and reports Core unavailability rather than failing.

### 10.4 Framework discipline

Dioxus for the Dashboard; no Leptos and Dioxus mixed in the same Dashboard application. Leptos for
other web-first implementations; Dioxus where cross-platform UI reuse is valuable, and for desktop and
mobile where appropriate.

---

## 11. Current implementation baseline

Verified against source at `cbd9dc0`. Statements below describe the repository as it is, not as
planned.

| Statement | Verified? | Evidence |
| --- | --- | --- |
| `services/code-memory-rs` exists | Yes | 21 modules in `src/`, 5 test targets |
| Rust Core Stage C domain services implemented | Yes | `registry.rs`, `runs.rs`, `chunks.rs`, `sync.rs`, `indexing.rs`, `search.rs`, `reconcile.rs` |
| Qdrant is the only initial provider | Yes | PD-8 Option A; `factory.rs`, `qdrant.rs` |
| Provider-independent vector contract used by Rust application services | Yes | `contract.rs` `VectorStoreBackend`; consumed by `sync.rs`, `search.rs`, `reconcile.rs` |
| Axum HTTP/JSON surface exists | Yes | `api.rs`, `main.rs` router |
| Tonic/gRPC **not** implemented | Yes | no `tonic` or `prost` in `Cargo.toml` |
| Shared application façade **not** fully separated from transport handlers | Yes | `api.rs` handlers construct domain services directly; no `application/` layer |
| Indexing executes synchronously through the HTTP request | Yes | `api.rs` `repository_index` awaits `indexer.index(...)` |
| Durable event streaming and replay **not** implemented | Yes | no event table, no streams, no sequence numbers |
| Reconciliation is non-destructive | Yes | `reconcile.rs` performs no deletes; backfill only |
| Incremental Stage 0 remains deferred | Yes | PD-6 Deferred |
| Dashboard **not** implemented | Yes | `services/dashboard` does not exist |

### 11.1 Redis correction

`check_redis()` in `services/code-memory-rs/src/main.rs` (lines 142–153) establishes a **TCP
connection** to the Redis address and immediately drops the stream. It does **not** send a Redis RESP
`PING`, and it does not parse a reply.

Documentation that describes it as a Redis protocol **ping** is incorrect. The accurate description is:
**a TCP reachability probe that closes the connection, non-fatal on failure.**

The module header comment in `main.rs` (lines 9–10) says Redis "is constructed, pinged, and closed".
That comment is inaccurate in the same way and should be corrected when source next changes. **Runtime
behaviour is not changed by this task.**

Redis remains check-only. The Rust Core never reads or writes it.

### 11.2 Dependency baseline

`services/code-memory-rs/Cargo.toml` currently declares: `async-trait`, `axum` (features `json`,
`http1`, `tokio`), `chrono`, `hex`, `regex`, `reqwest`, `serde`, `serde_json`, `sha2`, `sqlx`,
`thiserror`, `tokio`, `tracing`, `tracing-subscriber`, `uuid`.

Notable for the approved direction:

- **No `tonic`, no `prost`** — gRPC not started.
- **No `futures`, no `tokio-stream`** — stream composition not started.
- **No Dioxus or Leptos** — Dashboard not started.
- **No OpenAPI generation dependency** — contract generation not started.
- **Axum is built with `http1` only, no `http2`.** gRPC requires HTTP/2, so gRPC cannot be served by
  the current Axum configuration; Tonic is the gRPC server per PD-28. This is consistent with PD-26,
  which assigns REST to Axum and gRPC to Tonic.

No dependency was added or changed by this task.

### 11.3 Python execution-path boundary

The owner **does not authorize starting the Python provider-independent execution-path implementation.**

- Rust's provider-independent execution path is being implemented **independently** of Python.
- Python's raw-client migration remains **on hold**.
- **Python Stage 5 must not be treated as authorized remaining work.**
- **PD-25 is not silently approved** — it remains Proposed with an unchecked Implementation
  authorization field.
- No Python provider abstraction, raw-client migration, or lifecycle change is authorized by this task.

Verified baseline: `mcp_server._vector_clients()` (`services/code-memory/src/code_memory/mcp_server.py`
lines 194–199) still returns the raw `AsyncQdrantClient` alongside the embedding provider. Python
source is unchanged.

### 11.4 Incremental indexing boundary

Rust Core's Stage C functionality does **not** imply Incremental Indexing Stage 0 approval.

Preserved: **PD-6 Deferred**; no Stage 0 migration; no active-snapshot migration or activation; no
destructive reconciliation; the existing §7.6 deletion rule.

**Capabilities that operate independently of Incremental Stage 0** — all currently implemented:

- registry CRUD (projects, repositories, branches);
- indexing-run lifecycle and run queries;
- chunk persistence;
- the write path (embed → upsert, failure marking);
- full-repository indexing of the current checkout;
- semantic search with project/repository/branch scoping;
- non-destructive reconciliation scanning and backfill;
- the HTTP surface and health endpoints.

**Future features that require Incremental Stage 0** (and are therefore gated behind PD-6):

- Git-ancestry incremental indexing (skipping unchanged history);
- active-snapshot selection and activation;
- destructive reconciliation applying the §7.6 three-condition deletion rule;
- snapshot-consistent retrieval across historical points.

---

## 12. Recommendations, quality, and open questions

Items in this section are **recommendations** or **open questions**. None is approved merely by being
recorded here.

### 12.1 Observability and tracing (recommended)

Add OpenTelemetry tracing with propagated correlation IDs across REST, gRPC, jobs, and Core instances.
One trace should span a Dashboard request, the Core request, and the resulting job events.

**Open.** Trace backend and sampling policy.

### 12.2 Resource budgets (recommended)

Per-request and per-job resource budgets: maximum files, maximum bytes, maximum embeddings, and a
wall-clock deadline. Today `IndexingOptions` carries `batch_size`, `workers`, `max_file_bytes`, and
`chunk_lines`, which bounds per-batch work but not total job cost.

### 12.3 Rate limiting and concurrency (recommended)

Bound concurrency at the transport and at the worker. Reject or queue rather than oversubscribe.

**Open.** Whether limits are per-client, per-project, or global.

### 12.4 Graceful degradation and circuit breakers (recommended)

When a Core instance is unavailable, the Dashboard should degrade rather than fail: mark the Core
degraded, keep serving, and stop hammering the unreachable instance. Apply a circuit breaker per Core.

### 12.5 Idempotent job submission and retry (recommended)

See §8.2. Recommend client-supplied idempotency keys with bounded retries and a stored outcome.

**Open.** Retry policy and backoff.

### 12.6 API compatibility and deprecation policy (recommended)

Document a deprecation window and a supported-version window before removing an operation. Applies to
both REST and gRPC.

### 12.7 Event schema evolution and retention (recommended)

Version the event envelope so payloads can evolve without breaking consumers. Define retention per
event class and make truncation visible to replaying clients (§6.5).

### 12.8 Operational metrics (recommended)

Emit metrics for queue depth, event lag, worker saturation, and job recovery. These are the signals
that distinguish "slow" from "stuck".

### 12.9 Health and readiness distinction (implemented; extend)

`/health/live` reports process liveness; `/health/ready` reports dependency readiness. Keep them
distinct and do not collapse them. Health payloads must stay credential-free (§9.5).

### 12.10 Secret management and rotation (recommended)

Keep credentials out of logs, events, examples, and health output. Define a rotation procedure that
does not require a restart where avoidable.

### 12.11 Multi-Core endpoint discovery and replacement (recommended)

Support adding or removing a Core at runtime without restarting the Dashboard, replacing an endpoint
safely, and validating a candidate configuration against the target Core's declared capabilities
before applying it.

### 12.12 Deployment topology and network boundaries (recommended)

Document which services are publicly reachable and which are internal. Core services are not public
without a separately approved security configuration (§9.5).

---

## 13. Test and conformance strategy

### 13.1 Cross-transport conformance

The authoritative parity claim is behavioural. Shared conformance fixtures define correctness once;
REST and gRPC adapters are each tested against the same fixtures.

**Recommended.** Extend the existing conformance harness to run the same fixtures through both
adapters, asserting equivalent application semantics rather than identical wire bytes.

### 13.2 Contract tests

- Validate REST responses against the OpenAPI document.
- Validate gRPC messages against the `.proto` definitions.
- Assert that both transports report the **same stable application error codes** for the same
  failure, differing only in transport status representation (§7.3, §7.4).

### 13.3 Event and replay tests

Assert: sequence monotonicity per job; duplicate delivery tolerated via `(job_id, sequence)`
deduplication; resume-after-disconnect returns everything after the cursor; retention truncation is
surfaced rather than silent; and **subscription disconnect does not cancel the durable job** (§8.5).

### 13.4 Existing suites

Rust: `conformance.rs` (18), `integration_pg.rs` (4), `integration_qdrant.rs` (7),
`qualification.rs` (5), plus lib unit tests — 82 passing at `cbd9dc0`.

---

## 14. Implementation dependency map

Architecture approval is **not** implementation authorization. Each stage below requires its own
owner authorization.

### 14.1 Already implemented

- Rust Core Stage C (registry, runs, chunks, sync, indexing, search, reconcile).
- Rust vector-backend contract and Qdrant adapter.
- Existing Axum HTTP/JSON surface.
- Existing Python Core and MCP interface.

### 14.2 Next architecture prerequisites

- Explicit Rust application/use-case façade (PD-27).
- REST/OpenAPI contract specification.
- Protobuf/gRPC contract specification.
- Shared application error and event definitions.
- Cross-transport conformance fixtures.
- Service authentication design (§9.3 — open).
- Dashboard architecture and Dioxus Fullstack integration.
- Durable job/event/replay design (§6).

### 14.3 Proposed staged order (not authorized by this task)

| # | Stage | Depends on | Separate schema approval? |
| --- | --- | --- | --- |
| 1 | Shared application layer extraction and conformance boundary | — | No |
| 2 | REST/OpenAPI contract hardening | 1 | No |
| 3 | gRPC/Tonic implementation | 1 | No |
| 4 | REST/gRPC behavioural conformance | 2, 3 | No |
| 5 | Durable asynchronous job model and event persistence | 1 | **Yes** (new tables/columns) |
| 6 | SSE and gRPC event streaming with replay | 5 | No (reuses 5) |
| 7 | Dioxus Dashboard backend and UI | 2 or 4 | Dashboard-owned store |
| 8 | Multi-Core connection management and diagnostics | 7 | No |
| 9 | Performance, load, resilience, and operational verification | 6, 7, 8 | No |

Stages 2 and 3 are independent of each other once stage 1 lands, and may proceed in parallel.

### 14.4 Explicit non-authorization

This document authorizes **architecture** for PD-26 … PD-29 only. It does not authorize:

- any implementation stage above;
- Incremental Indexing Stage 0 (PD-6 Deferred);
- Python Stage 5 (PD-25 unchanged);
- any new MBR (MBR-01 … MBR-11 Proposed);
- any migration execution under ADR-006.

---

## 15. Verification record

At authoring time, verified against `cbd9dc0e68beddf012fbf4fe144e4ff4549ea5f1`:

- `HEAD == origin/main`; clean working tree; no untracked files; no divergence.
- `1602a42` (Stage C implementation) and `cbd9dc0` (Stage C documentation) present in history.
- `check_redis()` confirmed as a TCP probe, not a RESP `PING` (`main.rs:142-153`).
- `repository_index` confirmed synchronous (`api.rs:243-269`).
- `Cargo.toml` confirmed to contain no tonic, prost, futures, tokio-stream, Dioxus, Leptos, or
  OpenAPI dependency; Axum configured with `http1` only.
- `indexing_runs` confirmed to lack lease, cancellation-request, sequence, attempt, deadline,
  trace, event-history, and outbox support; eight baseline tables total, none an event log.
- `_vector_clients()` confirmed still returning the raw client (`mcp_server.py:194-199`).
- Dioxus stable versions confirmed from crates.io: framework 0.7.10, CLI 0.7.12.
- No source, dependency, schema, migration, infrastructure, or runtime behaviour changed.

---

*End of application-transport-and-reactive-event-architecture.md*