# Code Memory — Application, Transport, and Reactive Event Architecture

**Status:** Architecture approved; implementation largely **not** started. This document is
**documentation-only**. No Rust source, Python source, dependency, schema, migration, container, or
runtime behaviour changed as part of producing it.

**Date:** 2026-12-21
**Baseline verified at authoring time:** git `main` @ `cbd9dc0e68beddf012fbf4fe144e4ff4549ea5f1`,
clean tree, no untracked files, `HEAD == origin/main`.

**Revision 2 (2026-12-21):** architecture-correction pass. Baseline `611c3a6e9cb22aac6f7e15bf5e0e599414582b3f`.
Clarifies the canonical application contract and the roles of OpenAPI and Protobuf (§5.1, §7.1, §7.1.1,
§7.1.2); separates the three Dashboard communication boundaries and records the mandatory boundary
rules (§10.2–§10.7); replaces the broad Incremental Stage 0 dependency with capability-level precision
(§14.3); and records event coalescing and retention as an **unresolved** design question (§6.6). No
owner-decision status changed; PD-6 remains **Deferred**. Documentation-only.

**Companions:**
- [platform-evolution-plan.md](platform-evolution-plan.md) — target architecture and phases.
- [platform-evolution-owner-decisions.md](platform-evolution-owner-decisions.md) — decision register.
- [rust-core-stage-c-notes.md](rust-core-stage-c-notes.md) — Stage C implementation facts.
- [provider-independent-execution-path-plan.md](provider-independent-execution-path-plan.md) — vector contract.
- [incremental-indexing-plan.md](incremental-indexing-plan.md) — OD register and §7.6 deletion rule.
- [retrieval-efficiency-and-context-optimization.md](retrieval-efficiency-and-context-optimization.md) — retrieval controls.
- [rust-core-p4e-durable-jobs-readiness.md](rust-core-p4e-durable-jobs-readiness.md) — P4e implementation-readiness review (documentation only).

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
and does not require a Core instance to start or serve its operator interface. This diagram is
logical; the three independent Dashboard communication boundaries are specified in §10.2, and the
canonical application contracts behind the REST and gRPC edges are specified in §7.1.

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

Transport types stop at the adapter boundary. Concretely, the pre-P4a `api.rs` handler signatures
accepted `State<Arc<AppState>>`, `Path<String>`, and `AxumJson<T>` and returned `Response`. Under
PD-27 those types are confined to `transport/rest/`, and the application layer accepts and returns
only application types.

**P4a has landed this refactor** — see §4.4 for the implemented shape. `src/api.rs` is deleted, Axum
types exist only in `src/transport/rest/`, and the application layer accepts and returns only
application types.

### 4.3 Shared semantics

Both transports must share:

- domain validation and authorization rules (enforced in the application layer, §9.4);
- cancellation semantics (§8.5);
- error semantics and the application error taxonomy (§7.3);
- the same application event definitions (§6.1).

### 4.4 Implemented shape (P4a)

P4a landed the extraction as a **behaviour-preserving refactor**. The actual module layout in
`services/code-memory-rs` is:

```text
application/
  mod.rs       # module registration
  commands.rs  # CreateProject, RegisterRepository, IndexRepository
  queries.rs   # SearchCode
  results.rs   # ReadinessReport, DependencyCheck, and the use-case result
               # contracts: ProjectResult, RepositoryResult, IndexRunResult,
               # SearchResult (+ nested IndexFailureResult, SearchResultHit)
  errors.rs    # AppError + Category taxonomy — no axum import
  service.rs   # ApplicationService: the single composition boundary
transport/
  mod.rs
  rest/
    mod.rs      # router(service): the production route table
    dto.rs      # wire DTOs
    errors.rs   # Category::http_status + IntoResponse for AppError
    handlers.rs # thin handlers: parse, delegate, render
```

Deliberate deviations from the §4.1 target shape:

- **Flat modules instead of subdirectories.** `commands.rs`, `queries.rs`, `results.rs`, and
  `errors.rs` are single files; the current surface (3 commands, 1 query, 7 result types) does not
  justify directory nesting. Split further when a later stage adds types.
- **No `events/` yet.** Application event definitions arrive with P4e (PD-28); empty placeholders
  would be noise.
- **No `domain/` regrouping.** The domain services stay at the crate root (`registry.rs`, `runs.rs`,
  `chunks.rs`, `sync.rs`, `indexing.rs`, `search.rs`, `reconcile.rs`). Moving them under `domain/`
  would churn every import without changing behaviour, so it is deferred to a stage that touches them
  anyway.

Migrated use cases — all ten REST endpoints now route through `ApplicationService`:

| Endpoint | Use case | Transport-local logic |
| --- | --- | --- |
| `GET /health/live` | static `{"status":"ok"}` | none |
| `GET /health/ready` | `readiness()` → `ReadinessReport` | projects the report onto the wire JSON |
| `POST /projects` | `create_project(CreateProject)` | none |
| `GET /projects` | `list_projects()` | none |
| `GET /projects/{project_id}` | `get_project(Uuid)` | UUID path parsing |
| `POST /projects/{project_id}/repositories` | `register_repository(RegisterRepository)` | UUID path parsing |
| `GET /projects/{project_id}/repositories` | `list_repositories(Uuid)` | UUID path parsing |
| `GET /projects/{project_id}/repositories/{repository_id}` | `get_repository(..)` | UUID path parsing |
| `POST /projects/{project_id}/repositories/{repository_id}/index` | `index_repository(IndexRepository)` | UUID path parsing |
| `POST /projects/{project_id}/search` | `search_code(SearchCode)` | UUID path parsing |

Orchestration that previously lived in handlers moved into the application layer: `IndexingOptions`
construction (collection, workspace root, chunk/file limits, batch size, worker count),
`SyncService` construction, and the search-limit default. UUID path parsing stays in the REST
adapter because it is a wire-format concern; a failed parse returns the same `422` body as before.

