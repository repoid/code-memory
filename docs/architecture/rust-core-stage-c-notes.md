# Rust Core — Stage C implementation notes

Status: **implemented and verified against the live stack.** This note records what Stage C landed,
how it was verified, and where the Rust Core deliberately diverges from the Python Core. It does not
change any decision register; divergences are recorded here and summarised in
[platform-evolution-owner-decisions.md](platform-evolution-owner-decisions.md).

Scope: `services/code-memory-rs` only. No Python source was modified in this stage.

## 1. What landed

Stage C mirrors the Python domain services in Rust and serves them over HTTP. It is the
implementation slice of PD-1 Option A and PD-14 Option A: behavioural parity, not language-shaped
parity.

| Module | Mirrors | Notes |
| --- | --- | --- |
| `src/registry.rs` | `services/registry/*` | Project, repository and branch CRUD; `sha_re`, `map_sqlx` exposed `pub(crate)` for reuse. |
| `src/runs.rs` | `services/indexing/runs.py` | Run lifecycle with an explicit transition table; an active run on the same branch resolves to a structured conflict rather than a duplicate run. |
| `src/chunks.rs` | `services/indexing/chunks.py` | Chunk persistence with derived provenance; client-side ordinal validation; SHA-256 `content_hash` computed when the caller omits it. |
| `src/sync.rs` | `services/sync/sync.py` | PostgreSQL-first write path. Embedding and upsert failures are marked retryable, never lost. `sync_records` returns `Result<SyncSummary, AppError>` instead of raising. |
| `src/indexing.rs` | `services/indexing/indexer.py` | Repository indexer. Commits chunks before their vectors, fails the run on handled errors, reports skipped files without silencing them. Parallelism is bounded by a semaphore over per-batch flushes. |
| `src/search.rs` | `services/search/*` | Semantic retrieval scoped by project, with optional repository and branch narrowing. PostgreSQL rechecks scope; unconfirmed points are dropped rather than returned. |
| `src/reconcile.rs` | `services/sync/reconcile.py` | Non-destructive drift scan. See §5. |
| `src/api.rs` | `services/mcp_server.py` | HTTP transport binding over the services. See §3. |
| `src/main.rs` | `services/main.py`, `services/application.py` | Startup sequence and server lifecycle. See §4. |

> Post-Stage-C update: `src/api.rs` was replaced by `src/transport/rest/` and the shared application
> layer was extracted in P4a. See §9. The statements above remain accurate for Stage C itself.

Supporting changes:

- `Cargo.toml` adds the tokio `sync` feature, used by the indexer's batching semaphore.
- `src/apperror.rs` adds `AppError::indexing_error`.
- `src/lib.rs` registers the new modules (21 total).
- `tests/integration_pg.rs` gains reconcile-source, reconcile-classification and branch-resolution
  coverage, gated on `CODE_MEMORY_TEST_DATABASE_URL`.

## 2. Verification

Static verification, all clean:

- `cargo fmt` — no diff.
- `cargo clippy --all-targets` — zero warnings, zero errors.
- `cargo test` — 82 tests pass, 0 failures (lib 48, conformance 18, integration_pg 4,
  integration_qdrant 7, qualification 5).
- `sha256sum src/qdrant.rs` is unchanged at
  `a519cf068e599139ebd97faff2eae8d0b65311d0eebda0069fce63ea6b40004e`, so
  `QDRANT_ADAPTER_DIGEST` needed no re-patch.

Live verification against the running stack (PostgreSQL via the host forward, Qdrant, the Unsloth
embedding server), with the binary bound to `127.0.0.1:8001`:

- Startup reached `Rust Core listening`, passing the schema gate against revision `0001_baseline`.
- `GET /health/live` → `200`.
- `GET /health/ready` → `ready: true`; PostgreSQL `ok`, Qdrant `ok` with all three collections
  present, embeddings `ok`.
- `POST /projects` → project created; `GET /projects` → registry listed.
- `POST /projects/{id}/repositories` → repository registered with a canonical key derived from the
  remote URL.
- `POST /projects/{id}/repositories/{id}/index` → `run_status: succeeded`,
  `files_discovered: 1`, `files_indexed: 1`, `chunks_persisted: 1`, `vectors_synced: 1`,
  `failures_total: 0`.
- `POST /projects/{id}/search` → the indexed chunk returned with correct `file_path`, line range,
  `commit_sha` and repository provenance.

