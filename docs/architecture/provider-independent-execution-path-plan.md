# Code Memory — Provider-Independent Execution Path Plan

**Status.** Design and readiness document. This plan describes how the live Python Core will be routed
through the already-implemented `VectorStoreBackend` contract so that the application layer no longer
holds or inspects a raw `AsyncQdrantClient`. It authorises no implementation: every stage remains
subject to its own owner approval. No ADR is modified. No Python, Rust, test, dependency, schema,
Docker, or vector data is changed by this document.

**Date.** 2026-12-21.

**Baseline.** `main` @ `a9a41bb5a6e6adf066cea170273326d74d5755e2` (clean tree; `origin/main` matches).
The vector-backend abstraction landed in `7df73fc` and was hardened in `d8ea78e`; the architecture was
aligned to the verified implementation in `a9a41bb`. The portable contract, the Qdrant adapter behind
it, capability negotiation, and both configuration modes are implemented. The live application path
still bypasses the contract.

**Source documents.**
`vector-backend-compatibility-and-tuning.md` (§8.1.1 implementation layers),
`platform-evolution-owner-decisions.md` (PD-1…PD-24), `decisions.md` (ADR-001…ADR-006),
`uuid-qdrant-contract.md`, `incremental-indexing-plan.md` (Rev 4.3, OD-1…OD-9),
`multi-backend-vector-storage-owner-decision-review.md` (MBR-01…MBR-11, UQ-1…UQ-11).

---

## 1. Verified baseline and current architecture

### 1.1 What is implemented

| Item | Status | Location |
| --- | --- | --- |
| Portable contract `VectorStoreBackend` | Implemented | `backends/base.py` |
| Qdrant adapter behind the contract | Implemented | `backends/qdrant.py` |
| Capability model (adapter-exposed vs provider-native, version provenance) | Implemented | `backends/capabilities.py`, `backends/errors.py` |
| Backend factory and `VECTOR_BACKEND` selection | Implemented | `backends/factory.py`, `config/settings.py` |
| Compatibility / native-tuned configuration modes | Implemented | `config/settings.py`, `backends/tuning.py` |
| Contract conformance tests (49) | Implemented | `tests/test_backends.py` |

The contract surface (`backends/base.py:109-218`) is: `name`, `capabilities()`, `require()`,
`tuning_mappings()`, `initialize()`, `health()`, `ensure_collection()`, `upsert()`, `delete()`,
`get_by_ids()`, `existing_ids()`, `batch()`, `search()`, `collection_info()`, `close()`, plus the
async context-manager helpers. Normalized data types (`backends/base.py:28-107`): `VectorRecord`,
`VectorPoint`, `RetrievedPoint`, `FilterCondition`, `Filter`, `SearchHit`, `BatchOp`, `BatchResult`.

### 1.2 The gap this plan addresses

`vector-backend-compatibility-and-tuning.md` §8.1.1 records the current split explicitly:

- Features **used by the live application path**: "Not via the contract. The live path
  (`application.py`, `database/qdrant.py`, `mcp_server.py`, `retrieval/search.py`) holds and queries
  `AsyncQdrantClient` / `QdrantDatabase` directly; `VectorStoreBackend.search` and `upsert` are
  implemented but not yet on the live query path."
- **Provider-independent execution-path migration**: "Proposed / future … not started."

This plan is the design for that migration. The contract and adapter already exist; the remaining work
is to route the live services through the contract, add the one missing portable operation (a
full-collection scan for reconciliation), and remove raw-client access from the application layer.

### 1.3 Behaviour that must survive unchanged

- PostgreSQL-first write ordering; PostgreSQL authoritative for chunk ownership and snapshot membership
  (OD-8). Vectors are derived state only.
- PG hydration and isolation re-check on every search result (`retrieval/search.py:171-232`).
- Active-snapshot search restrictions; historical snapshot preservation.
- Incremental-indexing Revision 4.3 (OD-1…OD-8 approved, OD-9 deferred).
- §7.6 three-condition deletion rule: delete only when the id is absent from the expected set **and**
  no `code_chunks` row exists **and** the payload scope matches (`platform-evolution-plan.md:317-319`).