Error-boundary separation: `AppError` and `Category` live in `application/errors.rs` with **no Axum
import**. `Category::http_status` and `impl IntoResponse for AppError` live in
`transport/rest/errors.rs`. `src/apperror.rs` remains as a re-export shim so existing internal
imports and tests keep working. The status mapping and error body shape are unchanged — the Stage C
notes §4 table remains exact.

Result-contract ownership: `ApplicationService` maps every domain result into an application result
contract in `application/results.rs` (`ProjectResult`, `RepositoryResult`, `IndexRunResult`,
`SearchResult`) via `From` implementations, so no transport ever sees a PostgreSQL row type or a
domain service result type. The contracts carry only `std`, `serde`, `chrono`, and `uuid` data — no
Axum or Protobuf dependency — and serialize byte-identically to the pre-extraction wire shape
(field names, order, optionality, and encoding), which the result-mapping unit tests assert
directly against the domain types' serialization.

Router ownership: `transport::rest::router(service)` in `transport/rest/mod.rs` is the **only**
place REST routes are registered. `main.rs` composes the `ApplicationService`, binds the listener,
and serves the returned router — it names no individual route. Integration tests serve the same
`router()` output (`tests/application.rs`), so the route table under test is the production one.

`src/api.rs` is deleted. `AppState` is replaced by `ApplicationService`; `router()` wraps it in an
`Arc` as the Axum state. Wire output is identical for every endpoint; the verification record is
§15.2.

---

## 5. REST / JSON / OpenAPI architecture (PD-26)

### 5.1 Contract

REST is the browser-friendly interface. It is specified by an **OpenAPI** document, which may be
generated from the REST transport definitions or maintained as an explicit hand-written transport
contract. OpenAPI describes the **REST wire contract**; it is **not** independently authoritative for
application behaviour (§7.1). JSON payloads only — no Protobuf transcoding requirement for REST
consumers.

**Spec location and maintenance policy (P4b).** The Rust Core REST contract is
`services/code-memory-rs/openapi/code-memory-rest.openapi.json`, an explicit hand-written OpenAPI 3.1
document (informational `title`/`version` metadata; the canonical application contract remains §7.1's
source of truth). Explicit maintenance was chosen over generator-first despite §7.1.2's
generation-preference recommendation: the crate has no OpenAPI dependency, no generator exists, and
`tests/rest_contract.rs` validates the document against the live router in both directions (spec
route table vs. `transport::rest::router`; live responses vs. documented schemas), so drift fails the
test suite rather than accumulating silently. The transport module carries a keep-in-sync note.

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

`/health/live` and `/health/ready` remain distinct (§12.9). Health responses must not expose provider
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

### 6.6 Unresolved design question — event coalescing and retention

**Not decided.** The following is recorded as an open question, not a policy. It does **not** weaken the
selected at-least-once delivery plus `(job_id, sequence)` deduplication design (§6.5).

The open question is whether some event classes may be **coalesced**, and which events must be
**durably preserved**.

**Candidate event classes:**

- **Events that must be durably preserved** — job state transitions; creation and acceptance; terminal
  success, failure, and cancellation; important recovery and reconciliation decisions; any event needed
  to reconstruct durable state or to audit execution.
- **Events that may be coalescible** — frequent progress percentage updates; repeated worker activity
  updates; high-frequency telemetry; reconstructable or superseded intermediate metrics.

**Open sub-questions:**

1. Which event types must be durably preserved?
2. Which event types may be coalesced?
3. Is coalescing applied **before** or **after** persistence?
4. Can clients detect that a progress update was skipped?
5. How do sequence numbers behave under coalescing?
6. What is replay behaviour across retained and expired events?
7. Are terminal events always durable and replayable?
8. How does retention affect historical job observability?

**Explicitly not decided here:** the final retention and coalescing policy. Any decision must preserve
the §6.5 guarantees — per-job strictly increasing sequence numbers, expected duplicate delivery with
`(job_id, sequence)` deduplication, and explicit notification when a replaying client's cursor falls
behind retention.

---

## 7. API contract architecture

### 7.1 Canonical application contracts and transport specifications

The **canonical application contracts** are the source of truth. OpenAPI and Protobuf describe their
respective transport representations and are **projections** of the canonical contract, not
independent contracts.

```text
         Canonical Application Contracts
                       |
          Shared Behavioral Semantics
                       |
              Application Layer
                       |
             Commands / Queries
              Results / Events
                       |
              +--------+--------+
              |                 |
         REST Adapter      gRPC Adapter
              |                 |
         REST DTOs          Protobuf DTOs
              |                 |
          OpenAPI             .proto
```

The canonical application contracts and the shared behavioral specification define **what the system
does**. OpenAPI defines the **REST wire representation**. Protobuf definitions define the **gRPC wire
representation**.

Neither transport specification is authoritative for business semantics:

- **OpenAPI** is authoritative for the REST wire contract. It is not independently authoritative for
  application behaviour.
- **`.proto`** is authoritative for gRPC wire compatibility. It is not authoritative for application
  business semantics.

**Spec locations (P4b, P4c).** The REST wire contract is
`services/code-memory-rs/openapi/code-memory-rest.openapi.json` (§5.1). The gRPC wire contract is
`services/code-memory-rs/proto/code_memory/v1/` (`code_memory.proto`, `messages.proto`,
`errors.proto`): package `code_memory.v1`, unary-only, no googleapis or well-known-type imports,
field numbering reserved against reuse, and traceable to the canonical contracts in
`src/application/` (§7.1.1 rule 10). The Protobuf package is the wire contract the Tonic runtime
serves: unary RPCs are implemented in `services/code-memory-rs/src/transport/grpc/` over HTTP/2
(§15.7); streaming remains P4f scope.

Both transports map to the **same** application commands, queries, events, and results. There are **not**
two independently maintained business contracts.

### 7.1.1 Mandatory contract rules

1. **REST DTOs must not become the canonical domain or application model.** They are transport
   representations mapped into shared application commands, queries, results, and events.
2. **Protobuf message definitions must not become the canonical domain or application model.** Same rule
   as REST DTOs.
3. **Both adapters map transport-specific representations into shared application types.** REST DTOs and
   Protobuf DTOs convert to and from the canonical commands, queries, results, and events.