Smoke data was removed from PostgreSQL afterwards; production collections were not touched.

## 3. HTTP surface and the API-contract gap

The Rust Core exposes HTTP, not MCP. The Python Core exposes the MCP tool surface. The two are not
interchangeable at the transport level, and this is a known gap rather than an oversight.

| Python MCP tool | Rust HTTP equivalent | Status |
| --- | --- | --- |
| `project_create` | `POST /projects` | Mapped |
| `project_list` | `GET /projects` | Mapped |
| `project_get` | `GET /projects/{project_id}` | Mapped |
| `repository_register` | `POST /projects/{project_id}/repositories` | Mapped |
| `repository_list` | `GET /projects/{project_id}/repositories` | Mapped |
| `repository_get` | `GET /projects/{project_id}/repositories/{repository_id}` | Mapped |
| `repository_index` | `POST /projects/{project_id}/repositories/{repository_id}/index` | Mapped |
| `code_search` | `POST /projects/{project_id}/search` | Mapped |
| `health_live` | `GET /health/live` | Mapped |
| `health_ready` | `GET /health/ready` | Mapped |
| `stack_info` | — | Not mapped |
| `embedding_diagnostic` | — | Not mapped |

**Gap.** `stack_info` and `embedding_diagnostic` have no Rust equivalent. Both are diagnostic-only
and read state the Rust Core already holds internally, but they are not exposed. They should either be
added or formally retired from the Rust surface; leaving them silently absent is the risk.

**Consequence for parity claims.** PD-14 parity is behavioural, so the conformance fixtures remain the
authority. The Rust HTTP surface is a transport binding and must not be treated as evidence of MCP
parity. Any client that requires MCP still needs the Python Core.

## 4. Error-to-HTTP mapping and Redis posture

`AppError` carries a `Category`, and `Category::http_status` fixes the mapping. Every error response
body has the same shape as the MCP payload:

```json
{"status": "error", "error_code": "<code>", "message": "<message>"}
```

| Category | Status | Example codes |
| --- | --- | --- |
| `NotFound` | `404` | `project_not_found`, `repository_not_found`, `branch_not_found`, `run_not_found`, `chunk_not_found`, `search_scope_error` |
| `Conflict` | `409` | `project_slug_conflict`, `repository_identity_conflict`, `branch_already_exists`, `branch_mismatch`, `active_run_exists`, `invalid_run_transition`, `run_not_active`, `chunk_conflict` |
| `InvalidInput` | `422` | `invalid_search_query`, `invalid_search_limit`, `invalid_canonical_key`, `invalid_local_path`, `invalid_run_input`, `invalid_chunk_input`, `tool_input` |
| `Unavailable` | `503` | `application_not_ready`, `schema_incompatible`, `local_only_registration` |
| `Internal` | `500` | `registry_error`, `indexing_error`, `vector_store_error`, `embedding_error` |

Two entries deserve attention because their status is easy to misread:

- `search_scope_error` is `404`, not `422`. An unknown branch in a search is a scope that does not
  exist, so it is a missing resource. A caller that retries with a corrected branch should treat this
  as a lookup miss, not a validation failure.
- `branch_mismatch` is `409`. The requested branch is valid but does not match the checkout; this is a
  state conflict, not malformed input.

**Redis is check-only.** The Rust Core opens a TCP connection to `REDIS_URL` at startup, reports
reachability, and closes. It **does not send a Redis RESP `PING`** and does not parse a reply —
`check_redis()` (`services/code-memory-rs/src/main.rs:124-137`) performs a `TcpStream::connect` and
drops the stream, so the probe is a **TCP reachability check**, not a protocol-level ping. A failed
probe is logged as a warning and does not fail startup, mirroring `database/redis.py` and
`application.py`. Redis remains cache/coordination only and is not part of the retrieval or
indexing correctness path.

The module header comment in `main.rs` (lines 14-15) describes Redis as "constructed, pinged, and
closed"; that wording is inaccurate and should be corrected when source next changes. Runtime
behaviour is unaffected. See
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md) §11.1.

## 5. Reconciliation posture

`src/reconcile.rs` implements Stage 4 of the provider-independent execution path: **non-destructive
scanning and reporting only.**

- `PgCodeChunksSource` reads PostgreSQL as the authoritative source and rebuilds record text in the
  same form as the chunker, so the comparison is byte-identical to what was written.
