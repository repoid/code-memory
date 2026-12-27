# Code Memory — Rust Core P4e Implementation Readiness

**Stage:** P4e — Shared Application Events and Durable Asynchronous Job Architecture
(pre-implementation design and readiness review).

**Status:** **Documentation-only.** This document records a verified repository review, a
detailed proposed design, unresolved decisions, and an implementation plan. It authorizes
nothing: no implementation, no migration, no schema change, and no owner-decision status
change was performed. Every **Recommendation** below is not binding until the owner
approves it; every **Open** item is undecided.

**Date:** 2026-12-27
**Baseline verified at authoring time:** git `main` @ `2454d62` (`test: make transport
conformance cleanup failure-safe`), clean working tree, no untracked files, `HEAD ==
origin/main`.

**Legend used throughout** (same convention as
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md)):

| Label | Meaning |
| --- | --- |
| **Verified** | Confirmed against source at the baseline commit above, with file references. |
| **Approved** | The owner has decided (see [platform-evolution-owner-decisions.md](platform-evolution-owner-decisions.md)). Binding. |
| **Recommended** | The author's proposal. **Not binding until approved.** |
| **Open** | Unresolved question. Not decided. |

**Companions:**
- [application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md) — canonical architecture; §6 (durable job/event model), §8 (job model requirements).
- [platform-evolution-plan.md](platform-evolution-plan.md) — §5.4.1 (durable asynchronous indexing), §8 (phase table, P4e/P4f rows).
- [platform-evolution-owner-decisions.md](platform-evolution-owner-decisions.md) — PD-26…PD-29.
- [decisions.md](decisions.md) — ADR-001…ADR-006 (ADR-006 governs every schema change below).
- [incremental-indexing-plan.md](incremental-indexing-plan.md) — OD register; §7.6 deletion rule (unchanged and untouched here).

---

## 1. Phase 1 — Verified current state (documentation vs implementation)

This section reconciles the historical architecture documents against the code as it
actually exists at `2454d62`. It exists so the P4e design in §2 starts from verified
facts, not from documentation that may have drifted.

### 1.1 Verified implementation inventory

All paths relative to `services/code-memory-rs/`.

**Composition and application layer (P4a — implemented).**

- **Verified.** The single application boundary is `ApplicationService`
  (`src/application/service.rs`): it holds `PgPool`, `Arc<dyn VectorStoreBackend>`,
  `Arc<dyn EmbeddingProvider>`, `Settings`, and a qualification flag, and every use case
  is one async method taking application commands and returning application result
  contracts or `AppError`.
- **Verified.** Command/query/result surface: commands `CreateProject`,
  `RegisterRepository`, `IndexRepository` (`src/application/commands.rs`); query
  `SearchCode` (`src/application/queries.rs`); results `ProjectResult`,
  `RepositoryResult`, `IndexRunResult`, `SearchResult`, `DependencyCheck`,
  `ReadinessReport` (`src/application/results.rs`, serde/chrono/uuid only — no
  transport types).
- **Verified.** Error taxonomy: `AppError { code, message, category }` with 33 stable
  codes over 5 categories (`src/application/errors.rs`); no Axum import.
- **Verified.** No `events/` module exists; the canonical architecture §4.1 target
  (`application/events/`) is still unlanded — this is precisely P4e scope.

**REST transport (P4a/P4b — implemented).**

- **Verified.** `transport::rest::router(service)` is the only route-registration site
  (`src/transport/rest/mod.rs:38-61`): 8 paths / 10 operations (two health endpoints,
  project CRUD, repository CRUD/list, `POST .../index`, `POST .../search`).
- **Verified.** `POST /projects/{project_id}/repositories/{repository_id}/index` is
  **synchronous**: the handler delegates to `ApplicationService::index_repository`,
  which builds `IndexingOptions`, constructs `RepositoryIndexer`, and `.await`s the
  full run before responding (`src/application/service.rs:94-118`).
- **Verified.** Hand-maintained OpenAPI 3.1 document at
  `openapi/code-memory-rest.openapi.json`, validated bidirectionally against the live
  router by `tests/rest_contract.rs` (11 tests; drift fails the suite).

**gRPC transport (P4c — implemented, unary only).**

- **Verified.** `transport/grpc/mod.rs` serves 9 unary RPCs of `code_memory.v1.CodeMemoryService`,
  each a one-line delegation to one `ApplicationService` method; deterministic error
  projection per the canonical architecture §7.4 (`transport/grpc/errors.rs`); error
  detail carried in a `prost_types::Any`-wrapped `ErrorDetail`.
- **Verified.** `proto/code_memory/v1/code_memory.proto` is unary-only by explicit
  scope note: "Streaming and replay (indexing progress, events) are P4f scope and
  depend on the durable job/event model (P4e)".
- **Verified.** `tests/proto_contract.rs` (12 tests) pins the canonical RPC set, message
  field sets, wire table, and error projection. **Any P4e RPC addition must update this
  pin in the same change** — the contract test fails closed otherwise.

**Dual-transport lifecycle.**

- **Verified.** `TransportLifecycle` (`src/transport/lifecycle.rs`) serves REST and gRPC
  from one `ApplicationService`; one `tokio::sync::broadcast::channel(1)` carries the
  shutdown signal; `join()` triggers the other transport's shutdown when either completes
  first and preserves first-completion failure precedence; backend close happens exactly
  once (`lifecycle::finish`).
- **Verified.** `src/main.rs` binds both listeners before serving; PostgreSQL gate is
  fail-closed before serving; Redis is a **TCP reachability probe only**, non-fatal.

**Domain services and persistence.**

- **Verified.** `src/runs.rs` implements the run state machine over the `indexing_runs`
  table: statuses `pending, running, succeeded, failed, cancelled`; transitions
  `pending → [running, failed, cancelled]`, `running → [succeeded, failed, cancelled]`;
  terminal statuses admit nothing. `create_run` resolves uniqueness conflicts to
  `active_run_exists`. The lifecycle is **driven synchronously inline by the caller**
  (the indexer) — there is no queue, worker, lease, or heartbeat anywhere in `src/`.
- **Verified.** `src/indexing.rs` runs the pipeline (git metadata → discover/chunk →
  persist chunks → embed/upsert) in-process, bounded per-batch by a
  `tokio::sync::Semaphore`; PostgreSQL-first writes; a failed vector sync leaves the run
  failed with committed chunk rows available for reconciliation.
- **Verified.** `src/pg.rs` — the ADR-006 schema gate: the Rust Core never owns schema;
  it pins `EXPECTED_SCHEMA_REVISION = "0001_baseline"` (`src/pg.rs:19`), evaluates the
  `alembic_version` table once at connect, and **fails closed for every
  database-dependent operation** when the gate is not compatible. The pool is
  `max_connections(10)`, 10s acquire timeout.
- **Verified.** The baseline schema (`services/code-memory/alembic/versions/0001_baseline.py`)
  `indexing_runs` table carries: `id`, `repository_id`, `branch_id`, `commit_sha`,
  `status`, four nullable counters/`error_message`, `started_at`, `finished_at`,
  `created_at`, `updated_at`; constraints `ck_indexing_runs_status`,
  `ck_indexing_runs_commit_sha`, `uk_indexing_runs_repo_branch_id_commit`,
  `uq_indexing_runs_active` (partial unique on `(repository_id, branch_id)` where
  status in `('pending','running')`), `ix_indexing_runs_repo_branch_time`.