4. **OpenAPI accurately describes the REST wire contract.** It must not overstate authority over
   application behaviour.
5. **Protobuf definitions accurately describe the gRPC wire contract.** Same as rule 4 for gRPC.
6. **Both transports preserve equivalent application semantics.** Identical validation, authorization,
   cancellation, and error behaviour.
7. **Transport-specific representations may differ where appropriate.** Idioms differ; semantics do not.
8. **No duplicated business logic.** One implementation behind both adapters (PD-27).
9. **Contract changes are reviewed for their impact on both transports.** A change to the canonical
   contract must be assessed against REST and gRPC together, not per transport.
10. **Generated specifications and clients must be traceable to their canonical source definitions.**
    Any generated OpenAPI document or generated Protobuf client must record the canonical contract
    revision it derives from, so drift is detectable.

### 7.1.2 Contract conformance approach (recommended)

Verify both transports against shared application behaviour rather than against each other's wire
format. Shared conformance fixtures define expected outcomes once; each transport adapter is tested
against the same fixtures, and the generated specifications are validated against their canonical
definitions. See §13.

**No new schema language or mandatory code-generation framework** is introduced without evidence that
existing Rust and Python technologies cannot satisfy the requirement. No dependency or generator is
added by this task; the existing Rust and Python stacks remain the candidate implementations until
evidence says otherwise.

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
| `Conflict` | `ALREADY_EXISTS` or `FAILED_PRECONDITION` (decided per error code, below) |
| `InvalidInput` | `INVALID_ARGUMENT` |
| `Unavailable` | `UNAVAILABLE` |
| `Internal` | `INTERNAL` |

The application error code travels in the Protobuf error detail so both transports report the same
stable code. Transport-specific status is idiomatic; the application code is not.

The `Conflict` category splits **deterministically by stable error code**, not by message text.
The rule: if the entity the operation would create already exists, the status is `ALREADY_EXISTS`
(uniqueness); if the operation is rejected because the current state does not permit it, the status
is `FAILED_PRECONDITION` (state). Every `Conflict` error code is assigned to exactly one list
(pinned against `src/application/errors.rs` by `tests/proto_contract.rs`):

| Error code | gRPC status | Rationale |
| --- | --- | --- |
| `repository_identity_conflict` | `ALREADY_EXISTS` | Canonical identity already registered (uniqueness) |
| `project_slug_conflict_error` | `ALREADY_EXISTS` | Slug already registered (uniqueness) |
| `branch_already_exists_error` | `ALREADY_EXISTS` | Branch already exists (uniqueness) |
| `active_run_exists` | `ALREADY_EXISTS` | An active run for the same scope already exists (uniqueness) |
| `chunk_conflict` | `ALREADY_EXISTS` | Chunk insert conflicted on an existing identity (uniqueness) |
| `branch_default_conflict_error` | `FAILED_PRECONDITION` | Repository already has a default branch (state) |
| `branch_mismatch` | `FAILED_PRECONDITION` | Requested branch does not match the checkout (state) |
| `invalid_run_transition_error` | `FAILED_PRECONDITION` | Run lifecycle does not permit the transition (state) |
| `run_not_active_error` | `FAILED_PRECONDITION` | Run is not in the state the operation requires (state) |

A `Conflict` code that appears in neither list is a contract violation in the projection table
itself: the runtime must report `INTERNAL` rather than guess a status, and the contract test fails
closed rather than letting the two definitions drift. Errors outside the application taxonomy
(driver text, panics) project to `INTERNAL` with the stable code, never with raw implementation
detail (§7.2 rule 8).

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

The current Rust HTTP indexing handler **awaits the complete indexing operation**. The
`repository_index` REST handler delegates to `ApplicationService::index_repository`
(`services/code-memory-rs/src/application/service.rs`, extracted from the former `api.rs` by P4a),
which builds `IndexingOptions`, constructs a `RepositoryIndexer`, and `.await`s `index(...)` before
responding. There is no job queue, no worker, no event stream, and no replay.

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

## 10. Dashboard framework policy and communication boundaries (PD-29)

### 10.1 Invariants

The Dashboard remains:

- independently deployable;
- operator-facing initially;
- independent of Python and Rust Core availability;
- able to connect to multiple Core instances;
- a **control plane**, not a proxy for agent traffic;
- unable to write directly to Core-owned PostgreSQL tables.

Its backend is a framework-independent application layer (PD-27). The Dashboard is **not** a
mandatory path between agents and Cores: agent traffic reaches Cores directly.

### 10.2 The three distinct boundaries

There are **three** communication boundaries in the Dashboard architecture. They are independent of each
other, and conflating any two of them produces the same mistake — treating one transport as the only
definition of a capability.

#### Boundary 1 — Dashboard UI ⇄ Dashboard server

- **Dioxus Fullstack** is used for UI-specific server interactions.
- **Dioxus server functions are an implementation mechanism, not the sole definition of Dashboard
  capabilities.** Every capability reachable through a server function is also reachable through the
  public interfaces in Boundary 2.
- Server functions do not bypass authorization or validation (§10.5 rule 6).

#### Boundary 2 — External clients ⇄ Dashboard

- **Framework-independent REST/JSON and gRPC/Protobuf**, including appropriate streaming.
- Consumable **without Dioxus**.
- A **Leptos client, or any other HTTP/gRPC client, must not require Dioxus server-function
  compatibility.** External clients depend on the published wire contracts (§7.1), never on the UI
  framework's internal call mechanism.

#### Boundary 3 — Dashboard backend ⇄ Core services

- **REST/JSON and gRPC/Protobuf**, with appropriate streaming for long-running operations.
- The Dashboard consumes Core capabilities through **service interfaces** only.
- **No direct Core PostgreSQL table or vector-collection access.** The Dashboard does not open the Core
  database, does not issue Qdrant queries, and does not depend on Core schema details.

### 10.3 Dashboard backend requirements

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

### 10.4 Logical boundary diagram