- Existing retry and failed-sync behaviour (`sync/writepath.py:183-299`): per-record `SyncFailure`
  marking, `retry_failed` re-embeds preserved records, a delete supersedes a failed upsert.
- Unchanged MCP tool contracts, collection names (`code_chunks`, `agent_memories`,
  `documentation_chunks`), UUIDv7 point ids as strings, payload fields, 1024-dim Cosine pinning.

---

## 2. Qdrant dependency inventory

Every direct Qdrant dependency in the live path. "Contract operation" names the portable operation that
should serve it once migrated.

| # | Application service | Current Qdrant operation | Purpose | Required contract operation | Semantic constraints |
| --- | --- | --- | --- | --- | --- |
| 1 | `application.py:49` `startup()` | `create_backend(settings)` → `QdrantBackend` | Construct the backend; own the client | `initialize()` | Idempotent; factory resolves profile and applies tuning |
| 2 | `application.py:50-59` `startup()` | `QdrantDatabase(..., client=self.vector_backend.client)` | Wrap the raw client for health and bootstrap | *(lifecycle decision, §4.3)* | Single client; backend owns it |
| 3 | `application.py:118-125` `_bootstrap_collections()` | `ensure_collections(self.qdrant.client, (…))` | Create/validate the three collections at startup | `ensure_collection(name, dimensions, distance)` | Idempotent; non-fatal on failure; PG stays authoritative |
| 4 | `application.py:150-171` `_verify_dependencies()` | `QdrantDatabase.check()` → `get_collections()` + `get_collection()` per collection | Startup readiness | `health()` | Never creates; 404 → "missing", other errors propagate |
| 5 | `application.py:204-215` `shutdown()` | Close `(embeddings, qdrant, redis, postgres)`; `vector_backend` **not** closed | Release clients | `close()` | Ownership-aware; idempotent; bounded timeout |
| 6 | `database/qdrant.py:27-49` `check()` | `get_collections()`, `get_collection()` | Health/readiness | `health()` | Duplicate of `QdrantBackend.health()`; unify |
| 7 | `database/qdrant.py:51-53` `close()` | `self._client.close()` | Release client | `close()` | Ownership-aware |
| 8 | `sync/collections.py:34-75` `ensure_collection()` | `get_collection()`, `create_collection()`, `_ensure_payload_indexes()` | Collection bootstrap | `ensure_collection()` | Config mismatch → `CollectionConfigError`; payload indexes idempotent |
| 9 | `sync/collections.py:92-102` `_ensure_payload_indexes()` | `get_collection()`, `create_payload_index()` | Create payload indexes | *(adapter-internal)* | Provider-specific; stays inside the adapter |
| 10 | `sync/writepath.py:140-141` `sync_records()` | `upsert(points=[qm.PointStruct…])` | Write embedded vectors | `upsert(collection, points)` | Idempotent by id; PG row commits first; failure → `UPSERT_FAILED` marking |
| 11 | `sync/writepath.py:168-170` `delete_records()` | `delete(points_selector=qm.PointIdsList…)` | Mirror a PG delete | `delete(collection, ids)` | Idempotent; failure → `DELETE_FAILED`; delete supersedes failed upsert |
| 12 | `sync/writepath.py:216-233` `_existing_ids()` | `count()` + `scroll()` | Skip-existing check | `existing_ids(collection, ids)` | Exact count; used by `skip_existing` |
| 13 | `sync/writepath.py:183-214` `retry_failed()` | Re-sync + retry pending deletes | Retry failed records | `upsert()` / `delete()` | Preserved-record re-embed; single updated failure per id |
| 14 | `sync/reconcile.py:97-109` `_scroll_points()` | `scroll(limit=256, offset, with_payload=True)` paginated | Enumerate all points for orphan/stale detection | **`scroll()` — MISSING (§3, §4.2)** | Full scan with payload; opaque cursor; idempotent |
| 15 | `sync/reconcile.py:52-61` `run()` | `delete(PointIdsList…)` orphans | Delete orphan/stale points | `delete(collection, ids)` | §7.6 three-condition rule; PG resolved before delete |
| 16 | `sync/reconcile.py:72-74` `run()` | `sync.sync_records(collection, missing)` | Backfill missing points | `upsert(collection, points)` | PG-first; failure marking preserved |
| 17 | `retrieval/search.py:135-169` `_query_points()` | `query_points(query=vector, limit, with_payload=False, query_filter=qm.Filter(must=…))` | Dense ANN with scope filters | `search(collection, vector, filters, limit, with_payload)` | Mandatory `project_id`; optional `repository_id`/`branch_id`; PG re-check |
| 18 | `mcp_server.py:194-199` `_vector_clients()` | Return `qdrant.client` (raw) + embeddings | Expose the raw client to tools | *(backend reference, §4.4)* | Tools must not see the raw client |
| 19 | `mcp_server.py:312-315` `repository_index` | `QdrantSyncService(client, embeddings)` | Index write path | `QdrantSyncService(backend, embeddings)` | Constructor change propagates to domain services |
| 20 | `mcp_server.py:350-355` `code_search` | `SemanticSearchService(engine, client=client, …)` | Search path | `SemanticSearchService(engine, backend=…, …)` | Constructor change |