- **Verified.** Grep over `src/`: **zero occurrences** of `event`, `job`, `lease`,
  `heartbeat`, `outbox`, `retention`, `subscription`; the only `broadcast` is the
  lifecycle shutdown channel; `cursor` appears only in Qdrant scroll pagination.
- **Verified.** `Cargo.toml` has no `futures`, no `tokio-stream`, no queue or event
  library. PD-28's approved consequences note that `futures` and `tokio-stream` are
  added at implementation time (P4f needs them; P4e polling paths do not strictly
  require them).

**Test inventory (verified).** 12 test files. Ungated: `application.rs`,
`conformance.rs`, `grpc_transport.rs`, `proto_contract.rs`, `transport_lifecycle.rs`,
`qualification.rs`. PostgreSQL-gated (`CODE_MEMORY_TEST_DATABASE_URL`):
`grpc_integration_pg.rs`, parts of `application.rs` / `rest_contract.rs` /
`transport_conformance.rs`. Qdrant-gated: `integration_qdrant.rs`. P4d conformance
(`transport_conformance.rs`) drives one `ApplicationService` behind a real Axum and a
real Tonic listener with shared fixtures, and provides the `ProjectTracker`
failure-safe cleanup pattern that P4e tests should reuse.

**Known pre-existing failure (unchanged).**
`tests/integration_pg.rs::reconcile_classifies_backend_points_against_postgres` fails
when gated because the shared fixture slug `rs-reconcile-classify` is never cleaned up;
recorded as a known failure unrelated to P4e. Any P4e work that touches this suite must
not attribute it to P4e changes.

### 1.2 Reconciliation notes — where the documents were right or stale

| Document claim | Verdict at `2454d62` |
| --- | --- |
| Architecture doc §4.4 (P4a implemented shape) | **Accurate.** Matches `src/application/` + `src/transport/rest/`. |
| Architecture doc §6.4 (missing job capabilities) | **Accurate.** No lease, cancellation-request, sequence, attempt, deadline, trace, event-history, or outbox support exists. |
| Architecture doc §8.1 (indexing awaits completion) | **Accurate** for both transports (`service.rs:94-118`; `transport/grpc/mod.rs` `IndexRepository`; proto comment "Synchronous in both transports"). |
| Architecture doc §11 baseline table rows describing `api.rs` / no gRPC | **Historical** — explicitly marked superseded in the document; `api.rs` is deleted and gRPC exists. |
| Architecture doc §11.2 dependency baseline (no tonic/prost) | **Stale by design** — superseded by the §15.7 P4c runtime record; tonic/prost/bytes are now declared. `futures`/`tokio-stream` are still absent — that part remains accurate. |
| Plan §8 P4e row ("Job/lease/cancellation/sequence/event schema under ADR-006; requires its own migration authorization") | **Accurate and still pending.** |
| Plan §5.4.1 constraint "existing synchronous behaviour remains available so current clients are not broken" | **Binding for P4e design** — §2.14 below preserves the synchronous path. |
| PD-28 approval record | **Approved — Option A**, with the transactional outbox explicitly recorded as a *recommendation*, not part of the approval. |

### 1.3 Capability gap for P4e

| Gap | Status | P4e disposition |
| --- | --- | --- |
| Transport-independent event definitions (`application/events/`) | Absent | §2.1–§2.3 |
| Durable job identity beyond the synchronous run row (lease, attempt, cancel-request, heartbeat, deadline, trace) | Absent | §2.4, §4 |
| Event history table + per-job sequence numbers | Absent | §2.11–§2.13, §4 |
| Worker execution, bounded concurrency, recovery | Absent | §2.7–§2.8 |
| Idempotent job submission (client key) | Partial (only `uq_indexing_runs_active`) | §2.6, §5 (open) |
| Cancellation semantics distinction (subscription vs request vs job) | Specified in architecture §8.5; not implemented | §2.9 |
| Asynchronous job operations on both transports | Absent; `POST .../index` is synchronous | §2.14, §2.15 |
| SSE / gRPC streaming, replay, reconnection | Absent — P4f scope | §6 (plan only) |
| `futures` / `tokio-stream` dependencies | Absent | P4f implementation time |

---

## 2. Phase 2 — Proposed P4e design

Everything in this section is **Recommended** unless it restates an **Approved** decision
(PD-26/27/28, ADR-001…ADR-006) or a constraint from §3.

### 2.1 Design stance

P4e makes the *existing durable run row* (`indexing_runs`) into a real durable job
record and adds the event history that rides on it. It does **not** introduce a second,
parallel "job" concept beside runs. Rationale:

- `indexing_runs` already has a validated state machine, one-active-run-per-branch
  uniqueness, REST/gRPC result projections (`IndexRunResult`), and Python-side schema
  ownership. A parallel generic `core_jobs` table would fork run identity, duplicate the
  lifecycle, and create two sources of truth for the same work item.
- The architecture document §6.4 frames the missing capabilities as columns and tables
  *around the run*, not as a replacement for it.
- If future job kinds appear (reconciliation jobs, documentation indexing), a
  job-kind abstraction can be introduced then, backed by the same event/lease machinery,
  without re-litigating this design. **Open** (recorded in §5.11) whether P4e should
  nonetheless land a thin `job_kind` discriminator column now.

### 2.2 Module layout (recommended)

```text
application/
  events.rs      # NEW: transport-independent event envelope + event catalog types
  commands.rs    # + SubmitIndexJob (async submission intent)
  queries.rs     # + GetIndexRun, ListRunEvents (polling reads for P4e)
  results.rs     # + RunEventResult, JobStateResult
jobs/            # NEW module (or application/jobs.rs): durable job runtime
  mod.rs         #   JobService: submit, claim, transition, cancel, list
  worker.rs      #   bounded worker loop: claim → execute → report → terminal
  lease.rs       #   lease acquisition, heartbeat, fencing, recovery
  dispatch.rs    #   NEW optional: in-process event fan-out reader (P4f feed source)
```

Constraints honored: no Axum/Tonic type crosses into `application/` or `jobs/`;
`jobs/` uses only `tokio`, `sqlx`, `serde`, `uuid`, `chrono`, `tracing` — all already
declared or trivially additive at implementation time.

### 2.3 Application event definitions (§2 topic 1)

**Envelope** (transport-independent, serde-serializable, versioned):

| Field | Type | Notes |
| --- | --- | --- |
| `event_type` | string constant | From the catalog below |
| `schema_version` | u32 | Envelope+payload version; starts at 1 |
| `job_id` | UUID (the run id) | Durable job identity |
| `sequence` | i64 | Monotonic per job, starting at 1, **no gaps** |
| `occurred_at` | RFC 3339 UTC | When the event happened |
| `attempt` | u32 | Attempt that produced the event |
| `progress` | optional JSON object | Progress payload; never source content, never secrets |
| `traceparent` | optional string | W3C trace context, forwarded from the submitting request (§12.1 of the architecture doc) |

**Initial event catalog** (recommended; deliberately small; extension is additive):

| Event | Class | Emitted when |
| --- | --- | --- |
| `JobSubmitted` | durable | Submission accepted (new run row committed) |
| `JobStarted` | durable | Attempt claimed the job under a lease |
| `JobProgress` | coalescible (open, §5.1) | Worker reports file/chunk/vector counters |
| `JobAttemptFailed` | durable | An attempt failed and a retry will follow |
| `JobRecovered` | durable | An expired lease was reclaimed by recovery |
| `JobSucceeded` | durable (terminal) | Terminal success committed |
| `JobFailed` | durable (terminal) | Terminal failure committed |
| `JobCancelRequested` | durable | Cancellation requested while active |
| `JobCancelled` | durable (terminal) | Terminal cancellation committed |