```text
                            Dashboard UI
                        (Dioxus Fullstack)
                                |
                   Dioxus server functions
                   (Boundary 1 — UI-specific)
                                |
                        Dashboard Application
            (framework-independent application layer)
                                |
              +-----------------+-----------------+
              |                                   |
       REST Adapter                         gRPC Adapter
       (Dashboard REST/JSON)             (Dashboard gRPC/Protobuf)
              |                                   |
   Boundary 2 — external clients          Boundary 2 — external clients
   (Leptos, any HTTP client)              (any gRPC client;
                                            consumable without Dioxus)

        The same application services are reached through both
        adapters, so a capability exposed by a Dioxus server
        function is also exposed through REST and gRPC.
                                |
              +-----------------+-----------------+
              |                                   |
        Core REST Client                     Core gRPC Client
              |                                   |
              +-----------------+-----------------+
                                |
                          Core Registry
                                |
              +-----------------+-----------------+
              |                 |                 |
        Python Core        Rust Core        Other Cores

        Boundary 3 — service interfaces only; no direct Core
        PostgreSQL table or vector-collection access.
```

Boundary 1 (Dashboard UI ⇄ Dashboard server) and Boundary 2 (external clients ⇄ Dashboard) are the
**upper** half of the diagram; Boundary 3 (Dashboard backend ⇄ Core services) is the **lower** half.
Both adapters in each half reach the **same** Dashboard application services.

This diagram is **logical**. It does **not** mandate that every UI interaction traverse an external
REST endpoint. UI-specific interactions may use Dioxus server functions; the requirement is that the
capability itself is also exposed through the framework-independent interfaces so external clients are
not dependent on the UI framework.

The diagram also shows that agent traffic does not pass through this path at all: agents reach Cores
directly, and the Dashboard is a control plane rather than a proxy (§10.1, §10.5 rule 9).

### 10.5 Mandatory boundary rules

1. **Dioxus is strictly required for the Dashboard UI.** Leptos, React, Vue, and other UI frameworks are
   not substitutes for the Dashboard UI (PD-29).
2. **Dioxus Fullstack is approved for UI-specific server interactions** within the Dashboard's web
   deployment.
3. **The Dashboard backend application layer is independent of Dioxus types and server functions.** The
   application layer does not import UI-framework types into its contracts (§7.1).
4. **REST and gRPC expose the same Dashboard application services.** Both adapters map to one shared
   application layer (§7.1.1 rule 8); neither adapter owns business logic.
5. **Core communication uses service interfaces, not direct data access.** No Core PostgreSQL tables, no
   Qdrant collections (§10.2 Boundary 3).
6. **Dioxus server functions must not bypass authorization or validation.** They enter the same
   application layer through the same authorization boundary (§9) and the same validation as REST and
   gRPC.
7. **The Dashboard operates without any Core.** It starts, serves its operator interface, and reports
   Core unavailability rather than failing (§10.6).
8. **Cores operate without the Dashboard.** No Core depends on the Dashboard for startup, indexing, or
   retrieval.
9. **The Dashboard is not a proxy and not a mandatory dependency for agent-to-Core traffic.** Agents
   reach Cores directly; the Dashboard observes and controls, it does not forward (§10.1).
10. **Security boundaries are documented for both public API communication and UI communication** —
    the external API boundary (Boundary 2) and the UI boundary (Boundary 1) have distinct, documented
    trust assumptions (§9).

### 10.6 Core consumption

The Dashboard consumes Core REST and gRPC APIs through clients that share the same domain/application
semantics. The Dashboard itself must not require a Core instance to start or serve its operator
interface — it starts, degrades, and reports Core unavailability rather than failing.

### 10.7 Framework discipline

Dioxus for the Dashboard; no Leptos and Dioxus mixed in the same Dashboard application. Leptos for
other web-first implementations; Dioxus where cross-platform UI reuse is valuable, and for desktop and
mobile where appropriate.

**Leptos clarification.** Leptos may consume the Dashboard's REST/JSON as an **external web client**.
This does not introduce Leptos into the Dashboard application, and it does not require the Dioxus UI to
use REST where Dioxus Fullstack is the more suitable mechanism. Leptos is a client of the published
Dashboard contract, not a second UI framework inside the Dashboard.

---

## 11. Current implementation baseline

Verified against source at `cbd9dc0`. Statements below describe the repository as it is, not as
planned.

> **Partly superseded by P4a.** This baseline is pinned to `cbd9dc0` and is kept as a historical
> record. The rows about `api.rs` and the shared application façade describe the **pre-P4a** state:
> `src/api.rs` has since been deleted and the façade now exists (`application/`, `transport/rest/` —
> see §4.4). All other rows — gRPC not implemented, synchronous indexing, no durable events,
> Dashboard absent, Incremental Stage 0 deferred — remain accurate.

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

`check_redis()` in `services/code-memory-rs/src/main.rs` (lines 124–137) establishes a **TCP
connection** to the Redis address and immediately drops the stream. It does **not** send a Redis RESP
`PING`, and it does not parse a reply.

Documentation that describes it as a Redis protocol **ping** is incorrect. The accurate description is:
**a TCP reachability probe that closes the connection, non-fatal on failure.**

The module header comment in `main.rs` (lines 14–15) says Redis "is constructed, pinged, and closed".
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

### 12.7 Event schema evolution and retention (recommended; coalescing unresolved)

Version the event envelope so payloads can evolve without breaking consumers. Define retention per
event class and make truncation visible to replaying clients (§6.5). **Whether some event classes may be
coalesced, and which events must be durably preserved, is an unresolved design question (§6.6).** No
policy is decided here, and the §6.5 at-least-once plus `(job_id, sequence)` guarantees are unchanged.

### 12.8 Operational metrics (recommended)

Emit metrics for queue depth, event lag, worker saturation, and job recovery. These are the signals
that distinguish "slow" from "stuck".

### 12.9 Health and readiness distinction (implemented; extend)

`/health/live` reports process liveness; `/health/ready` reports dependency readiness. Keep them
distinct and do not collapse them. Health payloads must stay credential-free (§9.5).