- `classify` returns `Matched`, `Stale`, or `OrphanNoRow`.
- A stale `content_hash` alone classifies as `Stale`, never as an orphan, and therefore never
  authorises deletion.
- The only permitted mutation is backfill: ids present in PostgreSQL but absent from the backend are
  re-upserted through the idempotent `sync.sync_records(...)` path.
- **No deletes are performed at all.** Destructive deletion remains deferred to Incremental Stage 1
  under PD-6, where it must satisfy the §7.6 three-condition gate.

The reconciler stays unwired; `reconcile_interval_seconds = 0`. Wiring is a separate decision.

## 6. Recorded divergences from Python

These are deliberate. None breaks the shared contract fixtures, and none changes a wire contract
that a Python client depends on.

| Divergence | Python | Rust | Rationale |
| --- | --- | --- | --- |
| Error `error_type` | `VectorQueryError` carries `error_type` | `AppError` has no `error_type` field | The MCP payload is `{"status","error_code","message"}` only, so the field is not part of the contract. Dropping it is contract-compatible. |
| Sync failure signalling | Raises | `sync_records` returns `Result<SyncSummary, AppError>` | Idiomatic Rust; the failure set is preserved in `SyncSummary.failures` rather than lost to an exception. |
| Transport | MCP tools | HTTP routes | PD-14 parity is behavioural, not transport-level. See §3. |
| Search limit errors | Exception with message | `422` with `invalid_search_limit_error` | Same semantic class, different carrier. |

The `error_type` divergence is the one most likely to surprise a reader who assumes field parity.
If a future contract test ever asserts on `error_type`, this row must be revisited first.

## 7. Deferred work

- **Stage 5**: remove raw-client access from the Python application layer
  (`mcp_server._vector_clients()` at `mcp_server.py:194-199`), so the backend is the sole vector
  owner. Not started, and **not authorized** by PD-25.
- **API-contract gap**: resolve `stack_info` and `embedding_diagnostic` (§3).
- **Dashboard**: `services/dashboard` (Dioxus 0.7.10 with an independent Rust BFF) not started.
- **Incremental Stage 0**: still deferred under PD-6; the Rust reconciler's destructive path remains
  unimplemented by design.

## 8. Relationship to the consolidated architecture

Stage C is the implemented slice of a larger approved architecture. See
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md),
which records the approved transports (PD-26), the shared application layer (PD-27), the reactive
durable event model (PD-28), and the Dashboard framework policy (PD-29).

What Stage C implements versus what is approved but not built:

| Item | Stage C | Approved target |
| --- | --- | --- |
| REST/JSON surface | Implemented (Axum) | Implemented |
| gRPC/Protobuf surface | Not implemented | PD-26 |
| Shared application layer | Not implemented in Stage C — handlers construct domain services directly; **landed by P4a** (§9) | PD-27 |
| Synchronous indexing inside the request | Implemented | PD-28 evolves to durable async jobs |
| Durable event streaming and replay | Not implemented | PD-28 |
| Dashboard | Not implemented | PD-29 (Dioxus) |

Approving PD-26 … PD-29 authorizes the **architecture** only. Each implementation stage remains
separately gated.

## 9. Post-Stage-C update: P4a shared application layer (PD-27)

P4a extracted the shared application layer as a **behaviour-preserving refactor**. The full record
is in [application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md)
§4.4 (implemented shape) and §15.2 (verification record); this section summarises what changed
relative to the Stage C source described above.

- **New modules.** `src/application/` (`commands.rs`, `queries.rs`, `results.rs`, `errors.rs`,
  `service.rs`) and `src/transport/rest/` (`mod.rs`, `dto.rs`, `errors.rs`, `handlers.rs`).
- **Result contracts.** `ApplicationService` maps every domain result into a transport-independent
  contract in `src/application/results.rs` (`ProjectResult`, `RepositoryResult`, `IndexRunResult`,
  `SearchResult`, plus nested `IndexFailureResult`/`SearchResultHit`), serialized byte-identically
  to the pre-extraction wire shape; no transport sees a PostgreSQL row or domain result type.
- **Router ownership.** `transport::rest::router(service)` in `src/transport/rest/mod.rs` is the
  only place REST routes are registered. `main.rs` composes dependencies, binds, serves, and shuts
  down gracefully without naming a route; integration tests serve the same `router()` output.
- **`src/api.rs` deleted.** Its handler logic is split: orchestration (indexing options, sync
  service construction, search-limit default) moved into `ApplicationService`; wire concerns stayed
  in thin REST handlers. `AppState` became `ApplicationService`, wrapped in an `Arc` by `router()`.
