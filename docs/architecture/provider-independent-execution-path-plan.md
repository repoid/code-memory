# Code Memory — Provider-Independent Execution Path Plan

**Status.** Design and readiness document. This plan describes how the live Python Core will be routed
through the already-implemented `VectorStoreBackend` contract so that the application layer no longer
holds or inspects a raw `AsyncQdrantClient`. It authorises no implementation: every stage remains
subject to its own owner approval. No ADR is modified. No Python, Rust, test, dependency, schema,
Docker, or vector data is changed by this document.

**Date.** 2026-12-21.

**Baseline.** This revision addresses `main` @ `1ecf7ba58a870181944e45b66c82f4601f8644d0` (clean tree;
`origin/main` matches) — the commit that introduced this plan. The vector-backend abstraction landed in
`7df73fc` and was hardened in `d8ea78e`; the architecture was aligned to the verified implementation in
`a9a41bb`. The portable contract, the Qdrant adapter behind it, capability negotiation, and both
configuration modes are implemented. The live application path still bypasses the contract.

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
| 16 | Consistency / visibility model | B | The contract is **silent** on consistency today. `base.py:109-116` documents PostgreSQL authority and the PG-first write ordering, not a visibility guarantee. The live path must not assume Qdrant's synchronous visibility when a backend differs; report, never disguise. See §4.6 for the proposed mandatory conformance requirement |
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
- The reconciler keeps its page size (`SCROLL_PAGE_SIZE = 256`) and its scan logic; only the client
  call changes from `self._client.scroll(...)` to `self._backend.scroll(...)`. See Stage 4 (§5) for the
  non-destructive boundary of the migrated reconciler.

This is the only new contract method required. No other live operation needs a new method.

#### Pagination and reconciliation semantics

The contract must define these semantics precisely so that an incomplete enumeration can never cause an
unsafe deletion:

- **Enumeration is best-effort, not snapshot-consistent.** The scan does not promise a stable snapshot of
  the collection across pages. This is the smallest defensible choice: PostgreSQL is authoritative and
  the §7.6 deletion gate is independent of scan completeness, so a snapshot guarantee would add cost
  without adding safety. The current Qdrant reconciler is already offset-based and not snapshot-consistent
  (`sync/reconcile.py:97-109`); the contract makes this explicit rather than accidental.
- **Cursor opacity.** The cursor is an opaque value owned by the backend. Callers pass it back unchanged
  and must not parse, compare, persist across sessions, or assume its internal form.
- **Cursor lifetime and validity.** A cursor is valid only within one enumeration session (same
  collection and same scan parameters). It may expire between pages; the contract does not promise a
  fixed lifetime. Passing an expired or otherwise invalid cursor must raise a defined contract error
  (`SyncError` with `stage="scroll"`), never silently restart or return arbitrary data.
- **Exhaustion and empty pages.** `next=None` is the **only** exhaustion signal. An empty page returned
  with a non-`None` cursor is a valid intermediate page; the caller must continue. A caller must never
  treat an empty page as exhaustion. An empty collection enumerates as a single empty page with
  `next=None`.
- **Concurrent mutation.** Inserts, deletes, and updates during enumeration may cause a point to be
  skipped, duplicated, or observed with a changed payload. There is no cross-page ordering guarantee
  beyond stable pagination within a cursor session. Duplicates are harmless because downstream upsert and
  delete are idempotent by id.
- **Incomplete-scan detection.** Completeness is not observable through the contract. The reconciler may
  report, as an operational rule (not a contract guarantee), whether the enumeration ran to exhaustion
  (`next=None`) without an invalid-cursor interruption. On an invalid-cursor interruption the reconciler
  restarts the enumeration from `cursor=None` and discards the partial result; if it fails repeatedly it
  skips the round without deleting and reports the incomplete scan.
- **A partial scan is never evidence of absence.** Because enumeration is best-effort, an id missing from
  the scan may still exist in the collection. The reconciler's deletion decision therefore rests **solely**
  on the §7.6 three-condition rule, evaluated per point against PostgreSQL (id absent from the expected
  set **and** no `code_chunks` row **and** payload scope matches; `platform-evolution-plan.md:317-319`).
  Scan absence alone never authorises a deletion. Conversely, over-backfill caused by a skipped point is
  safe because upsert is idempotent.

**§7.6 and PostgreSQL authority preserved unchanged.** The scan feeds only the candidate set; PostgreSQL
remains authoritative for membership, and the three-condition deletion rule is not modified. An
incomplete scan cannot authorise deletion because condition (2) — the PostgreSQL row check — is evaluated
independently of the scan.

#### Cursor representation: `object` now, language-neutral later

The proposed signature uses `object` for the cursor. Evaluation for a future Python/Rust shared contract:

- **`object` (Python-only contract, today).** Consistent with the existing contract style, where payload
  and filter values are already `object` (`backends/base.py:34,43,52,65-66`); zero serialisation cost
  in-process. It is, however, not storable, not serialisable across an FFI boundary, and type-unspecific,
  so a shared Python/Rust contract could not express it directly.