The standard **gRPC Health Checking Protocol** is a separate concern and must not be confused with
the application-level `GetReadiness` RPC: `GetReadiness` is part of the `code_memory.v1` unary
surface (P4c scope) and projects `ApplicationService::readiness`, the same report REST
`GET /health/ready` serves. The gRPC health service instead requires googleapis imports outside
`code_memory.v1`. Its implementation phase is **not decided — deferred/unassigned**; no phase has
been authorized to implement it, and `GetReadiness` is not a substitute for it.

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

- Validate REST responses against the OpenAPI document. **Implemented (P4b, hardened in the
  P4b/P4c correction pass):** `tests/rest_contract.rs` asserts the spec's route table equals the
  canonical route table, every `$ref` resolves, every path parameter is declared, the production
  router serves exactly the documented routes (no undocumented route returns 200–405), application
  errors render the exact `{"status","error_code","message"}` body, framework rejections render their
  documented 400/415/422 bodies, every body-bearing operation's framework-rejection responses declare
  the media types Axum actually emits (`text/plain` for 400/415; both `application/json` and
  `text/plain` for 422 deserialization failures), and — gated on `CODE_MEMORY_TEST_DATABASE_URL` —
  success-path response key sets equal the documented schema properties.
- Validate gRPC messages against the `.proto` definitions. **Specification validated (P4c,
  hardened in the P4b/P4c correction pass):** `tests/proto_contract.rs` compiles
  `proto/code_memory/v1/` with the system `protoc` (skipped gracefully when absent), pins the
  package/syntax, forbids imports escaping the contract package, enforces unique field numbers, and
  asserts the service and message field sets equal the canonical `ApplicationService` surface. On
  top of that it pins **wire identity**: every message field's name, tag number, cardinality
  (singular / optional / repeated / map), and type against a canonical wire table — validated both
  against the `.proto` text and, where `protoc` exists, against the compiled `FileDescriptorSet`
  with a dependency-free descriptor reader; reserved field numbers and names are asserted never to
  be reused. The deterministic gRPC error projection of §7.4 is pinned in both directions: the
  `errors.proto` header table equals the canonical Conflict-code projection, and every
  `Category::Conflict` code constructed in `src/application/errors.rs` appears in it exactly once.
  Behavioural validation against a running gRPC server lands with the future Tonic runtime.
- Assert that both transports report the **same stable application error codes** for the same
  failure, differing only in transport status representation (§7.3, §7.4). **Validated (P4d):**
  `tests/transport_conformance.rs` runs one `ApplicationService` behind both a real Axum listener
  and a real Tonic listener over loopback TCP, and drives a single shared fixture table through
  both. For every fixture it asserts the two transports agree on the stable application error code,
  the error category, and the message, and differ only in status representation (HTTP status vs
  `tonic::Code`). Fixtures cover invalid input, unreachable-database failures, readiness, and —
  gated on `CODE_MEMORY_TEST_DATABASE_URL` — not-found/conflict failures and a successful
  cross-transport round trip. The suite reuses the existing doubles in `tests/common/mod.rs` and
  adds no test dependency.

### 13.3 Event and replay tests

Assert: sequence monotonicity per job; duplicate delivery tolerated via `(job_id, sequence)`
deduplication; resume-after-disconnect returns everything after the cursor; retention truncation is
surfaced rather than silent; and **subscription disconnect does not cancel the durable job** (§8.5).

### 13.4 Existing suites

Rust: `conformance.rs` (18), `integration_pg.rs` (4), `integration_qdrant.rs` (7),
`qualification.rs` (5), `rest_contract.rs` (11, P4b + correction), `proto_contract.rs` (12, P4c +
correction), plus lib unit tests — 118 passing ungated at the correction commit (lib 54,
application 7, conformance 18, integration_pg 4 early-return, integration_qdrant 7, qualification 5,
rest_contract 11, proto_contract 12).

### 13.5 Canonical-contract traceability (recommended)

Verify that generated specifications and generated clients are traceable to their canonical source
definitions (§7.1.1 rule 10). Assert that neither the OpenAPI document nor the `.proto` definitions are
treated as independently authoritative for application behaviour, and that both transports preserve
equivalent application semantics against shared fixtures. This is a **recommendation**; no generator is
mandated (§7.1.2).

---

## 14. Implementation dependency map

Architecture approval is **not** implementation authorization. Each stage below requires its own
owner authorization.

### 14.1 Already implemented

- Rust Core Stage C (registry, runs, chunks, sync, indexing, search, reconcile).
- Shared application layer and thin REST transport (P4a, PD-27) — see §4.4.
- REST/OpenAPI contract hardening (P4b) — hand-maintained OpenAPI 3.1 document and
  `tests/rest_contract.rs` validation suite (§5.1, §13.2, §15.4).
- Protobuf/gRPC contract **specification** (P4c) — `proto/code_memory/v1/` and
  `tests/proto_contract.rs`; no gRPC runtime (§7.1, §15.5).
- Rust vector-backend contract and Qdrant adapter.
- Existing Axum HTTP/JSON surface.
- Existing Python Core and MCP interface.

### 14.2 Next architecture prerequisites

The explicit Rust application/use-case façade (PD-27) is **no longer a prerequisite**: P4a
implemented it (§4.4). REST/OpenAPI contract hardening (P4b) is **implemented** (§5.1, §13.2,
§15.4). The Protobuf/gRPC contract **specification** (P4c) is **implemented — specification only,
no runtime** (§7.1, §15.5). Remaining:

- Shared application event definitions (P4e); the application error taxonomy half landed with P4a.
- Cross-transport conformance fixtures (P4d) — **landed**; see §13.2.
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
Stage 1's application-layer extraction has landed (P4a, §4.4); its conformance boundary lands with
stage 4 (P4d).

**Incremental Stage 0 is not a prerequisite for any stage above.** Only active-snapshot selection and
Stage 0 reconciliation/activation require the Stage 0 migration. The shared application layer,
REST/JSON/OpenAPI hardening, gRPC/Tonic transport, cross-transport conformance, the Dashboard
foundation, the multi-Core registry, and a basic durable job architecture may proceed without Stage 0.
See `platform-evolution-plan.md` §5.4 for the capability-level dependency classification.