- **All ten HTTP endpoints** now route through `ApplicationService`; handlers parse, delegate, and
  render, and construct no domain services themselves. The §3 endpoint mapping is unchanged.
- **Error boundary.** `AppError`/`Category` moved to `application/errors.rs` (no Axum import);
  `Category::http_status` and `IntoResponse for AppError` moved to `transport/rest/errors.rs`.
  `src/apperror.rs` remains as a re-export shim, so the §4 mapping table above remains exact.
- **Verification.** `cargo fmt --check`, `cargo check --all-targets`, and
  `cargo clippy --all-targets -- -D warnings` are clean; 95 tests pass ungated (lib 54,
  application 7, conformance 18, integration_pg 4, integration_qdrant 7, qualification 5). With a
  test database available, the gated `application` suite passes 7/7 (including the production
  round-trip and route-exposure tests) and `integration_pg` passes all but the pre-existing failure
  below. One gated `integration_pg` test
  (`reconcile_classifies_backend_points_against_postgres`) fails on a pre-existing `MockBackend`
  setup defect (no `ensure_collection` call) that predates P4a; it is recorded for follow-up, not
  fixed here, because P4a is behaviour-preserving.
- **Not changed.** Wire contracts, domain services, schema, migrations, Python source, dependencies,
  and every owner-decision status. P4b–P4f remain unauthorized.
## 10. Post-Stage-C update: P4b REST/OpenAPI contract hardening (PD-26)

P4b specified and tested the REST wire contract without changing any behaviour. The full record is in
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md)
§5.1 (spec location and maintenance policy), §13.2 (contract tests), and §15.4 (verification record);
this section summarises what landed.

- **OpenAPI 3.1 document.** `openapi/code-memory-rest.openapi.json` (new directory) is a
  hand-maintained, explicitly checked-in transport contract covering all 8 production paths / 10
  operations, the application error schema, and the documented Axum framework rejections
  (400/415/422). All 71 internal `$ref`s resolve. No OpenAPI generation dependency was added;
  explicit maintenance is the documented policy (architecture doc §7.1.2 permits it, and
  `tests/rest_contract.rs` prevents silent drift in both directions).
- **Contract test suite.** `tests/rest_contract.rs` (9 tests): structural validation of the
  document, parity between the spec route table and `transport::rest::router`, live-router probe of
  every documented route, exact error/rejection body assertions, and a `CODE_MEMORY_TEST_DATABASE_URL`-gated
  test asserting live success responses carry exactly the documented schema keys.
- **Keep-in-sync note.** `transport::rest::router`'s doc comment now names the spec file and the
  test suite that fail on drift.
- **Verification.** `cargo fmt --check`, `cargo check --all-targets`, and
  `cargo clippy --all-targets -- -D warnings` are clean; 104 tests pass ungated. Gated:
  `rest_contract` 9/9 including the PG-backed drift test; `integration_pg` 3/4 with only the
  pre-existing `reconcile_classifies_backend_points_against_postgres` failure recorded in §9.
- **Not changed.** Handlers, DTOs, error mapping, routes, statuses, response bodies, domain
  services, schema, migrations, Python source, dependencies, and every owner-decision status.
  Versioning prefixes, cursor pagination, and idempotency keys remain unimplemented future rules
  (architecture doc §5.2–§5.4); P4b deliberately preserved the existing surface. P4c–P4f remain
  unauthorized.

## 11. Post-Stage-C update: P4c Protobuf/gRPC contract specification (PD-26)

P4c specified the versioned gRPC wire contract; it added **no runtime**. The full record is in
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md)
§7.1 (spec locations) and §15.5 (completion record); this section summarises what landed.

- **Contract package.** `proto/code_memory/v1/` — `code_memory.proto` (service
  `CodeMemoryService`: 9 unary RPCs, one per `ApplicationService` method, with an explicit
  RPC↔REST mapping), `messages.proto` (messages mirroring the canonical result contracts, commands,
  and queries field for field), `errors.proto` (`ErrorCategory` mirroring `Category`; `ErrorDetail`
  as the §7.4 structured error payload). proto3, package `code_memory.v1`, explicit `optional`
  presence, no googleapis or well-known-type imports, never-reuse field numbering.