- **`str` opaque token (language-neutral, proposed).** A string token is JSON-friendly, storable, and
  comparable across languages. The Qdrant adapter would map its integer offset to a string token.
  Trade-offs: a stringify/parse step at the adapter boundary and loss of native offset typing, in exchange
  for cross-language stability and storability. `bytes` is a more compact alternative but opaque in logs
  and diagnostics.

**Decision.** Keep `object` for the current Python-only contract (smallest defensible change, consistent
with existing typing). Record `str` as the preferred representation **if and when** a shared Python/Rust
contract is required (PD-14, Python/Rust contract parity). This plan documents the proposal and its
trade-offs; it does not implement either choice.

### 4.3 Client lifecycle ownership

**Verified current state.** The factory-built backend already owns the client and the wrapper shares it:

- `create_backend(settings)` constructs `QdrantBackend(url=…, api_key=…, collections=…)` with **no**
  client argument (`backends/factory.py:39-47`), so `_owns_client = True` (`backends/qdrant.py:129-131`).
- `application.py:49` stores that backend as `self.vector_backend`; `application.py:50-59` then builds
  `QdrantDatabase(..., client=self.vector_backend.client)`, passing the **same** client into the wrapper
  (`database/qdrant.py:18-20`). `QdrantDatabase` does not track ownership.
- `application.py:204-215` `shutdown()` closes `(embeddings, qdrant, redis, postgres)`.
  `QdrantDatabase.close()` closes the client **unconditionally** (`database/qdrant.py:51-53`), while
  `QdrantBackend.close()` closes it only when it owns it (`backends/qdrant.py:421-425`). `vector_backend`
  is never closed. Today the client is therefore closed exactly once, via the wrapper, and the backend's
  ownership is bypassed.
- `QdrantBackend` already exposes a `check()` compatibility alias for `health()`
  (`backends/qdrant.py:427-429`), which satisfies the `Checkable` protocol (`health/checks.py:14-15`), and
  `QdrantBackend.health()` (`backends/qdrant.py:199-219`) performs the same reachability-plus-collection
  status as `QdrantDatabase.check()` (`database/qdrant.py:27-49`).

**Option 1 — backend as the sole owner (recommended).** The application holds `vector_backend` as the
only vector client owner and `QdrantDatabase` is removed from the application path:

- Readiness: `_verify_dependencies` and `HealthChecker` take `vector_backend` directly; it already
  satisfies `Checkable` via `check()`, so no protocol change is needed (`health/checks.py:14-15`).
  `QdrantBackend.health()` is behaviourally identical to `QdrantDatabase.check()` (same
  `get_collections` + per-collection `get_collection`, same 404 → `"missing"`, same
  `{"collections": …}` shape). The only difference is that `health()` wraps an unreachable backend in
  `BackendUnavailable` (`backends/qdrant.py:203-204`) while `check()` lets the raw exception propagate;
  both are caught and reported by type name in `_check_dependency` (`application.py:137-148`) and
  `HealthChecker.readiness` (`health/checks.py:49-62`), so observable readiness behaviour is preserved.
- Bootstrap: per-collection `vector_backend.ensure_collection(...)` replaces
  `ensure_collections(self.qdrant.client, ...)`; `QdrantBackend.ensure_collection` mirrors
  `sync.collections.ensure_collection` exactly (`backends/qdrant.py:468-511`), so behaviour is unchanged.
- Shutdown: `shutdown()` closes `vector_backend`, whose ownership-aware `close()` closes the client once
  (`backends/qdrant.py:421-425`). No double-close; the unconditional `QdrantDatabase.close()` asymmetry
  disappears with the wrapper.

**Option 2 — keep `QdrantDatabase` as the owner.** The backend is built via `as_backend(client)` so it
does **not** own the client (`backends/qdrant.py:432-441`); `QdrantDatabase.close()` closes it and
`backend.close()` is a no-op. This works with existing code, but it keeps a Qdrant-specific wrapper as the
lifecycle owner, so the application still holds a provider-specific type and the provider-independent goal
is not met.

**Recommendation: Option 1.** The backend cleanly replaces the wrapper's responsibilities because it
already satisfies `Checkable`, already implements `health()` and `ensure_collection` with identical
behaviour, and already owns and correctly closes the client. After migration the application layer holds
only `VectorStoreBackend`, and exactly one owner closes the client. This is recorded as an implementation
note, not an owner decision, because it preserves behaviour.

**Wrapper ownership compatibility.** `QdrantDatabase`'s constructor accepts an injected client
(`database/qdrant.py:18-20`) or constructs its own when none is supplied (`database/qdrant.py:20`), and
both cases occur: the application injects the backend-owned client (`application.py:50-59`), while tests
construct the wrapper without a client (`tests/test_database.py:74,89,112`). Ownership semantics are
explicit per case:

- **Injected client:** the caller retains ownership; `QdrantDatabase.close()` does not close it.
- **Internally constructed client:** `QdrantDatabase` owns it and closes it exactly once.
- **Application migration (Option 1):** the backend owns the injected shared client, so the wrapper is
  non-owning and its close path never closes it.