**Durable replay dependency.** Stage 6 depends on stage 5's durable event/job capabilities, not on
Stage 0. **Destructive reconciliation** is governed by the exact approved §7.6 three-condition rule plus
the relevant implementation authorization; it is not implied by the existence of Stage 0.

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
- `check_redis()` confirmed as a TCP probe, not a RESP `PING` (`main.rs:124-137`).
- `repository_index` confirmed synchronous (`api.rs:243-269`).
- `Cargo.toml` confirmed to contain no tonic, prost, futures, tokio-stream, Dioxus, Leptos, or
  OpenAPI dependency; Axum configured with `http1` only.
- `indexing_runs` confirmed to lack lease, cancellation-request, sequence, attempt, deadline,
  trace, event-history, and outbox support; eight baseline tables total, none an event log.
- `_vector_clients()` confirmed still returning the raw client (`mcp_server.py:194-199`).
- Dioxus stable versions confirmed from crates.io: framework 0.7.10, CLI 0.7.12.
- No source, dependency, schema, migration, infrastructure, or runtime behaviour changed.

### 15.1 Revision 2 verification (correction pass)

Verified against `611c3a6e9cb22aac6f7e15bf5e0e599414582b3f`:

- `HEAD == origin/main`; clean working tree; no untracked files; divergence `0 0`.
- §5.1 no longer describes OpenAPI as the authoritative contract; §7.1 establishes the canonical
  application contract and the transport-projection model, with the mandatory rules in §7.1.1.
- §10 records the three independent Dashboard boundaries (§10.2), the logical diagram (§10.4), and the
  ten mandatory boundary rules (§10.5), plus the Leptos clarification (§10.7).
- §14.3 and `platform-evolution-plan.md` §5.4/§8 no longer gate the shared application layer, REST and
  gRPC surfaces, conformance, Dashboard work, or basic durable jobs on Incremental Stage 0.
- §6.6 records event coalescing and retention as **unresolved**, without weakening the §6.5
  at-least-once plus `(job_id, sequence)` guarantees.
- PD-6 remains **Deferred**; no owner-decision status changed; MBR-01…MBR-11 remain Proposed.
- Documentation-only: no Rust, Python, Dashboard source, dependency manifest, schema, migration,
  container, configuration, or runtime behaviour changed.

### 15.2 P4a verification record (shared application layer)

Verified against the P4a working tree on top of `e0cd4e0`:

- `cargo fmt --check`, `cargo check --all-targets`, and `cargo clippy --all-targets -- -D warnings`
  are all clean.
- Ungated `cargo test`: **90 passed, 0 failed** (lib 50, application 6, conformance 18,
  integration_qdrant 7, qualification 5). The 4 `integration_pg` tests early-return without
  `CODE_MEMORY_TEST_DATABASE_URL` and are reported as passing. The lib count includes 2 new inline
  transport tests pinning the error status/body contract and the readiness wire projection.
- Gated run (`CODE_MEMORY_TEST_DATABASE_URL` set against the test-forwarded PostgreSQL):
  `application` **6/6 passed**. `integration_pg` **3/4 passed**;
  `reconcile_classifies_backend_points_against_postgres` fails with
  `vector_store_error: Unknown collection "code_chunks"`. This is a **pre-existing defect, not a
  P4a regression**: the baseline test is byte-identical at `e0cd4e0` (verified via `git show`),
  P4a only changed its harness import, and `reconcile.rs`, `sync.rs`, and `MockBackend` are
  untouched. Root cause: the test builds a `MockBackend` without calling `ensure_collection`, so the
  reconciler's backend scroll correctly reports the unknown collection. Fixing it is outside P4a's
  behaviour-preserving scope and is recorded for a follow-up.
- Wire-contract evidence: the REST tests drive a real `axum::serve` router over TCP and assert
  status codes, the `{"status","error_code","message"}` error body, and the readiness projection;
  UUID-parse `422` behaviour is preserved.
- No schema, migration, Python, Dashboard, container, configuration, dependency-manifest, or runtime
  behaviour change. No owner-decision status changed: PD-27's architecture approval is unchanged and
  P4b–P4f remain unauthorized.

### 15.3 P4a completion record (result contracts and router ownership)

Verified on top of `af672b0`:

- **Result contracts.** `ApplicationService` now returns application result contracts
  (`ProjectResult`, `RepositoryResult`, `IndexRunResult`, `SearchResult` in
  `application/results.rs`) mapped from domain results via `From`; REST handlers serialize the
  contracts, never PostgreSQL row or domain service result types. New unit tests assert each
  contract's JSON is equal to the domain type's serialization.
- **Router ownership.** `transport::rest::router(service)` is the sole route-registration site;
  `main.rs` serves it without naming routes, and `tests/application.rs` serves the same router
  (a new ungated test asserts every production route is registered).
- `cargo fmt --check`, `cargo check --all-targets`, and `cargo clippy --all-targets -- -D warnings`
  are clean. Ungated `cargo test`: **95 passed, 0 failed** (lib 54, application 7, conformance 18,
  integration_pg 4, integration_qdrant 7, qualification 5). Gated run: `application` **7/7
  passed**; `integration_pg` **3/4 passed** with the same pre-existing
  `reconcile_classifies_backend_points_against_postgres` failure recorded in §15.2, untouched here.
- No schema, domain-service, Python, dependency, or owner-decision change; P4b–P4f remain
  unauthorized.

### 15.4 P4b completion record (REST/OpenAPI contract hardening)

Verified on top of `80b0310`:

- **OpenAPI 3.1 document.** `services/code-memory-rs/openapi/code-memory-rest.openapi.json` —
  8 paths / 10 operations / 23 schemas / 2 parameters / 2 named responses, 71 internal `$ref`s, all
  resolvable. Explicitly hand-maintained (zero new dependencies; §5.1 maintenance policy); no
  generator added, matching the crate's no-OpenAPI-dependency posture.