- **Validation.** `tests/proto_contract.rs` (7 tests) compiles the package with the system `protoc`
  (skipped gracefully when absent) and pins the package, imports, field numbers, RPC set, and
  message field sets against the canonical contract. No Cargo dependency was added.
- **Scope limits.** Unary-only (streaming is P4f/P4e scope); no health-check service; no
  Tonic server or HTTP/2 endpoint. The plan's P4c runtime acceptance is **not met** and needs its
  own authorization.
- **Verification.** fmt/check/clippy clean; 111 tests pass ungated (proto_contract 7 added).
- **Not changed.** Rust source, wire behaviour, dependencies, schema, migrations, Python, and every
  owner-decision status. P4d–P4f remain unauthorized.

## 12. Post-Stage-C update: P4b/P4c contract validation correction pass

A bounded correction pass addressed three review findings on the completed P4b/P4c work; it added
**no runtime and no new dependencies**. The full record is in
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md)
§15.6.

- **P4b finding did not reproduce.** The committed OpenAPI document already declares `text/plain`
  for the 400/415 framework rejections and dual media types for 422 deserialization failures; the
  spec file is unchanged. `tests/rest_contract.rs` grew 9 → 11 tests, pinning those declarations
  structurally and against the actual Axum router's `Content-Type` behaviour.
- **P4c wire identity hardened.** `tests/proto_contract.rs` grew 7 → 12 tests: a canonical wire
  table pins every field's name, tag number, cardinality, and type, validated against the `.proto`
  text always and against the compiled `FileDescriptorSet` (via a dependency-free descriptor
  reader) whenever `protoc` exists; reserved numbers/names are asserted never reused. No `.proto`
  field number or type changed.
- **gRPC error mapping made deterministic.** §7.4 and the `errors.proto` header now split
  `Conflict` by stable error code: `ALREADY_EXISTS` (uniqueness) vs `FAILED_PRECONDITION` (state),
  with a fail-closed rule for codes outside the table. Pinned in both directions by contract tests
  against the header and `src/application/errors.rs`. No application-contract change was needed —
  the stable code already travels on every error.
- **Verification.** fmt/check/clippy clean; 118 tests pass ungated (rest_contract 11,
  proto_contract 12); gated `rest_contract` 11/11; `integration_pg` 3/4 with the same pre-existing
  failure recorded in the architecture doc §15.2.
- **Not changed.** Handlers, DTOs, routes, wire behaviour, dependencies, schema, migrations,
  Python, Qdrant, Redis, Compose, and every owner-decision status. Tonic/HTTP-2/streaming runtime
  and the health protocol remain unimplemented; P4d–P4f remain unauthorized.

## 13. Post-Stage-C update: P4c unary gRPC runtime (PD-26)

P4c implemented the unary gRPC runtime over the versioned `code_memory.v1` contract. The full
record is in
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md)
§15.7; this section summarises what landed.

- **Runtime.** `src/transport/grpc/` — a Tonic service adapter (`mod.rs`) serving all 9 unary RPCs
  over HTTP/2, one per `ApplicationService` method, with `From` projections from application
  results to Protobuf messages, and `errors.rs` implementing the §7.4 deterministic status
  projection (including the `Conflict` split by stable error code, failing closed to `INTERNAL`
  for unknown codes). No gRPC type reaches the application or domain layer; REST behaviour is
  unchanged.
- **Error-detail carrier.** Status details carry a serialized `prost_types::Any` of
  `code_memory.v1.ErrorDetail` rather than a `google.rpc.Status` envelope, because the contract
  package forbids googleapis imports; the stable application code travels in the payload either
  way.
- **Server wiring.** `src/main.rs` serves REST and gRPC from one `ApplicationService` instance:
  both listeners bind before serving, a single broadcast channel drives graceful shutdown of both,
  and the vector backend closes exactly once. `src/config.rs` adds `CORE_GRPC_HOST`/`CORE_GRPC_PORT`
  (defaults `127.0.0.1:8002`, loopback-only; Rust Core is absent from Compose, so no container or
  Compose change).
- **Dependencies.** `tonic 0.14` (`transport`, `codegen`, `router`), `tonic-prost`, `prost`,
  `prost-types`, `bytes`; `tonic-prost-build` as a build dependency; `build.rs` compiles the three
  contract protos with server and client codegen.