- **Backend shutdown:** closes the shared client exactly once.

The wrapper decides ownership at construction and `close()` honours it; it is not neutralised globally,
because a global no-op would leak an independently constructed client. In the application path the
injected-client case applies, so exactly one object — the backend — closes the client.

**Transitional ownership sequence.** The Option 1 commitment is the final architecture, and the backend
becomes the sole owner at the beginning of the migration, not at Stage 5. The ambiguity in the verified
current state is that two objects are authorised to close the same client: the factory-built backend
owns it (`_owns_client = True`, `qdrant.py:129-131`) and its ownership-aware `close()` would close it,
while `QdrantDatabase.close()` closes the shared client unconditionally (`database/qdrant.py:51-53`) and
`shutdown()` invokes only the wrapper while `vector_backend` is never closed
(`application.py:204-215`). One active shutdown path is not one ownership authority. The correction
makes the backend the only authorised closer from Stage 1:

- **Stage 1 (ownership established).** In one change: `shutdown()` closes `vector_backend` instead of
  `qdrant`; the wrapper is removed from the shutdown tuple; and `QdrantDatabase` becomes ownership-aware
  (§4.3 wrapper ownership compatibility), so the injected shared client is never closed by the wrapper
  while an independently constructed client is still owned and closed exactly once by the wrapper. From
  this point the backend — which owns the client (`_owns_client = True`) — is the only object authorised
  to close the application's client, and `QdrantDatabase` is explicitly non-owning in the application
  path. Readiness and bootstrap keep using the wrapper until their migration stages (Stage 2–3), but
  neither closes the client. The transfer is explicit and testable: lifecycle tests cover both wrapper
  ownership cases — an injected-client wrapper does not close the injected client, and an internally
  constructed wrapper closes its own client exactly once — and assert shutdown closes the backend exactly
  once.
- **Stages 2–4 (ownership stable).** The backend remains the sole authorised closer; `QdrantDatabase`
  remains non-owning and continues to serve operations, readiness, and bootstrap until migrated. No stage
  has two objects authorised to close the same client, and the client is not leaked: it is closed exactly
  once at shutdown by the backend.
- **Stage 5 (wrapper removal).** `QdrantDatabase` is removed or thinned from the application path and
  `mcp_server._vector_clients()` returns the backend. Ownership was already established at Stage 1, so
  Stage 5 completes the removal without changing any close authority; the client is still closed exactly
  once.
- **Invariant.** Exactly one object is authorised to close the application's shared vector client at
  every stage from Stage 1 onward: the backend. The wrapper is non-owning for that client before its
  close path can conflict, and an independently constructed wrapper client is owned and closed by the
  wrapper, so no stage has two authorised closers or neither for the application's client, and no stage
  leaks the client. Option 2 is not an alternative.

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

### 4.6 Consistency and visibility semantics

**Current state — the contract is silent.** `base.py:109-116` (the `VectorStoreBackend` class
docstring) documents that PostgreSQL remains authoritative for ownership and snapshot membership
(OD-8), that a backend executes writes and reads but never decides membership, and that the write
ordering is PG-first with nothing rolled back on failure. It documents **authority and ordering, not a
consistency or visibility guarantee**. No capability in `capabilities.py` and no setting expresses a
consistency model. The contract neither requires read-after-write visibility nor permits eventual
consistency in writing; this section proposes the mandatory conformance requirement defined below. It is
a proposal, not a claim that the current contract already supports it.

**Mandatory guarantee: eventual visibility, enforced by conformance.** The portable contract guarantees
exactly two mandatory semantics. Both are conformance requirements, not optional notes and not a
configuration profile:

1. **Write acknowledgement.** A successful `upsert` or `delete` return means the backend accepted the
   operation (the returned count reflects accepted points/ids). Acknowledgement is **not** a promise
   that the point is already visible to `search`. Write acknowledgement and visibility are distinct.
2. **Eventual visibility, both directions.** An acknowledged `upsert` must eventually become visible to
   subsequent `search` calls without further intervention; an acknowledged `delete` must eventually stop
   returning the deleted point from subsequent `search` calls. No permanent invisibility and no permanent
   resurrection in either direction. The contract does **not** require read-after-write visibility: a
   point that is written or deleted and acknowledged may be temporarily absent or temporarily present in
   search results on a backend whose native consistency is weaker than Qdrant's.

Read-after-write is deliberately **not** required, because it is the strongest guarantee most providers
offer and the smallest mandatory contract does not need it: PostgreSQL is authoritative (OD-8) and the
live search path re-checks every candidate against PostgreSQL (`retrieval/search.py:171-232`). A
temporarily invisible or temporarily stale point therefore lowers **recall** or **freshness**, never
**correctness** — it is simply not returned as a candidate, or returned and then discarded by the PG
re-check. PostgreSQL hydration is unaffected either way.