- **Spec validation suite.** `tests/rest_contract.rs` (9 tests): structural (document well-formed,
  all `$ref`s resolve, path parameters declared for every placeholder, spec route table equals the
  canonical route table), parity (the production `axum::serve` router answers every documented route
  with a non-404 status on fast-fail inputs; no undocumented route is served — `POST /health/live`
  empirically 405s), error contract (application errors render the exact
  `{"status":"error","error_code","message"}` body for `invalid_search_query_error` and
  `tool_input_error`; framework rejections render their documented 400/422/415 bodies), and a
  `CODE_MEMORY_TEST_DATABASE_URL`-gated drift test asserting live success-path response key sets
  equal the documented schema properties for `ProjectEnvelope` and nested `Project`.
- **Behaviour preserved.** No handler, DTO, error-mapping, route, status-code, or body change: the
  spec documents the existing wire contract, including Axum framework-level rejection statuses.
  `transport/rest/mod.rs` gained a keep-the-spec-in-sync doc note only.
- `cargo fmt --check`, `cargo check --all-targets`, and `cargo clippy --all-targets -- -D warnings`
  are clean. Ungated `cargo test`: **104 passed, 0 failed** (lib 54, application 7, conformance 18,
  integration_pg 4 early-return, integration_qdrant 7, qualification 5, rest_contract 9). Gated run:
  `rest_contract` **9/9 passed** including the PG-backed drift test; `integration_pg` **3/4** with
  the same pre-existing `reconcile_classifies_backend_points_against_postgres` failure recorded in
  §15.2, untouched here.
- No schema, domain-service, Python, Dashboard, container, configuration, dependency-manifest, or
  runtime behaviour change. No owner-decision status changed; P4c–P4f remain unauthorized.

### 15.5 P4c completion record (Protobuf/gRPC contract specification)

Verified on top of `aa67155`:

- **Versioned contract.** `services/code-memory-rs/proto/code_memory/v1/` — `code_memory.proto`
  (service `CodeMemoryService`, 9 unary RPCs, one per `ApplicationService` method, with an
  explicit RPC↔REST mapping table), `messages.proto` (19 messages mirroring the canonical result
  contracts, commands, queries, and request shapes field for field), `errors.proto` (`ErrorCategory`
  mirroring `Category` and the `ErrorDetail` structured payload of §7.4). Package `code_memory.v1`;
  proto3; explicit `optional` presence for every `Option` field; UUIDs as canonical strings and
  timestamps as RFC 3339 strings, matching the REST wire shapes; field numbering documented as
  never-reused with reservation rules.
- **Deliberate scope limits.** Unary-only (streaming is P4f, dependent on P4e's durable job model);
  no health-check service (the standard gRPC Health Checking Protocol requires googleapis imports
  outside this package, is distinct from the application-level `GetReadiness` RPC, and its
  implementation phase is deferred/unassigned); no googleapis or well-known-type imports anywhere in
  the package; no auth/idempotency/pagination fields (those are §5.2–§5.4/§9 stage scope).
- **Validation.** `tests/proto_contract.rs` (7 tests) compiles all three files with the system
  `protoc` into a descriptor set (skipped gracefully when `protoc` is absent) and pins the package,
  syntax, import isolation, field-number uniqueness, the canonical unary RPC set with exact
  request/response messages, the canonical message field sets in both directions, and the error
  category mirror. `protoc` (libprotoc 37.0) compiles the package cleanly with no warnings.
- `cargo fmt --check`, `cargo check --all-targets`, and `cargo clippy --all-targets -- -D warnings`
  are clean. Ungated `cargo test`: **111 passed, 0 failed** (adds proto_contract 7 to the P4b count
  of 104).
- **Acceptance not met, stated explicitly.** The platform-evolution plan's P4c acceptance (Tonic
  server, HTTP/2, unary RPC) is **not** implemented; this stage delivers the versioned wire
  contract specification and its validation only. A gRPC runtime requires its own implementation
  authorization.
- No Cargo dependency added; no Rust source, schema, migration, Python, Dashboard, container, or
  runtime behaviour changed. No owner-decision status changed; P4d–P4f remain unauthorized.

### 15.6 P4b/P4c correction record (contract validation hardening)

Verified on top of `5df8951`, addressing three review findings only — no new architectural stage:

- **Finding 1 (P4b response completeness) — investigated, no spec change needed.** The review
  finding claimed the OpenAPI document omits response content for HTTP 400/415 framework rejections.
  Verification against the committed document and the actual Axum 0.8 router showed the spec already
  declares `text/plain` content for every 400 and 415 on the body-bearing POST endpoints, and
  declares both `application/json` and `text/plain` for the 422 deserialization-failure responses
  (Axum renders every `JsonRejection` body, including 422, as `text/plain`; the dual declaration
  covers both rejection paths). The GET
  endpoints correctly declare `application/json` only, since they accept no body. The OpenAPI file
  is **unchanged**; the finding did not reproduce against the committed spec.
- **Regression tests added anyway (P4b).** `tests/rest_contract.rs` grew from 9 to 11 tests:
  `framework_rejection_responses_declare_their_media_types` walks every body-bearing operation and
  asserts each 400/415 response declares `text/plain` with a string schema and each 422 declares
  both media types; `framework_rejections_carry_their_documented_content_type` drives the production
  router with malformed JSON, wrong content type, and type-mismatched JSON, asserting the actual
  `Content-Type` headers match the declared media types.
- **Finding 2 (P4c wire compatibility) — fixed.** `tests/proto_contract.rs` grew from 7 to 12
  tests. New guarantees: (a) a canonical wire table pins every message field's name, tag number,
  cardinality (`Singular`/`Optional`/`Repeated`/`Map`), and type; (b) the table is validated against
  the `.proto` text always, and against the compiled `FileDescriptorSet` whenever `protoc` exists —
  via a dependency-free descriptor-set reader (no new Cargo dependency), so descriptor-level checks
  run in CI; (c) map fields are recognised through their synthetic entry messages, and a synthetic
  entry leaking to top level fails the test; (d) field numbers are asserted unique, positive, and
  never reused from `reserved` ranges or names, recursively across nested messages. Existing
  package, service, RPC, import-isolation, and canonical message-set checks are preserved; the
  `protoc`-absent graceful skip is preserved for the descriptor tests. No `.proto` field number or
  type was changed.