Domain services (`memory/service.py`, `documentation/chunks.py`, `documentation/sources.py`,
`indexing/repository_indexer.py`) depend on `QdrantSyncService`, not the raw client. Their constructors
take `sync: QdrantSyncService | None` and `collection: str | None` together; changing
`QdrantSyncService`'s constructor propagates to all of them (§4.4).

---

## 3. Contract gap matrix

Each live operation is classified into exactly one of five categories:

- **A. Already represented** — the contract already has the operation.
- **B. Represented but semantically incomplete** — the contract has the operation but a needed
  semantic is not expressed.
- **C. Legitimate optional capability** — provider-native, not mandatory; stays optional.
- **D. Provider-specific detail that stays inside the adapter** — must not leak into the contract.
- **E. Application operation needing a new portable contract method** — genuine contract gap.

| # | Operation | Category | Detail |
| --- | --- | --- | --- |
| 1 | Startup client construction (`initialize`) | A | `initialize()` exists; idempotent |
| 2 | Client wrapping in `QdrantDatabase` | D | Ownership decision; raw client should not be exposed (§4.3) |
| 3 | Collection init/validation (`ensure_collection`) | A | Exists; config mismatch raises `CollectionConfigError` |
| 4 | Payload index creation | D | Qdrant-native `create_payload_index`; adapter-internal (`qdrant.py:491,510`) |
| 5 | Health/readiness (`health`) | A | Exists; never creates; 404 → missing |
| 6 | `QdrantDatabase.check()` duplication | A | Unify onto `health()`; no new operation |
| 7 | Vector upsert | A | `upsert()` exists; idempotent by id |
| 8 | Vector delete | A | `delete()` exists; idempotent |
| 9 | Existing-id check (`existing_ids`) | A | Exists; exact count + scroll in the adapter |
| 10 | Batch ops | A | `batch()` exists; unused by the live path but portable |
| 11 | Semantic search (`search`) | A | `search()` exists with `Filter`; live path bypasses it |
| 12 | Filter any-of (`branch_id` multi-match) | A | `FilterCondition.values` maps to `MatchAny`; `qdrant.py:451-465` |
| 13 | Filter OR / NOT across keys | B | `Filter` is a conjunction only (`must`); no OR/NOT. Scope isolation does not need them today; record as a semantic limitation, extend only if a consumer requires it |
| 14 | Empty-result vs missing-record | A | `search()` returns `[]` for no matches; `get_by_ids()` returns `[]` for unknown ids |
| 15 | Payload projection (`with_payload`) | A | `search(with_payload=…)` and `get_by_ids(with_vectors=…)` express it |
| 16 | Consistency / visibility model | B | Contract guarantees are documented (`base.py:109-116`) but the live path must not assume Qdrant's synchronous visibility when a backend differs; report, never disguise |
| 17 | Timeout / retry / cancellation | B | Startup uses `asyncio.wait_for` with a deadline; the write path has retry. The contract does not specify these; preserve them at the service layer, not in the contract |
| 18 | Idempotency (upsert/delete by id) | A | Contract upsert and delete are idempotent |
| 19 | **Full-collection scan for reconciliation** | **E** | **No contract operation enumerates all points. `get_by_ids()` and `existing_ids()` need ids; the reconciler must scan. New portable method required (§4.2)** |
| 20 | Get-by-ids with vectors (migration transfer) | A | `get_by_ids(with_vectors=True)` exists; unused by the live path |
| 21 | Collection info | A | `collection_info()` exists; unused by the live path |
| 22 | Partial update / payload-only update | C | Qdrant-native `set_payload`; optional capability `partial_update`, not exposed. Sync needs only idempotent upsert |
| 23 | Hybrid / sparse / full-text / quantization / ranking / distributed / replication | C | Provider-native; reported in `native_capabilities` (`qdrant.py:64-73`); not negotiable through the contract |
| 24 | Client lifecycle ownership | **E** | `vector_backend` owns the client but `shutdown()` never closes it; `QdrantDatabase` closes the same client. Single-ownership decision required (§4.3) |