**Search absence is never evidence of absence in PostgreSQL.** An id missing from search results (for any
consistency reason, including eventual visibility) is never interpreted as proof that the corresponding
`code_chunks` row does not exist. This applies to every consumer: search, skip-existing, migration
transfer, and reconciliation. PostgreSQL remains the only authority for existence and membership.

**Mandatory conformance; `BackendCapabilities.notes` is informational only.** Eventual visibility is a
mandatory semantic of the contract, enforced by the conformance tests (§6). An adapter that cannot satisfy
it is a **non-conforming implementation of this contract**, not a weaker-but-acceptable variant. The
existing `BackendCapabilities.notes` field (`capabilities.py:77`) is an informational description of the
adapter's native consistency model and latency characteristics; it is **not** a waiver and cannot make a
non-conforming provider acceptable. No new capability flag and no new setting is added. Native consistency
information stays separate from mandatory contract conformance.

**Conformance verification and rejection.** The mandatory semantics above are a contract property, not a
capability flag, not a `notes` entry, and not a configuration value. Conformance is established by
evidence and enforced at selection and startup:

- **Evidence required before an adapter claims conformance.** An adapter may claim conformance only after
  both evidence categories below are satisfied: authoritative semantic evidence for the provider, and
  passing empirical tests against a reachable backend instance (§6). `BackendCapabilities.notes` is
  descriptive only; it is never the basis of a conformance claim, an authorization, or a negotiation.
- **Provider-native guarantees are recorded separately.** A provider's native consistency options are
  recorded as provider evidence and integration notes, not as a contract capability and not through
  `notes` as an authorization mechanism. The three capability layers in `capabilities.py` (adapter-exposed
  mandatory/optional, provider-native `native_capabilities`, and version provenance) are unchanged.
- **Unknown or unverified consistency is treated as non-conforming.** An adapter whose consistency is
  unknown or unverified is not silently accepted; it is treated as non-conforming until conformance
  evidence exists, and selection must not choose it on the strength of `notes` or an assumption.
- **Rejection at selection/startup.** A known non-conforming, unqualified, or unverified adapter is
  rejected through the existing error vocabulary, never silently downgraded. Validation is split: the
  synchronous factory check (`factory._validate_capabilities`, `factory.py:57-64`) rejects identity and
  capability failures, and an asynchronous initialization/validation stage rejects provider-version and
  qualification failures. `CapabilityError` (`base.py:130-135`, `errors.py:52`) reports an unsupported
  consistency semantic, `ConfigError` (`errors.py:60`) an invalid or unqualified selection, and
  `BackendUnavailable` (`errors.py:44`) an unreachable provider. No new error type is introduced. The
  qualification evidence and the discovery stage are defined in the paragraphs below.
- **Convergence bound (unresolved).** The contract guarantees visibility converges eventually but fixes no
  maximum convergence time. An operational guarantee (for example, a convergence-latency SLO) may require
  a maximum bound; the trade-off is that a fixed bound is provider- and workload-specific and needs
  per-provider measurement and periodic re-validation, while an invented universal value would be
  arbitrary and unmeasured. No value is invented; this is recorded as an unresolved decision, and any
  bound is an operational SLO decision, not a contract capability and not a consistency mode.

**Adapter qualification — what counts as evidence.** Qualification is a property of one adapter
implementation running against a bounded set of provider configurations, not of the backend name alone.
A qualification record states:

- **Adapter implementation identity (immutable).** The distribution version is necessary but not
  sufficient: `ADAPTER_VERSION` is derived from the installed `code-memory` distribution version with a
  `0.1.0` fallback (`qdrant.py:49-58`), and a source change does not necessarily change that version, so
  the package version alone does not prove source identity. The primary identity is an immutable content
  digest of the exact adapter implementation source, or of the built artifact when one is produced,
  recorded at qualification time and reported by the adapter at runtime; no new build system or dependency
  is introduced to produce it. The git commit of the adapter source is retained as provenance metadata,
  and the distribution version as secondary metadata. A content digest is preferred over a repository-wide
  commit because a repository-wide commit changes on unrelated edits — for example documentation-only
  changes — and would unnecessarily invalidate qualification, while a source digest changes only when the
  adapter implementation changes. Where a build artifact digest (wheel or image digest) is available, it
  is recorded too. An unrecorded source change therefore changes the identity and invalidates prior
  evidence.
- **Builds without a trustworthy digest are unqualified.** A build that cannot report a trustworthy
  content digest of its adapter source or artifact — including development or dirty-tree builds — is
  treated as unqualified and rejected at selection/startup; it is not defaulted to conforming and does
  not reuse prior evidence.
- **Client package version.** The installed `qdrant-client` version (`QDRANT_CLIENT_VERSION`,
  `qdrant.py:59-60`), reported through `client_version` (`capabilities.py:78-79`).
- **Provider server version or an explicit supported range.** The discovered Qdrant server version, or
  the bounded range of server versions the evidence covers, reported through `server_version`
  (`capabilities.py:78-79`). Today the adapter reports `server_version="unknown"` (`qdrant.py:172`)
  without discovering it; discovery is defined below.