- **Finding 3 (gRPC error mapping determinism) — fixed.** §7.4 and the `errors.proto` header now
  define a deterministic projection: the `Conflict` category splits by **stable error code**, not by
  message text — `ALREADY_EXISTS` for uniqueness conflicts (`repository_identity_conflict`,
  `project_slug_conflict_error`, `branch_already_exists_error`, `active_run_exists`,
  `chunk_conflict`) and `FAILED_PRECONDITION` for state conflicts
  (`branch_default_conflict_error`, `branch_mismatch`, `invalid_run_transition_error`,
  `run_not_active_error`). A code outside both lists is a contract violation: the runtime reports
  `INTERNAL` rather than guessing, and the contract test fails closed. The existing application
  error model already carries the stable code on every error, so **no application-contract
  adjustment was needed**. Mapping stays transport-specific: no gRPC type or dependency reaches the
  application layer. Two new contract tests pin the header table against the canonical projection
  and every `Category::Conflict` code constructed in `src/application/errors.rs` against the
  projection exactly once.
- **Verification.** `cargo fmt --check`, `cargo check --all-targets`, and
  `cargo clippy --all-targets -- -D warnings` clean. Ungated `cargo test`: **118 passed, 0 failed**
  (rest_contract 11, proto_contract 12, remainder as §15.5). `protoc` (libprotoc 37.0) compiles the
  package cleanly. Gated run with `CODE_MEMORY_TEST_DATABASE_URL`: `rest_contract` 11/11;
  `integration_pg` 3/4 with the same pre-existing
  `reconcile_classifies_backend_points_against_postgres` failure recorded in §15.2, untouched here.
- **Status preserved.** Tonic server/client adapters, HTTP/2 gRPC runtime endpoints, streaming RPC
  runtime, and the gRPC health protocol remain **not implemented**; health protocol implementation
  remains deferred; P4d–P4f remain unauthorized. No owner-decision status changed. No Cargo
  dependency added; no handler, DTO, route, schema, migration, Python, Dashboard, container, vector
  backend, Redis, or Compose change.

### 15.7 P4c runtime completion record (unary gRPC transport)

Verified on top of `92e0712`, implementing the P4c runtime acceptance for the versioned
`code_memory.v1` contract:

- **Runtime.** `services/code-memory-rs/src/transport/grpc/` — `mod.rs` (Tonic service adapter:
  all 9 unary RPCs, one per `ApplicationService` method, with the RPC↔REST mapping table in the
  module docs; `From` projections from application results to Protobuf messages) and `errors.rs`
  (`AppError → tonic::Status` mapping implementing the §7.4 deterministic projection, including the
  `Conflict` split by stable error code with unknown codes failing closed to `INTERNAL`). Both live
  in the transport layer; no gRPC type reaches the application or domain layer, and no business
  logic is duplicated.
- **Error-detail carrier (deviation, documented).** Status details carry a serialized
  `prost_types::Any { type_url: "type.googleapis.com/code_memory.v1.ErrorDetail", ... }` rather
  than a `google.rpc.Status` envelope, because §7.1 forbids googleapis imports in the contract
  package and the standard envelope would require importing `google/rpc/status.proto`. The stable
  application code travels in the `ErrorDetail` payload either way.
- **Server wiring.** `src/main.rs` serves REST (Axum) and gRPC (Tonic) from the same
  `ApplicationService` instance: both listeners bind before serving (bind failure is fatal), a
  single broadcast channel drives graceful shutdown of both servers, and the vector backend is
  closed exactly once after both shut down. `src/config.rs` adds `CORE_GRPC_HOST`/`CORE_GRPC_PORT`
  (defaults `127.0.0.1:8002`, loopback-only; Rust Core is absent from Compose, so no container or
  Compose change).
- **Dependencies.** `tonic 0.14` (features `transport`, `codegen`, `router`), `tonic-prost`,
  `prost`, `prost-types`, `bytes`, plus `tonic-prost-build` as a build dependency; `build.rs`
  compiles the three contract protos with server and client codegen. No other dependency changed.
- **Validation.** `tests/grpc_transport.rs` (4 tests, ungated) drives a real TCP/HTTP/2 server and
  the generated client over an unreachable-database `ApplicationService`: readiness returns `OK`
  with the readiness payload; invalid UUIDs map to `INVALID_ARGUMENT`/`tool_input_error`; registry
  database failures map to `INTERNAL`/`registry_error` (the registry's `map_sqlx` classifies driver
  errors as `Internal`, correcting the earlier plan assumption of `UNAVAILABLE`); list/create RPCs
  route and project correctly. `tests/grpc_integration_pg.rs` (2 tests, PG-gated) runs the full
  lifecycle over HTTP/2 against real PostgreSQL and a temporary git checkout (create → get → list
  project, register → get → list repository, index, search, readiness) plus stable error codes for
  duplicate-slug `ALREADY_EXISTS`/`project_slug_conflict_error` and unknown-id `NOT_FOUND`.
- **Verification.** `cargo fmt --check`, `cargo check --all-targets`, and
  `cargo clippy --all-targets -- -D warnings` clean. Ungated `cargo test`: **130 passed, 0 failed**
  (adds grpc_transport 4 and grpc_integration_pg 2 — skipped without the env var). Gated run with
  `CODE_MEMORY_TEST_DATABASE_URL`:
  `grpc_integration_pg` 2/2; `rest_contract` 11/11; `proto_contract` 12/12; `integration_pg` 3/4
  with the same pre-existing `reconcile_classifies_backend_points_against_postgres` failure recorded
  in §15.2, untouched here.
- **Status preserved.** Streaming RPC, SSE, durable event replay, and reconnection remain **P4f**
  scope (dependent on P4e); the standard gRPC Health Checking Protocol remains deferred/unassigned;
  P4d–P4f remain unauthorized. No owner-decision status changed. REST behaviour is unchanged; no
  handler, DTO, route, schema, migration, Python, Dashboard, container, vector backend, Redis, or
  Compose change.

---

*End of application-transport-and-reactive-event-architecture.md*