**Summary of genuine gaps (category E):**

1. **Full-collection scan** — the reconciler needs a portable way to enumerate every point with its
   payload to detect orphans and stale `content_hash` values. No contract operation does this.
2. **Client lifecycle ownership** — the application constructs a backend that owns the client, wraps
   the same client in `QdrantDatabase`, and closes only the wrapper on shutdown. Ownership must be
   decided and expressed so exactly one owner closes the client.

Everything else is already represented, a legitimate optional capability, a provider-specific detail, or
a semantic constraint to preserve at the service layer.

---

## 4. Proposed normalized contract

### 4.1 Normalized data types (no change)

The existing types are sufficient and are reused unchanged:

- `VectorRecord(id, text, payload)` — embeddable row (write path input).
- `VectorPoint(id, vector, payload)` — embedded point ready to write.
- `RetrievedPoint(id, vector, payload)` — point read back.
- `FilterCondition(key, value | values)` — one metadata condition; `value` exact, `values` any-of.
- `Filter(must)` — conjunction, always required for scope isolation.
- `SearchHit(id, score, payload)` — normalized search result.
- `BatchOp(kind, points | ids)`, `BatchResult(succeeded, failed, failures)` — batch operations.

The duplicate `VectorRecord` in `sync/writepath.py:25-31` must be reconciled with
`backends/base.py:28-34`: keep the contract type and re-export it, or alias it. The duplicate
`CollectionConfigError` in `sync/collections.py:26-27` (`RuntimeError`) must be reconciled with
`backends/errors.py` (`VectorStoreError`): the contract type wins; the sync module imports it.

### 4.2 New portable operation: full-collection scan

The reconciler (`sync/reconcile.py:97-109`) scans every point to find orphans and stale points. Add one
portable operation to the contract:

```python
@abstractmethod
async def scroll(
    self,
    collection: str,
    *,
    limit: int,
    cursor: object | None = None,
    with_payload: bool = True,
    with_vectors: bool = False,
) -> tuple[list[RetrievedPoint], object | None]:
    """Paginated scan of a collection.

    Returns the points and the next opaque cursor (``None`` when exhausted).
    The cursor is provider-specific and must not be interpreted by callers.
    """
```

Design rationale:

- An opaque cursor avoids forcing every provider into Qdrant's offset semantics. The Qdrant adapter maps
  the cursor to its offset; other adapters map it to their native pagination.
- `with_payload=True` is required by the reconciler to read `content_hash` (`reconcile.py:94-95`).
- The operation is read-only and idempotent; it never creates or mutates.
- The reconciler keeps its page size (`SCROLL_PAGE_SIZE = 256`) and its orphan logic; only the client
  call changes from `self._client.scroll(...)` to `self._backend.scroll(...)`.

This is the only new contract method required. No other live operation needs a new method.

### 4.3 Client lifecycle ownership