- **Relevant provider configuration fingerprint.** A fingerprint over every non-secret deployment
  configuration value that can materially affect the qualified visibility semantics. Depending on
  provider architecture this includes replication factor, read and write consistency settings, quorum
  settings, shard or partition configuration, collection configuration (for example dimensions and
  distance), and other provider-specific consistency-relevant settings. Only values that can affect the
  qualification claim are included; deployment settings that cannot affect visibility semantics are
  excluded. Secrets never enter the fingerprint: no API keys, credentials, passwords, tokens, or raw
  connection strings. Any change to a fingerprint-relevant value invalidates the record: the adapter is
  unqualified against the new configuration until requalified against it; a change outside the
  fingerprint does not invalidate qualification.
- Evidence provenance and maintenance: when the evidence was produced, by which test run, and which
  maintainer owns it, so a claim can be traced and expired.

**Two independent evidence categories — both required.** Qualification requires both of the following;
one without the other is insufficient, and a provider must satisfy both before it is accepted:

- **A. Semantic evidence.** Authoritative provider documentation or implementation-level evidence
  establishing eventual visibility for acknowledged upserts and deletes. The evidence must apply to the
  qualified provider version range and the relevant configuration, and the record identifies the source,
  its version, and the applicable semantics. If the provider cannot establish the required semantics, it
  is unqualified. Guarantees are not invented, and a successful test run does not establish the
  provider's underlying visibility semantics.
- **B. Empirical evidence.** Passing upsert-visibility and delete-visibility integration tests (§6) that
  use the corrected pre-delete visibility sequence, recorded with the provider version, client version,
  adapter implementation identity, configuration fingerprint, and the bounded observation window used.
  Passing tests alone are empirical evidence within the bound; they are never presented as proof of
  unbounded eventual consistency.

Qualification is re-established whenever it becomes stale: a change to the adapter implementation
identity, the client package version, the supported provider version range, the configuration
fingerprint, or the semantic evidence invalidates the prior record, and the adapter is unqualified
until requalified against the changed condition. Because the fingerprint covers every
consistency-relevant configuration value, any configuration change that alters the fingerprint
invalidates qualification; changes outside the fingerprint do not. Stale evidence is never reused across
identities. Because the immutable identity tracks a digest of the adapter source rather than a
repository-wide commit or only the distribution version, an unrecorded adapter source change cannot leave
the identity unchanged and silently reuse old evidence.

**Runtime eligibility — how the factory enforces it.** Eligibility is checked against a versioned
internal qualification registry: plain repository data inside the `backends` package (a versioned records
table beside `factory.py`, or an equivalent module-level constant), keyed by the full identity tuple —
backend name, adapter implementation identity, client package version, provider server version or
supported range, and configuration fingerprint. No new dependency, no database table, and no external
certification service. The factory does not ask the adapter to self-certify, does not read a user-facing
setting, and does not consult `notes`.

**Provider version discovery and the validation stage.** The factory is synchronous and does not connect,
and the adapter today reports `server_version="unknown"` (`qdrant.py:172`) without discovering the server
version. The server version is obtained by querying the Qdrant server, which requires a connection, so it
cannot be resolved inside the synchronous factory. Validation is therefore split:

- **Synchronous factory checks (no connection required).** `create_backend` verifies the backend name is
  known, the adapter reports a trustworthy immutable implementation identity, and the deployment
  configuration fingerprint is well-formed and secret-free. A backend without a reliable identity is
  unqualified and rejected here with `ConfigError` or `CapabilityError`.
- **Asynchronous initialization/validation stage (connection required).** After backend construction and
  before the services serve traffic, an asynchronous validation step discovers the provider server
  version and checks it against the registry's supported range for the recorded identity. The
  qualification check moves to this stage because server-version discovery needs a live connection.
- **Discovery failure is rejection, not silent acceptance.** If the server version cannot be determined —
  unreachable provider or unavailable version endpoint — the adapter is treated as unqualified and the
  validation fails; reachability problems surface as `BackendUnavailable` (`errors.py:44`) and
  qualification failures as `CapabilityError`/`ConfigError`. A provider version outside every qualified
  range is likewise unqualified and rejected. A matching, current entry marks the adapter
  runtime-eligible and the backend proceeds. Absence of evidence is never treated as consent: an adapter
  with no qualification record is rejected, not defaulted to conforming.

The registry records qualification of the adapter implementation against provider versions and
configurations; it is not a consistency mode, not a capability, and not user-facing. **Status: proposed
contract.** The registry, the immutable identity, and the asynchronous validation stage are not
implemented today; this is the proposed architecture, subject to separate authorisation and
implementation, and no runtime enforcement is claimed here.

**No configurable consistency mode.** The contract does not expose a consistency setting or profile. A new
configurable consistency mode is introduced only if a demonstrated need arises; until then a single
mandatory semantic applies to every conforming backend.

**Application handling of temporarily invisible writes.** The live services must never misclassify a
temporarily invisible point as a missing record, and must never trigger unsafe repair from invisibility:

- **Search** (`retrieval/search.py`): an acknowledged-but-invisible point is a recall gap, not a missing
  record. It is not fabricated, not marked deleted, and does not alter the PG hydration or isolation
  re-check.
- **Skip-existing** (`sync/writepath.py:95-100,216-233`): `existing_ids` reporting an id absent means
  "not confirmed present", so the record is re-upserted. Upsert is idempotent by id, so a duplicate write
  is harmless; the invisibility is never treated as evidence to delete.
- **Migration transfer** (`get_by_ids`, `backends/base.py:171-178`): an absent id falls back to
  re-embedding from PostgreSQL, which remains authoritative.
- **Reconciliation** (`sync/reconcile.py`): scan invisibility is never evidence of absence (§4.2); the
  §7.6 three-condition rule, evaluated against PostgreSQL, gates every deletion.

**No contradiction with PostgreSQL authority or OD-8.** PostgreSQL stays authoritative for ownership and
snapshot membership; the vector store's visibility model affects only **when** a derived point becomes
searchable, never **whether** it belongs. OD-8 is unchanged.

**Status.** Proposed. This guarantee is not yet present in `base.py`; adding it is a Stage 1 contract
documentation change subject to owner approval (PD-25), not an implemented behaviour.

---

## 5. Service-by-service migration sequence

Stages are ordered by dependency. Stage 0 is this document. Stages 1–6 are implementation, each gated by
its own owner approval. The order below is the dependency order the source supports; it is not collapsed
into one step.

### Stage 0 — Contract and operation inventory approval (this document)

Produce and approve this plan. No code changes. Owner approval of the contract extension (§4.2) and the
lifecycle decision (§4.3) is the gate for Stage 1.

### Stage 1 — Extend the contract, reconcile duplicates, and establish sole client ownership

- Add `scroll()` to `VectorStoreBackend` (`backends/base.py`) and implement it in `QdrantBackend`
  (`backends/qdrant.py`) by mapping the opaque cursor to the Qdrant offset.
- Document the mandatory consistency guarantee (§4.6) in the `VectorStoreBackend` contract docstring; no
  new capability and no new setting is added.
- Add the internal qualification registry, the immutable adapter implementation identity (source digest),
  and the split eligibility check (§4.6): a versioned records table keyed by backend name, adapter source
  digest, client package version, provider server version or supported range, and configuration
  fingerprint; synchronous factory checks reject identity and capability failures, and an asynchronous
  initialization/validation stage discovers the provider server version and rejects unknown or
  out-of-range versions via `ConfigError`/`CapabilityError`/`BackendUnavailable`. No user-facing
  consistency flag and no new dependency.
- Add consistency conformance tests (§4.6, §6) that exercise upsert and delete visibility — the
  delete-visibility test proves pre-delete visibility — and reject a non-conforming or unqualified
  adapter at selection/startup through the existing error path (`base.py:130-135`, `factory.py:57-64`).
  Consistency verification is a Stage 1 deliverable, not implied.
- Reconcile the duplicate `VectorRecord` and `CollectionConfigError` (§4.1).
- Commit the client-lifecycle decision to **Option 1** (§4.3); Option 2 is not an implementation
  alternative. Final architecture: `VectorStoreBackend` is the sole vector client owner — readiness uses
  the backend (`QdrantDatabase.check()` unified onto `QdrantBackend.health()`), bootstrap uses
  `backend.ensure_collection(...)` (Stage 3), and `QdrantDatabase` is removed from the application path
  (Stage 5). No second lifecycle owner is retained.
- **Establish sole ownership in this stage (§4.3 transitional sequence).** In one change: `shutdown()`
  closes `vector_backend` instead of `qdrant`, the wrapper is removed from the shutdown tuple, and
  `QdrantDatabase` becomes ownership-aware (§4.3 wrapper ownership compatibility): an injected client is
  retained by the caller and never closed by the wrapper, while an internally constructed client is owned
  and closed exactly once by the wrapper. The application passes the backend-owned client, so the wrapper
  is non-owning in the application path and no application code path can close the backend-owned client.
  From this point the backend — which owns the client (`_owns_client = True`) — is the only object
  authorised to close the application's client, and `QdrantDatabase` is explicitly non-owning. Readiness
  and bootstrap keep using the wrapper until their migration stages. Lifecycle tests cover both wrapper
  ownership cases — an injected-client wrapper does not close the injected client, and an internally
  constructed wrapper closes its own client exactly once — and assert shutdown closes the backend exactly
  once. No later stage re-transfers ownership; Stage 5 only removes the wrapper.
- Add conformance tests for `scroll()` (§6).

This establishes the final contract surface and the lifecycle direction before any service is migrated.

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
- Lifecycle ownership is unchanged in this stage: the backend remains the sole authorised closer and
  `QdrantDatabase` remains non-owning; it is used for operations and bootstrap but not for closing
  (§4.3 transitional sequence).
- Propagate the constructor change to `RepositoryIndexer`, `AgentMemoryService`, and the documentation
  services (§4.4). No MCP tool signature changes.

### Stage 4 — Migrate reconciliation to non-destructive scanning (reporting only)