- **Validation.** `tests/grpc_transport.rs` (4 tests, ungated) drives a real TCP/HTTP/2 server and
  generated client over an unreachable-database service: readiness `OK` with payload, invalid UUID
  → `INVALID_ARGUMENT`/`tool_input_error`, registry database failure → `INTERNAL`/`registry_error`
  (the registry's `map_sqlx` classifies driver errors as `Internal`, correcting the earlier plan
  assumption of `UNAVAILABLE`), and list/create routing. `tests/grpc_integration_pg.rs` (2 tests,
  PG-gated) runs the full lifecycle over HTTP/2 against real PostgreSQL and a temporary git
  checkout, plus stable error codes for duplicate-slug and unknown-id cases.
- **Verification.** fmt/check/clippy clean; 130 tests pass ungated; gated run: `grpc_integration_pg`
  2/2, `rest_contract` 11/11, `proto_contract` 12/12, `integration_pg` 3/4 with the same
  pre-existing failure recorded in the architecture doc §15.2.
- **Not changed.** Handlers, DTOs, routes, schema, migrations, Python, Qdrant, Redis, Compose, and
  every owner-decision status. Streaming RPC, SSE, replay, and reconnection remain P4f scope; the
  health protocol remains deferred; P4d–P4f remain unauthorized.

## 14. Post-Stage-C update: P4d cross-transport conformance (PD-26, PD-27)

P4d landed the behavioural conformance layer between the two transports. The full record is in
[application-transport-and-reactive-event-architecture.md](application-transport-and-reactive-event-architecture.md)
§13.2; this section summarises what landed.

- **Harness.** `tests/transport_conformance.rs` (878 lines) binds both a real Axum listener and a
  real Tonic listener on loopback ephemeral ports and serves them from **one** `ApplicationService`
  instance, exactly as `src/main.rs` does in production. Every fixture is expressed once as a
  transport-independent `Scenario` and executed over both transports; a `Fixture` pairs each
  scenario with the expected stable application code, `Category`, REST HTTP status, and
  `tonic::Code`. `assert_parity` then requires the two transports to agree on the stable code, the
  error category, and the message, and to differ **only** in status representation — the §13.1
  behavioural-parity rule, not byte-level equivalence. gRPC observations are decoded from the
  status's `Any<ErrorDetail>` payload with the same `errors::error_detail_from_status` projection
  the server uses.
- **Fixtures.** 16 ungated fixtures in two groups: 8 invalid-input cases (5 malformed-identifier
  routes → `tool_input_error`, empty search query, and search limits below/above the allowed range
  → `invalid_search_*_error`; REST 422 / `INVALID_ARGUMENT`) and 8 unreachable-database cases across
  the registry, indexing, and search paths (REST 500 / `INTERNAL` / `registry_error`, with valid
  identifiers so only the database fails). Readiness is asserted separately: both transports report
  the same check names, order, and availability with `postgres` unavailable, differing only in
  representation (REST 503 JSON body vs `GetReadiness` `OK` with `ready: false`).
- **PG-gated fixtures.** Two further tests run only when `CODE_MEMORY_TEST_DATABASE_URL` is set:
  not-found and duplicate-slug projection over both transports (REST 404/409 vs
  `NOT_FOUND`/`ALREADY_EXISTS`, same stable codes), and a success round trip in which a project
  created over gRPC is readable and listable over REST and vice versa. Both clean up the rows they
  create and use unique slugs.
- **Restraint.** The suite adds no test dependency and no production code: it reuses the
  `MockBackend`/`StubEmbeddings` doubles from `tests/common/mod.rs`, changes no handler, DTO,
  route, proto, OpenAPI document, schema, migration, or dependency, and asserts the contracts that
  already exist rather than reshaping them.
- **Verification.** fmt/check/clippy (`-D warnings`) clean; 145 tests pass ungated (the 5 new
  conformance tests on top of the previous 140). Gated run: `transport_conformance` 5/5 with no
  skips, and the remaining suites unchanged — `integration_pg` still 3/4 with the same pre-existing
  failure recorded in the architecture doc §15.2, reproduced by the shared `fixture()` helper's
  fixed `rs-<name>` slug colliding with a leftover row in the shared test database; it is a test
  isolation defect unrelated to P4d and was left unfixed by design.
- **Not changed.** Production code, wire contracts, proto definitions, OpenAPI, schema,
  migrations, Python, Qdrant, Redis, Compose, and every owner-decision status. P4e (durable
  jobs/events) and P4f (streaming/SSE/replay) remain unauthorized; the health protocol remains
  deferred.