Current state: `application.py:49` creates `vector_backend` (owns the client, `qdrant.py:130-131`);
`application.py:50-59` wraps the same client in `QdrantDatabase`; `application.py:204-215` closes
`QdrantDatabase` (which closes the client) but never `vector_backend`.

Target: the backend is the single owner of the client. Two viable resolutions; the plan records both and
defers the choice to implementation review (it does not change behaviour either way):

- **Option 1 (recommended):** the application holds `vector_backend` as the sole vector client owner.
  `QdrantDatabase` becomes a thin readiness wrapper that delegates to `vector_backend.health()` and does
  not own or close the client. `shutdown()` calls `vector_backend.close()`, which closes the client once
  because it owns it (`qdrant.py:421-425`).
- **Option 2:** keep `QdrantDatabase` as the owner and pass its client into the backend via
  `as_backend(client)` (`qdrant.py:432-441`), so the backend does not own it and `close()` leaves it open.
  `shutdown()` closes `QdrantDatabase` only.

Either way, exactly one owner closes the client, and no double-close occurs. The decision is recorded as
an implementation note, not an owner decision, because it preserves behaviour.

### 4.4 Service constructor signatures

`QdrantSyncService` currently takes `(client: AsyncQdrantClient, embeddings)`. Migrating it to take the
backend changes the constructor, which propagates to every domain service that constructs it:

- `memory/service.py` — `AgentMemoryService(engine, *, sync, collection)`.
- `documentation/chunks.py`, `documentation/sources.py` — same pattern.
- `indexing/repository_indexer.py` — `RepositoryIndexer(engine, sync=…, collection=…, …)`.

The plan preserves the `(engine, *, sync, collection)` shape of the domain services and changes only
`QdrantSyncService`'s first parameter from a raw client to a `VectorStoreBackend`. The
`sync and collection must be supplied together` validation is unchanged. `SemanticSearchService` changes
from `client=` to `backend=`. `mcp_server._vector_clients()` returns the backend instead of the raw
client. No MCP tool signature changes.

### 4.5 Error semantics

The contract normalizes provider exceptions into `VectorStoreError` subclasses
(`BackendUnavailable`, `CollectionConfigError`, `CapabilityError`, `SyncError`) carrying collection,
record ids, and stage (`backends/errors.py`). The live path currently catches generic `Exception` and
reports only the type name (`retrieval/search.py:167-168`, `sync/writepath.py:104-105,142-143`).

Migration rule: the live services continue to catch at their boundary and map to their domain errors
(`VectorQueryError`, `SyncFailure`), but the exception they catch is the contract's `VectorStoreError`
subclass, never a raw provider exception. The "report the category, never the driver message" behaviour
is preserved. No new error type is introduced.

---

## 5. Service-by-service migration sequence

Stages are ordered by dependency. Stage 0 is this document. Stages 1–6 are implementation, each gated by
its own owner approval. The order below is the dependency order the source supports; it is not collapsed
into one step.

### Stage 0 — Contract and operation inventory approval (this document)

Produce and approve this plan. No code changes. Owner approval of the contract extension (§4.2) and the
lifecycle decision (§4.3) is the gate for Stage 1.

### Stage 1 — Extend the contract and reconcile duplicates

- Add `scroll()` to `VectorStoreBackend` (`backends/base.py`) and implement it in `QdrantBackend`
  (`backends/qdrant.py`) by mapping the opaque cursor to the Qdrant offset.
- Reconcile the duplicate `VectorRecord` and `CollectionConfigError` (§4.1).
- Unify `QdrantDatabase.check()` onto `QdrantBackend.health()` (§4.3 Option 1 or 2).
- Add conformance tests for `scroll()` (§6).

This establishes the final contract surface before any service is migrated.

### Stage 2 — Migrate the read/search path

- Change `SemanticSearchService` to accept a `VectorStoreBackend` and call `backend.search(...)` with a
  neutral `Filter` built from `project_id`, optional `repository_id`, and `branch_id` values
  (`retrieval/search.py:135-169`).
- Preserve the PG resolution and isolation re-check unchanged (`retrieval/search.py:171-232`).
- Preserve `SearchHit`/`SearchOutcome` shapes and the MCP `code_search` contract.
- This stage needs no contract change; `search()` already exists.