Terminal events (`JobSucceeded`, `JobFailed`, `JobCancelled`) are **always durable and
never coalesced or pruned ahead of the run's other terminal record** — this preserves
the architecture doc §6.6 invariant candidates. Events never carry credentials,
secrets, or source-file content (architecture §6.1).

### 2.4 Durable job model and identity (§2 topics 2, 4)

The run row **is** the job. Job identity is the existing `indexing_runs.id` (UUIDv7,
ADR-003). Ownership chain unchanged: run → `(repository_id, branch_id)` with existing
composite FK; scope rules (ADR-005) untouched.

P4e **adds columns** to `indexing_runs` (all nullable or defaulted; §4 details):

| Column | Purpose |
| --- | --- |
| `worker_id` | Identifier of the claiming worker (process-unique, e.g. UUIDv7 per worker instance) |
| `lease_epoch` | Monotonic counter bumped on every (re)lease; fencing token (§2.8) |
| `leased_at`, `lease_expires_at` | Lease window |
| `last_heartbeat_at` | Liveness signal |
| `attempt`, `max_attempts` | Bounded retries |
| `cancel_requested` | Boolean; distinct from terminal `status` (§2.9) |
| `deadline_at` | Per-job wall-clock bound (architecture §8.4) |
| `traceparent` | Inherited from submitting request |
| `idempotency_key` (+ partial unique index) | Optional client-supplied key (§2.6; open, §5.7) |
| `last_sequence` | Last committed event sequence for the job (denormalized to make sequence assignment cheap and lock-scoped) |

Job state remains the existing five-value `status` vocabulary and the existing
transition table (`src/runs.rs:29-35`). **No state-machine change** — P4e adds
execution machinery around it, so `invalid_run_transition` semantics and both transports'
existing projections stay exact.

### 2.5 Job lifecycle

```text
  (submit)          (claim)                (complete)
pending ──────▶ running ─────────────▶ succeeded
   │  ▲            │  ▲   ▲  (retry after attempt failure / lease expiry:
   │  │            │  │  │      running → pending, attempt+1, JobAttemptFailed)
   │  └─ (cancel)──┤  │  └── (cancel)
   ▼               ▼  ▼
cancelled        failed
```

`pending → cancelled` and `running → cancelled` already exist as legal transitions
(architecture §8.5). Retry re-queues the same job row (`running → pending`): this is the
**one state-machine addition** P4e requires and must be recorded as an explicit design
decision for owner review, because today `running` cannot return to `pending`
(`src/runs.rs:29-35` rejects it). Alternative: model retries as fresh run rows chained
by a `retried_from_run_id` column — rejected as the primary design because it fragments
the one-active-run uniqueness and the client-visible job identity across retries.

### 2.6 Job submission and idempotency (§2 topic 6)

- **Verified foundation.** `uq_indexing_runs_active` already prevents a second concurrent
  run per (repository, branch); `create_run` maps the violation to
  `active_run_exists` (409 / `ALREADY_EXISTS`).
- **Recommended.** Submission remains a single transaction: INSERT run row (`pending`) +
  INSERT `JobSubmitted` event + set `last_sequence = 1`. Client-supplied optional
  `idempotency_key`: when present and a run with the same key exists **and is not yet
  pruned**, return the existing run's id and state instead of inserting (200-style
  replay, not 409). Key retention is an **open decision** (§5.7).
- **Open.** Whether the idempotency key is scoped per repository, per project, or global;
  and whether mismatched request bodies under one key are an error or ignored.

### 2.7 Worker execution and bounded concurrency (§2 topic 7)

- A **WorkerPool** runs `CORE_INDEXING_WORKERS` (existing settings key, default 1)
  in-process Tokio tasks. Concurrency is bounded by configuration, never by request
  arrival (architecture §8.3).
- Claim protocol (single statement, safe under multiple workers):

  ```sql
  UPDATE indexing_runs
     SET status='running', worker_id=$w, lease_epoch=lease_epoch+1,
         leased_at=now(), lease_expires_at=now()+$lease,
         attempt=attempt+1, started_at=COALESCE(started_at, now())
   WHERE id = (
     SELECT id FROM indexing_runs
      WHERE status='pending' AND (lease_expires_at IS NULL OR lease_expires_at < now())
      ORDER BY created_at
      FOR UPDATE SKIP LOCKED
      LIMIT 1)
  RETURNING *;
  ```

  followed by the `JobStarted` event insert **in the same transaction** (§2.14).
- The existing `IndexingOptions` per-batch semaphore stays the intra-job bound; the
  worker pool is the inter-job bound. Pipeline staging (discovery/embed/persist overlap
  across jobs) is **deferred** — plan §5.4.1 lists it as the target shape, but P4e's
  acceptance is durable lifecycle, not throughput.
- The worker observes `cancel_requested` at batch boundaries (between semaphore
  acquisitions), not mid-batch, so cancellation is prompt-but-graceful.

### 2.8 Leases, heartbeats, retries, crash recovery (§2 topic 8)

- **Lease.** `lease_expires_at = now() + CORE_JOB_LEASE_SECONDS` (recommended default
  120s; **open**, §5.5). Heartbeat: every `CORE_JOB_HEARTBEAT_SECONDS` (recommended 30s)
  the worker extends the lease **and** commits any accumulated progress in one
  transaction; a progress update doubles as a heartbeat, so an active worker need not do
  two writes.
- **Fencing.** Every worker write carries `(job_id, worker_id, lease_epoch)` in its WHERE
  clause. A write that matches zero rows means the lease was lost or stolen: the worker
  treats this as fatal for that attempt, emits nothing further, and the job is either
  already re-leased or pending recovery. This makes a resurrected/stalled worker unable
  to corrupt state after its lease expires — the classic dual-worker hazard.
- **Recovery.** Two triggers:
  1. **Startup sweep** — at boot, any `running` row with an expired lease is
     transitioned `running → pending` (`attempt+1` if retries remain, else `failed`) with
     a `JobRecovered` event.
  2. **Periodic sweeper** — a low-frequency Tokio task re-checks expired leases while the
     process runs (also catches a worker task that died without process exit).
- **Retries.** Bounded by `max_attempts` (recommended default 3; **open**, §5.4). Only
  retryable failure classes are retried (classification **open**, §5.4); e.g. embedding
  provider unavailability is retryable, invalid input or repository errors are not.
  Retried jobs re-enter `pending` and are re-claimable by any worker. Re-execution safety
  rides on the existing design: UUIDv7 chunk ids and PostgreSQL-first writes make
  re-transfer idempotent (plan §5.4.1).

### 2.9 Cancellation (§2 topic 9)

Three operations stay distinct (architecture §8.5), now with concrete mechanics:

| Operation | Mechanism | Job effect |
| --- | --- | --- |
| Subscription disconnect | Drop the in-process subscriber (P4f) | **None** |
| Request cancellation | Tokio task cancellation of the submitting HTTP/gRPC handler | **None** (job already durable) |
| Job cancellation | `POST` cancel operation sets `cancel_requested = true` + `JobCancelRequested` event (one transaction) | Worker observes at next batch boundary, emits progress/cancel-check, commits `running → cancelled` + `JobCancelled` |