- Change `QdrantReconciler` to accept a `VectorStoreBackend` and call `backend.scroll(...)` for the
  orphan scan (`sync/reconcile.py:46-109`).
- Migrate the mechanics only: `self._client.scroll(...)` → `self._backend.scroll(...)`, keeping the page
  size (`SCROLL_PAGE_SIZE = 256`).
- **Restrict Stage 4 to non-destructive scanning and reporting.** The migrated reconciler scans, detects
  orphan and stale points, and reports them (via `ReconcileSummary`); it does **not** delete. Backfill of
  missing points via idempotent `sync.sync_records(...)` is the only permitted mutation and is
  non-destructive.
- **Defer destructive deletion migration.** The current Python skeleton deletes on "no PG row **or** stale
  `content_hash`" (`sync/reconcile.py:90-95`). This is **not** the §7.6 three-condition rule, which lives
  in the Rust Core, and it must not be carried into the provider-independent path as a deletion
  authority. Destructive reconciliation (deletes) is deferred until the approved §7.6 Rust Core
  reconciler lands at Incremental Stage 1 (PD-6) and is separately authorised. A stale `content_hash`
  alone must never authorise deletion of a point whose PostgreSQL row exists; under §7.6 such a point is
  updated (re-upserted), not deleted.
- **Partial or best-effort scans cannot independently authorise deletion.** Deletion requires the full §7.6
  three-condition gate evaluated against PostgreSQL, independent of scan completeness (§4.2). Because
  Stage 4 performs no deletes, this guarantee holds trivially here and is not weakened.
- **The reconciler stays unwired.** `reconcile_interval_seconds = 0`; Stage 4 migrates the type and its
  scan mechanics but does not wire or enable it. Wiring remains a separate decision.

### Stage 5 — Remove raw-client access from the application layer

- Change `mcp_server._vector_clients()` to return the backend (`mcp_server.py:194-199`).
- Change `application.py` to hold the backend as the sole vector owner and remove the raw-client wrap
  (§4.3). Remove or thin `QdrantDatabase`.
- **Wrapper removal (§4.3 transitional sequence).** Ownership was already established at Stage 1: the
  backend is the sole authorised closer and `QdrantDatabase` is non-owning. This stage removes or thins
  `QdrantDatabase` from the application path, completing the wrapper removal without changing any close
  authority. The client is still closed exactly once by the backend; no double-close, no leak, and no
  ambiguous intermediate state.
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
- **Consistency conformance (§4.6).** Extend the contract suite with tests that exercise the mandatory
  eventual-visibility semantics against a reachable backend:
  - **Upsert visibility.** Upsert an acknowledged point, then poll `search` until the point appears,
    within a bounded observation window (a fixed poll count and wall-clock deadline). Assert it becomes
    visible.
  - **Delete visibility (pre-delete visibility is proved).** A delete-visibility test can pass vacuously
    if the point was never searchable before the delete, so the sequence establishes that the point was
    actually visible first:
    1. Create a uniquely identified test point with a controlled vector and an isolated filter value.
    2. Upsert it and wait for acknowledgement.
    3. Poll `search` until the point becomes visible, within the bounded observation window.
    4. Assert the point is actually visible before the delete; if it never becomes visible, the test
       fails — deleting a point that was never visible proves nothing about delete visibility.
    5. Issue the delete and wait for acknowledgement.
    6. Poll the same search semantics (same query, vector, and filter) until the point disappears,
       within the same bounded window.
    7. Fail if the point remains visible past the bounded window.
  - **Test assumptions.** The delete-visibility test assumes successful operation acknowledgement for
    both upsert and delete; a reachable and healthy provider; no conflicting concurrent writes to the
    same point ID during the test; stable query/vector/filter semantics throughout; and continued
    polling within the observation window. A violated assumption invalidates the result rather than
    passing it silently.
  - **Bounded window, not proof.** The window establishes that visibility converges within the bound for
    the tested provider and workload; it is empirical evidence, not a mathematical proof of the unbounded
    "eventually" guarantee. Passing within a bound does not convert the guarantee into a proven bound.
  - **No read-after-write assertion.** Tests do not require visibility immediately after acknowledgement.
  - **Unverified adapters.** An adapter without recorded conformance evidence is rejected at
    selection/startup through the qualification registry (§4.6), not silently accepted, and is not run
    as if conforming.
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
| 4 | Lifecycle double-close | The verified current state lets two objects close the same client: the backend is constructed owning it (`_owns_client = True`) and its `close()` would close it, while `QdrantDatabase.close()` closes unconditionally and `shutdown()` invokes only the wrapper. §4.3 resolves this: Option 1 with ownership established at Stage 1 — the backend becomes the sole authorised closer for the application's client, and `QdrantDatabase` becomes ownership-aware in the same change (injected client: the caller retains ownership; internally constructed client: the wrapper owns it and closes it exactly once), so no application path closes the backend-owned client and no independently constructed client leaks. No stage has two authorised closers or a leak. The choice is an implementation note. |
| 5 | Reconciler is unwired | `reconcile_interval_seconds = 0`; the reconciler is superseded at Incremental Stage 1 (PD-6). Stage 4 migrates non-destructive scanning and reporting only and defers destructive deletion to the approved §7.6 Rust Core reconciler; it has no runtime effect until wired. Wiring is a separate decision. |
| 6 | `AgentMemoryService` not exposed via MCP | `memory/service.py` is implemented but not wired into `mcp_server.py`. Migrating its constructor is safe but unobservable until exposed. |
| 7 | Consistency/visibility assumptions | The contract is silent on consistency today; §4.6 proposes a mandatory conformance requirement (eventual visibility in both directions; no read-after-write requirement). A backend that cannot satisfy it is non-conforming and must be rejected explicitly at selection/startup, not silently downgraded. The live path must not assume Qdrant's synchronous visibility. UQ-6 (MongoDB) remains open. |
| 8 | No benchmark claims | No profile is "measured" until §H.4 runs. This migration makes no performance claim. |
| 9 | Convergence bound for operational guarantees | The contract guarantees eventual visibility but fixes no maximum convergence time (§4.6). An operational SLO may require a bound; a fixed bound is provider- and workload-specific and needs per-provider measurement and periodic re-validation, while an invented universal value would be arbitrary. Recorded as an unresolved decision; no value invented, and any bound is an SLO decision, not a contract capability or consistency mode. |
| 10 | Qualification evidence maintenance | Qualification is per adapter immutable implementation identity and provider configuration range (§4.6). Any relevant identity change makes prior evidence stale and the adapter unqualified until requalified; the registry needs a named maintainer and a requalification trigger, or it silently rots. The registry is repository data — no external certification service. |