### Stage 3 — Migrate the write and collection services

- Change `QdrantSyncService` to accept a `VectorStoreBackend` and call `backend.upsert(...)`,
  `backend.delete(...)`, and `backend.existing_ids(...)` (`sync/writepath.py:140-141,168-170,216-233`).
- Preserve PG-first ordering, `SyncFailure` marking, `retry_failed`, and the delete-supersedes-upsert
  rule unchanged.
- Route collection bootstrap through `backend.ensure_collection(...)` instead of
  `sync.collections.ensure_collections(client, ...)` (`application.py:118-125`).
- Propagate the constructor change to `RepositoryIndexer`, `AgentMemoryService`, and the documentation
  services (§4.4). No MCP tool signature changes.

### Stage 4 — Migrate reconciliation and maintenance

- Change `QdrantReconciler` to accept a `VectorStoreBackend` and call `backend.scroll(...)` for the
  orphan scan and `backend.delete(...)` / `sync.sync_records(...)` for repair
  (`sync/reconcile.py:46-109`).
- Preserve the §7.6 three-condition rule and the page size. Note: the reconciler is currently unwired
  (`reconcile_interval_seconds = 0`) and is superseded by the Rust Core reconciler at Incremental
  Stage 1 (PD-6); migrating it here keeps the Python path consistent but does not change runtime until
  it is wired.

### Stage 5 — Remove raw-client access from the application layer

- Change `mcp_server._vector_clients()` to return the backend (`mcp_server.py:194-199`).
- Change `application.py` to hold the backend as the sole vector owner and remove the raw-client wrap
  (§4.3). Remove or thin `QdrantDatabase`.
- Confirm no application module imports `qdrant_client` except `backends/qdrant.py`.

### Stage 6 — Full Qdrant conformance and regression verification

- Run the full suite (`uv run pytest`), ruff, and mypy.
- Verify behaviour is unchanged: collection names, point ids, payload fields, search results, write
  ordering, retry semantics, MCP contracts.
- Verify the new `scroll()` conformance tests pass and the live-path tests pass.

---

## 6. Test and conformance strategy

- **Contract conformance** (`tests/test_backends.py`): extend the existing suite with tests for the new
  `scroll()` operation — pagination, cursor opacity, `with_payload`, empty collection, and error
  normalization. Existing 49 tests stay unchanged.
- **Live-path behaviour**: add tests that each migrated service calls the backend contract (mock the
  backend, assert the contract method is invoked with the expected arguments) and that the PG-first
  ordering, failure marking, and retry semantics are preserved.
- **Integration**: reuse the existing gated pattern (`CODE_MEMORY_TEST_DATABASE_URL`); integration tests
  skip when the gate is absent, so the suite stays green without a live Qdrant.
- **Regression**: the MCP tool contracts, `SearchHit`/`SearchOutcome` shapes, and `SyncSummary`/
  `DeleteSummary`/`ReconcileSummary` shapes are asserted unchanged.
- **Static checks**: ruff (line length 100, py314) and mypy (`disallow_untyped_defs`) must pass on all
  changed modules.

No new test framework or dependency is introduced. Tests use the existing pytest-asyncio auto mode.

---

## 7. Rollback and compatibility strategy

- **Rollback:** each stage is one commit; reverting a stage restores the prior behaviour exactly because
  the migration is behaviour-preserving. No data migration, no schema change, no vector data change is
  involved, so rollback never touches stored state.
- **Compatibility:** adding `scroll()` to the ABC is a breaking change for implementers, but the only
  implementer is `QdrantBackend`, updated in the same change. No external consumer implements the ABC.
- **Settings:** `VECTOR_BACKEND`, `VECTOR_CONFIG_MODE`, `VECTOR_TUNING_PROFILE`, and all collection
  settings are unchanged.
- **MCP contracts:** no tool signature, response shape, or error code changes.
- **No dual-write:** the migration does not introduce a permanent dual-write or a second client; the
  existing single-client ownership is preserved (§4.3).

---

## 8. Risks and unresolved questions