**Cancellation races** (recorded as **open**, §5.6): cancel arriving concurrently with
terminal success. Recommended rule: **terminal state wins** — the cancel operation
re-reads status inside its transaction and returns the current terminal state (idempotent
no-op semantics) if the run is already terminal; `cancel_requested` on a terminal row is
rejected with `invalid_run_transition`-class error. The worker's own terminal transition
likewise re-checks `cancel_requested` first inside the completing transaction, so at most
one terminal outcome is committed per attempt (database-enforced by the conditional
UPDATE).

### 2.10 Durable progress reporting (§2 topic 10)

Progress is committed to PostgreSQL, never only to a channel: counter columns on the run
row (`files_indexed`, `chunks_total` already exist) are updated in the same transaction
as the `JobProgress` event (§2.14). A client that never subscribes can still poll run
state and get accurate counters — this satisfies plan §5.4.1 "observable through the same
operational surface". Whether `JobProgress` events may be coalesced (drop intermediate
rows, keep the latest counters) is **open** (§5.1).

### 2.11 Event sequence numbers and ordering (§2 topic 11)

- Per job: `sequence` starts at 1 and increases by exactly 1 — **no gaps**, enforced by
  assignment inside the job row's lock:

  ```sql
  SELECT last_sequence + 1 FROM indexing_runs WHERE id = $job FOR UPDATE;
  -- then INSERT INTO job_events (job_id, sequence, ...) VALUES ($job, $seq, ...);
  -- then UPDATE indexing_runs SET last_sequence = $seq WHERE id = $job;
  ```

  All event inserts for a job occur in transactions that hold the job row lock, so
  sequences are gapless and monotonic without a global sequence generator.
- Global (BIGSERIAL-style) event ids are **rejected**: they create gaps across jobs and
  make "replay everything after cursor N" ill-defined per job. The event row still gets
  a UUIDv7 primary key (ADR-003) for cross-store identity; ordering uses `(job_id,
  sequence)`.
- **At-least-once** is the delivery contract; **exactly-once is not claimed** (approved
  direction, architecture §6.5). Duplicates are expected at the subscriber edge and
  deduplicated by `(job_id, sequence)`.

### 2.12 At-least-once delivery and consumer deduplication (§2 topic 12)

- The server guarantees: durable events are committed before any notification of them;
  notifications may be lost, duplicated, or reordered; replay from any retained sequence
  is authoritative.
- Consumers (P4f SSE/gRPC subscribers, P4e pollers) deduplicate on `(job_id, sequence)`
  and must treat a repeated sequence as ignorable, not an error.
- No component may infer "delivered" from "notified". Redis (optional) may carry
  wake-up hints only — never the authoritative record (constraint §3).

### 2.13 Event persistence and replay (§2 topic 13)

- `job_events` is append-only for a job's lifetime; pruning follows the retention policy
  (**open**, §5.2). Pruning removes events but **never** removes the run row or its
  terminal state; a run's terminal event is pruned only under the same retention window
  as everything else, and replay behavior after truncation is explicitly reported
  (§5.8), never silently truncated.
- Replay read path: `SELECT ... WHERE job_id=$j AND sequence>$cursor ORDER BY sequence`
  — served in P4e by a bounded unary polling operation, and in P4f by SSE
  (`Last-Event-ID`) and gRPC server-streaming with a resume cursor.

### 2.14 Transaction boundaries and outbox (§2 topics 14, 15)

**Recommended: same-transaction event log; no separate outbox table.**

Because events live in the same PostgreSQL database as job state, the atomicity problem
the outbox pattern solves collapses: every state transition and its event row commit in
**one** transaction. An event can never describe a state that did not commit, and a
committed state cannot lose its events.

| Operation | Single transaction |
| --- | --- |
| Submit | INSERT run (`pending`) + `JobSubmitted` event |
| Claim | Conditional UPDATE (`pending → running`, lease) + `JobStarted` event |
| Progress | UPDATE counters + `JobProgress` event + heartbeat columns |
| Retry re-queue | UPDATE (`running → pending`) + `JobAttemptFailed` event |
| Recovery | UPDATE (`running → pending`/`failed`) + `JobRecovered` event |
| Terminal | Conditional UPDATE (fenced) + `JobSucceeded`/`JobFailed`/`JobCancelled` |
| Cancel request | UPDATE `cancel_requested` + `JobCancelRequested` event |

**Rejected alternative (recorded for the record):** a separate `job_outbox` table plus a
dispatcher that forwards rows to channels and marks them dispatched. It adds a table,
write amplification, and a dispatch-cursor crash window, and buys nothing when the
"downstream" is the same database. It would only become relevant if events must be
published to an **external** broker — out of scope (no such requirement exists; Redis
stays optional and hint-only). The architecture doc §6.3 recorded the outbox as a
recommendation; this design proposes the simpler equivalent and flags the deviation for
owner acknowledgment rather than silently retiring the recommendation.