---

## 9. Acceptance criteria

The migration is complete when all of the following hold:

1. No application module outside `backends/` imports `qdrant_client` or constructs an
   `AsyncQdrantClient`; every vector operation goes through `VectorStoreBackend`.
2. The contract exposes `scroll()` and the Qdrant adapter implements it with conformance tests passing.
3. The mandatory consistency semantics (§4.6) are verified: conformance tests exercise both upsert and
   delete visibility within a bounded observation window, the delete-visibility test proves pre-delete
   visibility (§6), and qualification requires both evidence categories — semantic evidence (authoritative
   provider documentation or implementation-level evidence establishing eventual visibility for the
   qualified provider version range and configuration) and empirical evidence (passing visibility tests
   recorded with provider version, client version, adapter implementation identity, configuration
   fingerprint, and bounded observation window); unqualified, stale, or unknown adapters are rejected at
   selection/startup via the qualification registry (`CapabilityError`/`ConfigError`/`BackendUnavailable`)
   rather than silently accepted. Finite tests are recorded as evidence within the bound, not as proof of
   the unbounded guarantee.
4. `SemanticSearchService`, `QdrantSyncService`, and the collection bootstrap accept and use the backend
   with behaviour unchanged; the `QdrantReconciler` accepts the backend and performs non-destructive
   scanning and reporting only, with no deletes.
5. Client lifecycle follows §4.3 Option 1: `VectorStoreBackend` is the sole vector client owner and the
   only object authorised to close the application's client from Stage 1 onward; application readiness
   uses the backend; collection bootstrap uses `ensure_collection()`; `QdrantDatabase` is non-owning in
   the application path and its `close()` cannot close the shared client, while an independently
   constructed wrapper client is owned by the wrapper and closed exactly once — lifecycle tests cover
   both ownership cases; shutdown closes the backend exactly once; and no stage has two authorised
   closers, a double-close, or a leak.
6. PG-first write ordering, PG hydration and isolation re-check, retry and failed-sync semantics, and all
   MCP tool contracts are unchanged. The §7.6 deletion rule is unchanged and is not introduced into or
   enforced by the Python path by this migration; destructive reconciliation remains deferred to the
   approved §7.6 Rust Core reconciler (PD-6).
7. Collection names, UUIDv7 point ids, payload fields, and 1024-dim Cosine pinning are unchanged.
8. The full suite, ruff, and mypy pass; integration tests skip cleanly without the database gate.
9. No ADR is modified; no schema, dependency, Docker, or vector-data change occurs.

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

**Dependency authorisation is per-decision.** Approving PD-25 does not implicitly approve PD-10, PD-17,
or PD-6; each retains its own Proposed status and its own authorisation field. Each implementation stage
(Stages 1–6) remains individually gated by the owner authorisation recorded against PD-25; Stage 0 is
design only. Stage 4 must respect the Incremental Indexing roadmap and its supersession decisions: the
Python reconciler skeleton's destructive deletion path is superseded by the Rust Core §7.6 reconciler at
Incremental Stage 1 (PD-6), so Stage 4 restricts the Python reconciler to non-destructive scanning and
reporting and does not carry the skeleton's unsafe "no PG row or stale hash" deletion into the
provider-independent path. Destructive reconciliation is deferred until the approved §7.6 reconciler is
separately authorised.

---

*End of provider-independent-execution-path-plan.md*