| # | Risk / question | Notes |
| --- | --- | --- |
| 1 | Cursor portability for `scroll()` | The opaque cursor must translate across providers without leaking Qdrant offsets. Design recorded (§4.2); concrete mapping per provider deferred to that provider's adapter. |
| 2 | Filter OR / NOT not representable | `Filter` is a conjunction only. Scope isolation does not need OR/NOT today. Extend only if a consumer requires it; do not pre-build. |
| 3 | Duplicate type reconciliation | `VectorRecord` and `CollectionConfigError` each exist twice. Choosing the contract type as canonical may break an import; verify at Stage 1. |
| 4 | Lifecycle double-close | If both `QdrantDatabase` and `vector_backend` close the client, one close is a no-op or an error. §4.3 resolves this; the choice is an implementation note. |
| 5 | Reconciler is unwired | `reconcile_interval_seconds = 0`; the reconciler is superseded at Incremental Stage 1 (PD-6). Migrating it now keeps the Python path consistent but has no runtime effect until wired. Wiring is a separate decision. |
| 6 | `AgentMemoryService` not exposed via MCP | `memory/service.py` is implemented but not wired into `mcp_server.py`. Migrating its constructor is safe but unobservable until exposed. |
| 7 | Consistency/visibility assumptions | A non-Qdrant backend may have different visibility. The contract reports the model; the live path must not assume Qdrant's synchronous visibility. UQ-6 (MongoDB) remains open. |
| 8 | No benchmark claims | No profile is "measured" until §H.4 runs. This migration makes no performance claim. |

---

## 9. Acceptance criteria

The migration is complete when all of the following hold:

1. No application module outside `backends/` imports `qdrant_client` or constructs an
   `AsyncQdrantClient`; every vector operation goes through `VectorStoreBackend`.
2. The contract exposes `scroll()` and the Qdrant adapter implements it with conformance tests passing.
3. `SemanticSearchService`, `QdrantSyncService`, `QdrantReconciler`, and the collection bootstrap all
   accept and use the backend, with behaviour unchanged.
4. Exactly one owner closes the vector client on shutdown; no double-close.
5. PG-first write ordering, PG hydration and isolation re-check, §7.6 deletion rule, retry and
   failed-sync semantics, and all MCP tool contracts are unchanged.
6. Collection names, UUIDv7 point ids, payload fields, and 1024-dim Cosine pinning are unchanged.
7. The full suite, ruff, and mypy pass; integration tests skip cleanly without the database gate.
8. No ADR is modified; no schema, dependency, Docker, or vector-data change occurs.

---

## 10. Dependencies on owner decisions and ADRs

| Dependency | Subject | Status | Relationship to this plan |
| --- | --- | --- | --- |
| PD-8 | Vector backend selection (MBR register) | Proposed | Gates which backend the contract serves; unchanged here |
| PD-10 | Compatibility contract and capability negotiation | Proposed | The contract this plan extends; the `scroll()` addition requires approval |
| PD-11 | Compatibility vs native-tuned mode | Proposed | Unchanged; the migration does not alter modes |
| PD-12 | Tuning profiles | Proposed | Unchanged |
| PD-17 | Adapter implementation priority | Proposed | The extraction step (C3) this plan completes on the live path |
| PD-25 | **Provider-independent execution path migration** | **Proposed (new)** | This plan; authorises Stages 1–6 once approved |
| PD-6 | Incremental-indexing Stage 0 (OD-7) | Proposed | Reconciler supersession at Stage 1; interacts with Stage 4 |
| ADR-001…ADR-006 | Core decisions | Adopted | Unchanged by this plan |

**New owner decision.** The live-path migration is a distinct work item from the contract extraction
(PD-10) and the adapter priority (PD-17). Neither authorises routing the live application services
through the contract. A new Proposed decision, **PD-25 — Provider-independent execution path migration**,
is recorded in `platform-evolution-owner-decisions.md` to authorise Stages 1–6 once approved. It is
recorded as Proposed; recording it does not approve it. MBR-01…MBR-11 and OD-1…OD-9 retain their
existing identifiers and statuses.

---

*End of provider-independent-execution-path-plan.md*