**In-process dispatch (P4f feed).** A `dispatch.rs` reader task tails new events for
active jobs (`sequence > last_sequence`, bounded poll interval) and pushes them into
bounded per-subscriber channels. If the reader restarts, it re-reads from
PostgreSQL — the event table **is** the replayable feed; no dispatch cursor is durable.
PostgreSQL `LISTEN/NOTIFY` may be used purely as a wake-up hint (same "hint, not
authority" principle as Redis); payloads never ride on NOTIFY.

### 2.15 Backpressure and bounded queues (§2 topic 16)

| Boundary | Mechanism | Overflow behavior |
| --- | --- | --- |
| Request → submission | Bounded sqlx pool (10 connections) | Requests queue on pool acquire (10s timeout), then `503`-class `Unavailable` |
| Worker claim | `FOR UPDATE SKIP LOCKED` + fixed worker count | No queue in memory at all; backlog lives in `pending` rows |
| Intra-job pipeline | Existing per-batch semaphore | Batch-level bounded |
| Event fan-out (P4f) | Bounded `tokio::sync::mpsc` per subscriber | Slow subscriber: drop *live* notifications for that subscriber and mark its stream "resync required" (P4f closes the stream with a resume hint); durability unaffected because PostgreSQL is authoritative |
| Dispatch reader | Single task, bounded poll batch | Never outruns persistence — it reads only committed rows |

No unbounded channel anywhere; no important event is silently dropped from durable
storage (architecture §8.4).

### 2.16 Failure handling and partial progress (§2 topic 17)

Unchanged domain semantics, now crash-safe: chunks commit PostgreSQL-first; a vector-sync
failure fails the run with committed rows preserved for reconciliation (`src/indexing.rs`
pipeline doc). P4e adds: partial counters survive a crash (they are committed with the
progress transaction); a reclaimed attempt starts from the repository's current checkout
as a fresh full attempt (re-running is safe per UUIDv7 idempotency); `error_message`
remains the human-readable terminal detail. `deadline_at` expiry is classified as a
retryable timeout when attempts remain, else terminal failure.

### 2.17 Observability (§2 topic 18)

- `tracing` spans: `job.claim`, `job.attempt`, `job.transition`, `job.recover`; fields
  `job_id`, `attempt`, `lease_epoch`, `worker_id`. The `traceparent` column links a
  job's events to the submitting request's trace (architecture §12.1).
- Operational reads without log-spelunking: queue depth = `count(*) where status in
  (pending, running)`; stale-job detection = `running` rows with `last_heartbeat_at`
  older than the lease window; surfaced through run queries and (recommended) a future
  metrics endpoint — **open** whether P4e adds a `/metrics`-style endpoint or defers all
  metrics (§5.9).
- Health: `/health/ready` gains no new hard dependency. Job-table absence is a schema
  gate matter (§4.5), not a readiness probe change.

### 2.18 REST and gRPC compatibility (§2 topic 19)

**Preserved (binding, plan §5.4.1):** the existing synchronous `POST .../index`
behavior and `IndexRepository` RPC remain available and unchanged. P4e is **additive**:

| Operation | REST (new) | gRPC (new) | Purpose |
| --- | --- | --- | --- |
| Submit async job | `POST /projects/{p}/repositories/{r}/index-requests` → `202` + run id | `SubmitIndexJob` → run id + state | Durable submission; honors idempotency key |
| Get job state | `GET /projects/{p}/index-runs/{run_id}` | `GetIndexRun` | Poll state + counters (run queries already exist in `src/runs.rs`) |
| List runs | `GET /projects/{p}/repositories/{r}/index-runs` | `ListIndexRuns` | History (bounded page) |
| Cancel job | `POST /projects/{p}/index-runs/{run_id}/cancel` | `CancelIndexJob` | §2.9 |
| Poll events | `GET /projects/{p}/index-runs/{run_id}/events?after_sequence=N` | `ListRunEvents` (unary, bounded batch) | P4e polling; P4f upgrades to streams |

- The OpenAPI document, `tests/rest_contract.rs` route tables, and the
  `tests/proto_contract.rs` canonical RPC pin **must be updated in the same commit** as
  the route/RPC additions; both suites fail closed on drift.
- New stable error codes (taxonomy extension, additive): `job_not_found`,
  `job_cancel_not_permitted`, `events_retention_truncated` (replay-cursor-behind-retention,
  §5.8). gRPC projections follow the §7.4 rule: `job_not_found` → `NOT_FOUND`;
  the other two are state conflicts → `FAILED_PRECONDITION`. The projection tables in
  §7.4 and `errors.proto` headers are updated with them.
- Exact REST route naming is **open** (recorded §5.10) — nested-under-repository vs
  project-level `index-runs` resource. The design above assumes project-level
  `index-runs` because a run is addressed by its own id.

### 2.19 P4f compatibility (§2 topic 20)

P4e deliberately lands everything P4f needs, minus the streaming edges:

- SSE: reads the same `job_events` table; `Last-Event-ID` maps to `sequence`; the P4f
  handler is a thin adapter over an application-layer "subscribe to events after
  sequence" use case.
- gRPC streaming: `SubscribeRunEvents(run_id, after_sequence) server-streams` — additive
  RPC; unary P4e `ListRunEvents` stays available for simple clients.
- Cancellation independence: subscriber disconnect drops only the bounded channel
  (§2.15); the job runtime never observes subscribers.
- Retention/truncation surfacing (§5.2, §5.8) is designed in P4e so P4f only projects it.
- Dependencies at P4f implementation time: `futures`, `tokio-stream` (PD-28 consequence).

---

## 3. Phase 3 — Architectural constraints (preserved)

Every constraint below is binding on the P4e design above and on any future implementation:

1. **PostgreSQL is authoritative** for durable job state and event history (ADR-001; PD-28).
2. **Redis must not become authoritative** for job state; it remains optional. The Rust
   Core today only TCP-probes it (`src/main.rs`); P4e adds no Redis dependency. Wake-up
   hints (if ever used) are non-authoritative.
3. **Tokio + bounded asynchronous communication** only (PD-28). No unbounded channels.
4. **No heavyweight reactive framework** (PD-28; Option C rejected by the owner).
5. **Cancellation independence**: subscription disconnect ≠ request cancellation ≠ job
   cancellation (§2.9; architecture §8.5).
6. **Sequence numbers support reliable replay**: per-job, gapless, monotonic (§2.11).
7. **At-least-once only**; exactly-once is not claimed; `(job_id, sequence)` dedup is the
   consumer contract (§2.12).
8. **Transport types stay in adapters** (PD-27): no Axum/Tonic type in `application/` or
   `jobs/`.
9. **Python/Rust independence preserved**: the Python service and its MCP surface are not
   modified by P4e; the shared database schema remains Python-alembic-owned (ADR-006);
   PD-25 remains unapproved and untouched.
10. **No Dashboard dependency**: nothing in P4e references `services/dashboard` (which
    does not exist) or Dashboard boundaries beyond consuming Cores through REST/gRPC.
11. **Incremental Indexing Stage 0 not required**: P4e uses no snapshot state (plan §5.4
    dependency classification). PD-6 remains Deferred; the §7.6 three-condition deletion
    rule and all OD-register ownership rules are untouched by this document.
12. **ADR-006**: every schema change in §4 requires separate migration authorization; no
    migration is created or executed by this task.

---

## 4. Phase 4 — Database and migration design

### 4.1 Proposed schema (one new Alembic revision after `0001_baseline`)

All DDL is additive. PostgreSQL dialect; UUIDv7 application-generated (ADR-003).

**Table `job_events` (new):**

| Column | Type | Notes |
| --- | --- | --- |
| `id` | `uuid` PK | UUIDv7, application-generated |
| `job_id` | `uuid` NOT NULL | FK → `indexing_runs.id` ON DELETE RESTRICT |
| `sequence` | `bigint` NOT NULL | Per-job, ≥ 1 |
| `event_type` | `varchar(64)` NOT NULL | Catalog constant (§2.3) |
| `schema_version` | `integer` NOT NULL DEFAULT 1 | Envelope version |
| `attempt` | `integer` NOT NULL | Attempt that emitted it |
| `occurred_at` | `timestamptz` NOT NULL | |
| `payload` | `jsonb` NOT NULL DEFAULT '{}' | Progress/trace data; size-bounded (§5.3) |
| `traceparent` | `varchar(255)` NULL | |
| `created_at` | `timestamptz` NOT NULL | Insert time (pruning uses this) |

Constraints and indexes:

- `UNIQUE (job_id, sequence)` — the replay/dedup contract, database-enforced.
- `CHECK (sequence >= 1)`, `CHECK (event_type <> '')`.
- Index `(job_id, sequence)` is provided by the unique constraint.
- Index `(created_at)` or partial `(status)`-joined pruning index — exact pruning index
  shape follows the retention decision (§5.2); recommended `(job_id, created_at)` to make
  per-job pruning cheap.
- FK `ON DELETE RESTRICT` — events outlive nothing implicitly; run deletion (if ever
  authorized; none is) must handle events explicitly.

**Table `indexing_runs` (extended columns — all additive, nullable or defaulted):**

| Column | Type | Default |
| --- | --- | --- |
| `worker_id` | `uuid` NULL | — |
| `lease_epoch` | `bigint` NOT NULL | 0 |
| `leased_at` / `lease_expires_at` / `last_heartbeat_at` | `timestamptz` NULL | — |
| `attempt` | `integer` NOT NULL | 0 |
| `max_attempts` | `integer` NOT NULL | 3 (per-job override possible) |
| `cancel_requested` | `boolean` NOT NULL | false |
| `deadline_at` | `timestamptz` NULL | — |
| `traceparent` | `varchar(255)` NULL | — |
| `idempotency_key` | `varchar(128)` NULL | — |
| `last_sequence` | `bigint` NOT NULL | 0 |

New indexes/constraints:

- Partial unique: `uq_indexing_runs_idempotency ON indexing_runs (idempotency_key) WHERE
  idempotency_key IS NOT NULL` — scope of the key (global vs per-repository) is **open**
  (§5.7); global is the recommendation because it simplifies replay semantics.
- Partial index for claim/recovery scans:
  `ix_indexing_runs_claim ON indexing_runs (created_at) WHERE status = 'pending'`, and
  `ix_indexing_runs_lease ON indexing_runs (lease_expires_at) WHERE status = 'running'`.
- `CHECK (attempt >= 0)`, `CHECK (last_sequence >= 0)`, `CHECK (lease_epoch >= 0)`.
- **No change** to `ck_indexing_runs_status` values or the transition vocabulary — except
  the §2.5 note that `running → pending` (retry re-queue) becomes a legal application
  transition. The database CHECK constraint does not encode transitions, so **no
  constraint change is needed**; the transition table in `src/runs.rs` changes in code.

**Optional (open, §5.11):** `job_kind varchar(32) NOT NULL DEFAULT 'indexing'` on
`indexing_runs` — recommend **deferring** unless P4e implementers find a concrete
second job kind.

**Rejected:** a separate `core_jobs` table (§2.1); a separate `job_outbox` table (§2.14);
a global events sequence (§2.11).

### 4.2 Relationships

```text
projects ──< repositories ──< repository_branches ──< indexing_runs ──< job_events
                                                  (job_id FK)          (UNIQUE job_id,sequence)
```

No new ownership edges; ADR-005 row-level scoping is inherited through the existing FK
chain. `job_events` inherits scope through `job_id → indexing_runs → repository_branches`.

### 4.3 Job/event transaction boundaries

Exactly the table in §2.14. Additional rule: **no transaction may hold the job row lock
across any I/O that is not a database write** — event inserts and counter updates are
short transactions; all long work (git, embedding, Qdrant) happens outside transactions,
with progress committed between batches. This keeps lock contention bounded under the
10-connection pool.

### 4.4 Migration ordering and rollback

- **Ordering:** a single new Alembic revision (proposed name `0002_durable_job_events`)
  applied by the operator via `alembic upgrade head` **before** deploying a service
  binary that uses the new columns (ADR-006: no auto-apply; migrate-then-deploy).
  Existing `0001_baseline` databases upgrade in place; no backfill is required (all new
  columns are nullable or defaulted; existing rows read as "no lease, attempt 0, no
  cancel request, last_sequence 0").
- **Rollback (`alembic downgrade`):** drops `job_events`, drops the new columns and
  indexes from `indexing_runs`. **Data-loss note:** downgrade destroys event history and
  lease/cancellation state; this must be stated in the migration docstring. A
  downgrade while jobs are active would orphan in-flight work — the downgrade procedure
  should require a drained queue (operator-checked), recorded in the migration runbook.
- **Compatibility:** additive-only means the *old* service binary keeps working against
  the new schema (it ignores new columns) — safe for mixed-version deploys and for the
  Python service, which never reads the new columns. The *new* binary requires the new
  schema, which the schema gate enforces (§4.5).

### 4.5 Schema-gate impact (important, cross-service)

- **Verified:** Rust pins `EXPECTED_SCHEMA_REVISION = "0001_baseline"` (`src/pg.rs:19`);
  the Python `SchemaGate` pins its own expected revision the same way (ADR-006).
- Applying `0002` changes `alembic_version` to `0002_...`, which makes the **current**
  binaries' gates report incompatible and fail closed. Therefore the revision bump and
  the gate-pin update in **both** services must ship together with the migration in the
  deploy sequence. This is a code change inside the P4e implementation authorization —
  it is called out here because it is the single most likely way a schema rollout breaks
  a running deployment.
- Python's gate pin update is a Python **source** change; it is listed under
  implementation authorization, not performed by this task, and does not touch Python
  behavior beyond the expected-revision constant.

### 4.6 Growth and retention implications

- **Event volume estimate:** per indexing run, P4e produces `1 (submitted) + attempts ×
  (1 started [+1 attempt-failed if retried]) + progress events + 1 terminal`. With
  progress coalescing recommended at ≤1 event per second per active job (§5.1), a
  30-minute run yields roughly 60–200 event rows, ~0.5–1 KB each — **tens to low
  hundreds of KB per run**. Uncoalesced per-file progress would multiply this by the file
  count; that is the main cost driver the coalescing decision controls.
- `indexing_runs` growth is unchanged by P4e (one row per run, wider columns).
- **Retention (open, §5.2):** recommended baseline — prune non-terminal event classes for
  terminal jobs after a configurable window (default 30 days), **always retain the run
  row and its terminal event** (or the run row alone with terminal state; the terminal
  event itself is small and recommended for retention). Pruning is a periodic maintenance
  task, not a trigger; exact mechanism follows the decision.
- **Replay after truncation (open, §5.8):** recommended — a replay request whose cursor
  is below the lowest retained sequence receives an explicit
  `events_retention_truncated` error carrying the lowest retained sequence, so the client
  can resync from current state instead of silently missing events.

### 4.7 Migration safety and test strategy (proposed)

1. Gated integration tests (`CODE_MEMORY_TEST_DATABASE_URL`) run against a database
   migrated to `0002`: sequence monotonicity/gaplessness under concurrent event
   inserts; `UNIQUE (job_id, sequence)` enforcement; fencing UPDATEs rejecting stale
   `lease_epoch`; claim protocol under two concurrent workers (`SKIP LOCKED`); idempotent
   submit replay.
2. Schema-gate tests: new binary + old schema → `schema_incompatible` fail-closed; new
   binary + new schema → compatible (extend the existing `integration_pg.rs` schema
   contract test).
3. Crash-recovery tests: kill a worker mid-run in a test harness; assert lease expiry →
   sweep → `JobRecovered` → bounded retry → terminal state; assert no duplicate terminal
   events.
4. Retention tests: insert events beyond a test retention window; assert pruning removes
   coalescible classes, retains terminal/durable classes, and replay reports truncation.
5. Existing suites must stay green: `rest_contract`, `proto_contract`,
   `transport_conformance` are extended (not weakened) with the new operations.

### 4.8 Schema changes requiring separate ADR-006 approval (explicit list)

Under ADR-006, **each item below requires separate owner authorization** before any
migration file is written or executed:

1. New Alembic revision `0002_durable_job_events` (proposed name) containing:
   - new table `job_events` (+ unique constraint, checks, indexes, FK);
   - new columns on `indexing_runs` (§4.1 table);
   - new partial unique index `uq_indexing_runs_idempotency` (subject to §5.7 scope
     decision);
   - new partial indexes `ix_indexing_runs_claim`, `ix_indexing_runs_lease`.
2. Operator execution of that revision (`alembic upgrade head`) in every environment.
3. Consequential code changes shipped in the same authorization: Rust
   `EXPECTED_SCHEMA_REVISION` bump (`src/pg.rs`) and the equivalent Python schema-gate
   pin update.
4. Any decision that alters the list above (e.g. adding `job_kind`, changing the
   idempotency-key scope, adding a pruning column) is a change to this approval scope and
   must be re-listed.

**Not** requiring ADR-006 approval (but requiring ordinary implementation authorization):
all Rust application/worker/transport code, the `src/runs.rs` transition-table change
(`running → pending`), OpenAPI/proto updates, and test additions.

No migration file exists, and no database was touched, in producing this document.

---

## 5. Phase 5 — Unresolved decisions

None of these is decided by this document. Each entry lists alternatives, trade-offs, the
author's recommendation, and the cost of postponing. **Recommendations are not approvals.**

### 5.1 Event coalescing policy *(carried open from architecture §6.6)*

- **Alternatives:** (A) persist every event, no coalescing; (B) coalesce `JobProgress`
  only (latest-wins per job, sequence still allocated per emitted event); (C) coalesce
  before persistence (worker skips writing a progress event if a newer one will
  supersede it within a time window).
- **A:** simplest, fully auditable; cost: table growth proportional to progress volume.
  **B:** bounded growth; sequences stay gapless because coalescing happens *after* the
  decision to emit (no gaps — the worker simply emits less often); clients can detect
  skipped updates only via counters, not sequences. **C:** smallest table; cost:
  "skipped" is invisible and sequence semantics get subtle.
- **Recommendation:** **B** — coalesce at the producer by emitting `JobProgress` at a
  bounded rate (≤1/second per job) while keeping every *emitted* event durable and
  gap-sequenced. Preserves all §6.5 invariants.
- **Postponement cost:** schema is unaffected either way; but worker reporting code and
  retention sizing cannot be finalized, so this should be decided **before** P4e worker
  implementation starts.

### 5.2 Event retention and pruning

- **Alternatives:** (A) retain forever; (B) age-based pruning of non-terminal classes
  after terminal state (configurable window); (C) age-based pruning of all classes;
  (D) per-class retention.
- **Recommendation:** **B**, default 30 days, configurable; terminal events and run rows
  retained. Pruning is a periodic task in the worker runtime (or a documented operator
  job) — **open** whether in-process or operator-run.
- **Postponement cost:** table growth is unbounded in the interim; P4f replay semantics
  need *some* answer to "what happens when the cursor is gone" (§5.8), so this and §5.8
  should be decided together before P4f.

### 5.3 Maximum event payload size

- **Alternatives:** hard byte cap enforced in the application layer (recommended 4 KB
  per event payload; larger progress detail goes into counters, not JSON); or no cap with
  review-only guidance.
- **Recommendation:** 4 KB cap + a stable `InvalidInput`-class error if exceeded. Events
  must never carry source content, so the cap cannot break legitimate payloads.
- **Postponement cost:** low; but a cap decided after implementation may require a
  backfill/validation pass. Decide before P4e worker code lands.

### 5.4 Retry classification and backoff

- **Alternatives:** (A) fixed max_attempts, immediate re-queue; (B) fixed attempts with
  exponential backoff via `deadline`/next-eligible-at; (C) classify errors into
  retryable/non-retryable, then (A) or (B).
- **Recommendation:** **C + B** — classify at the failure site (embedding/vector
  unavailability retryable; validation/identity errors not), exponential backoff
  (e.g. 30s × 2^attempt, capped), `max_attempts = 3`. Requires either a
  `next_attempt_at` column or reuse of `lease_expires_at` semantics — column choice is an
  implementation detail inside the §4.1 approval scope but should be confirmed.
- **Postponement cost:** moderate — retry behavior is core to the worker runtime; a
  later change touches the state machine and tests.

### 5.5 Lease expiration and worker recovery parameters

- **Alternatives:** short lease + frequent heartbeat (fast recovery, more writes) vs
  long lease (fewer writes, slow recovery).
- **Recommendation:** lease 120s, heartbeat 30s (progress doubles as heartbeat), startup
  sweep + 30s periodic sweeper. All configurable.
- **Postponement cost:** low — tunables, not schema. Can be decided at implementation
  time if defaults above are accepted.

### 5.6 Cancellation race conditions

- **Alternatives:** terminal-wins (recommended, §2.9) vs cancel-wins (cancel overrides a
  concurrent success) vs first-writer-wins with explicit conflict error.
- **Recommendation:** **terminal-wins with idempotent no-op cancel** on terminal rows;
  worker re-checks `cancel_requested` inside the completing transaction.
- **Postponement cost:** moderate — the conditional-UPDATE fencing in §2.8/§2.9 is the
  enforcement point; retrofitting race semantics later means touching every terminal
  path. Decide before worker implementation.

### 5.7 Idempotency-key retention and scope

- **Alternatives:** (A) key retained as long as the run row exists (simple; key table
  never grows independently); (B) bounded key window (e.g. 24h) with a separate
  `job_idempotency_keys` table and TTL pruning; (C) no client keys at all (rely only on
  `uq_indexing_runs_active`).
- **Recommendation:** **A** — store the key on the run row (no extra table), unique
  globally; a replay returns the existing run. Key reuse against a *different* work item
  (different repository/branch/commit) is rejected with a stable conflict error.
- **Postponement cost:** low for schema if A is chosen (the column is in §4.1); high if
  deferred, because C-forever leaves retrying clients with duplicate-submission races
  that the partial unique index only partially covers.

### 5.8 Replay cursor behavior after retention truncation

- **Alternatives:** (A) explicit error with lowest-retained-sequence (§4.6 recommendation);
  (B) silently resume from the oldest retained event; (C) reject cursors older than a
  server-side floor with a generic error.
- **Recommendation:** **A** — explicit `events_retention_truncated` carrying the lowest
  retained sequence; the client resyncs from current run state. Never silent.
- **Postponement cost:** P4f cannot be implemented without an answer; also constrains
  the §5.2 pruning design. Decide before P4f authorization.

### 5.9 Job and event observability surface

- **Alternatives:** (A) queries only (run state + events through existing/new operations);
  (B) A + structured tracing (recommended baseline); (C) B + metrics endpoint
  (queue depth, lease expiries, recovery counts) and/or OTel export.
- **Recommendation:** **B for P4e** (tracing spans + queryable state; zero new
  endpoints), **C deferred** to the operations stage (architecture §12.8 keeps metrics
  as a recommendation with backend/sampling open).
- **Postponement cost:** low; observability additions are non-breaking.

### 5.10 REST route naming for job operations

- **Alternatives:** project-level `/projects/{p}/index-runs/...` (recommended; runs are
  globally addressed by id) vs repository-nested `/projects/{p}/repositories/{r}/index-runs`.
- **Recommendation:** project-level for run-addressed operations (get/cancel/events);
  the repository-nested list may coexist as a convenience filter.
- **Postponement cost:** none structurally; but the OpenAPI document and the canonical
  contract must agree before the REST implementation commits, since route names become
  wire contract.

### 5.11 Resource limits, fairness, and job kinds

- **Alternatives for fairness:** (A) FIFO by `created_at` (recommended baseline);
  (B) per-project fair queuing; (C) priority column.
- **Alternatives for limits:** per-job `deadline_at` (in §4.1) plus existing
  `max_file_bytes`/`batch_size` bounds; a global concurrent-jobs cap is the worker count
  itself.
- **Recommendation:** FIFO now; defer fairness/priority until a multi-tenant pressure
  case exists. Defer `job_kind` until a second job kind is real.
- **Postponement cost:** low; adding a `priority` column or `job_kind` later is an
  additive migration (re-list under ADR-006 at that time).

### 5.12 (Recorded) Outbox-pattern disposition

The architecture doc §6.3 recorded the transactional outbox as a *recommendation*. This
document recommends the same-transaction event log (§2.14) as the simpler equivalent,
because events share the job database. This is a **deviation proposal, not a retirement
of the recommendation** — the owner should either acknowledge the equivalence or require
the separate outbox table. Postponing costs nothing immediately; implementing with the
wrong choice would require a schema re-list under ADR-006.

---

## 6. Phase 6 — P4e / P4f implementation plan

Dependencies are capability-level (architecture §14.3, plan §8). Schema-gated tasks are
marked; everything else needs only ordinary implementation authorization. **Nothing here
is authorized by this document.**

### 6.1 P4e tasks

| ID | Task | Depends on | Schema approval? | Acceptance criteria (measurable) |
| --- | --- | --- | --- | --- |
| E0 | Owner decisions on §5 items needed before code: coalescing (§5.1), retention (§5.2), payload cap (§5.3), retry policy (§5.4), cancel-race rule (§5.6), idempotency scope (§5.7), outbox disposition (§5.12) | — | No | Each item has a recorded owner decision; no recommendation is treated as approved by silence |
| E1 | Migration `0002_durable_job_events` (§4.1) + schema-gate pin updates in Rust and Python (§4.5) | E0 (final column list), **separate ADR-006 authorization** | **Yes — items §4.8(1)–(3)** | Migration applies cleanly on a `0001_baseline` database; downgrade documented; old binary still functions against new schema; gate tests pass both directions (§4.7.2) |
| E2 | Application event definitions (`application/events.rs`), commands/queries/results for job operations, new stable error codes + gRPC projections | E0 | No | Event envelope serializes without transport deps; catalog matches §2.3; new codes appear in `application/errors.rs` and both projection tables; `proto_contract`/`rest_contract` pins updated and passing |
| E3 | Durable job persistence layer: submit/claim/transition/cancel/recover SQL with fencing; `src/runs.rs` transition table extended (`running → pending`) | E1, E2 | No (consumes E1 schema) | Unit/gated tests: gapless sequences under concurrency, fencing rejects stale epochs, `UNIQUE(job_id,sequence)` enforced, idempotent submit replays (§4.7.1) |
| E4 | Worker runtime: bounded pool, lease/heartbeat, retry with backoff, deadline, startup + periodic recovery sweep | E3, E0(§5.4–§5.6) | No | Crash-injection test: killed worker's job is recovered via lease expiry, retried ≤ max_attempts, exactly one terminal event; worker count bounded by config; no unbounded channel (assert via bounded-capacity constructors) |
| E5 | Async indexing bridge: wire `RepositoryIndexer` into a worker-executed job; synchronous `POST .../index` behavior **unchanged** | E4 | No | Existing synchronous integration tests pass unchanged; new async path produces the same terminal `IndexRunResult` shape; partial progress visible via run query mid-run |
| E6 | REST + gRPC job operations (§2.18): submit, get, list, cancel, poll events; OpenAPI + proto updated in the same commit | E3, E5 | No | `rest_contract` and `proto_contract` extended and green; `transport_conformance` fixtures cover submit/get/cancel/poll parity across both transports (same stable codes, §7.4 projections) |
| E7 | Verification and failure testing pass: §4.7 suites, retention tests (if §5.2 decided), full gated run | E1–E6 | No | All ungated tests pass; gated suites pass except the known pre-existing reconcile failure (§1.1); crash/recovery/retention tests demonstrated |

**Independence notes:** E2 can proceed in parallel with E1 (it is pure application code).
E3–E7 are sequential in dependency. E1 is the only schema-gated task. E0 gates the
parameterized parts of E3/E4 but not E2.

### 6.2 P4f tasks (depend on accepted P4e; separate authorization)

| ID | Task | Depends on | Acceptance criteria |
| --- | --- | --- | --- |
| F0 | Owner authorization for P4f (after E7 acceptance) and decisions on §5.2/§5.8 retention/truncation | E7 | Recorded authorizations; no streaming implemented on assumptions |
| F1 | Application-layer event subscription use case + bounded fan-out dispatch reader (§2.14) | E7 | Dispatch survives dispatcher restart by re-reading PostgreSQL; bounded channels only |
| F2 | SSE endpoint (`Last-Event-ID`, JSON events) + gRPC `SubscribeRunEvents` server-streaming; add `futures`/`tokio-stream` | F1 | Disconnect does not cancel the job (test); resume-after-disconnect returns everything after cursor (test); duplicate delivery tolerated via `(job_id,sequence)` dedup test; slow subscriber gets resync signal, never unbounded memory (test) |
| F3 | Replay/reconnect/retention behavior: truncation surfacing (§5.8), reconnect storms, cancellation-boundary docs | F2, §5.8 decision | Truncated-cursor test returns explicit error with lowest retained sequence; all architecture §13.3 event/replay assertions pass |

### 6.3 Explicit non-authorization

This document does not authorize: any E/F task; the `0002` migration or its execution;
Incremental Indexing Stage 0 (PD-6 Deferred); Python Stage 5 / PD-25; the gRPC Health
Checking Protocol (deferred/unassigned); any Dashboard work; any change to the
incremental-indexing ownership/deletion rules; or any owner-decision status change.

---

## 7. Implementation authorization checklist (owner)

- [ ] Review and accept (or request changes to) this readiness document.
- [ ] Decide the §5 open items needed before implementation: **§5.1 coalescing, §5.2
      retention, §5.3 payload cap, §5.4 retry policy, §5.5 lease defaults, §5.6
      cancellation race, §5.7 idempotency scope, §5.12 outbox disposition** (§5.8–§5.11
      may be deferred to P4f/operations, except §5.8 which gates P4f).
- [ ] Authorize **P4e implementation** (tasks E2–E7), noting E1's schema dependency.
- [ ] **Separately**, authorize the **`0002` migration under ADR-006** with the explicit
      change list in §4.8 (table, columns, indexes, gate-pin updates, deploy ordering).
- [ ] Confirm the synchronous `POST .../index` compatibility constraint (plan §5.4.1) is
      preserved in the authorized implementation scope.
- [ ] After P4e acceptance, authorize **P4f** (F1–F3) with the §5.2/§5.8 retention
      decisions recorded.
- [ ] Confirm nothing in this document changed any status: PD-6 Deferred; PD-25 unapproved;
      OD-9 Deferred; MBR-01…MBR-11 Proposed; §7.6 deletion rule and OD register untouched.

---

## 8. Verification record for this document

Verified against `main` @ `2454d62` at authoring time:

- `HEAD == origin/main`; clean working tree; no untracked files before editing.
- P4a–P4d implementation state confirmed by direct source reads (module inventory in
  §1.1), not by documentation alone; stale document claims identified in §1.2.
- `indexing_runs` baseline schema confirmed against
  `services/code-memory/alembic/versions/0001_baseline.py` (columns, constraints,
  partial unique index).
- ADR-006 text confirmed in `docs/architecture/decisions.md`; PD-28 approval text and
  its outbox-as-recommendation note confirmed in
  `docs/architecture/platform-evolution-owner-decisions.md`.
- Incremental-indexing OD register and §7.6 deletion rule confirmed present and
  **unmodified**; no snapshot state is referenced by the P4e design.
- **No Rust source, Python source, Cargo manifest, proto, OpenAPI document, SQL
  migration, database, Qdrant, Redis, Compose, or Dashboard artifact was created,
  modified, or executed.** No owner-decision status changed. The only repository changes
  are documentation files.

---

*End of rust-core-p4e-durable-jobs-readiness.md*