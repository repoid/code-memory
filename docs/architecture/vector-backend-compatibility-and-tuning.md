# Code Memory — Vector Backend Compatibility and Tuning Architecture

**Status.** Proposed architecture description. The compatibility contract, capability model, Qdrant
adapter, backend factory, and both configuration modes are implemented in Python (see §8). Capability
descriptors now separate adapter-exposed capabilities from provider-native features and report the
adapter, client, and server versions distinctly. Native-tuned mode is selected and validated but
applies only a benchmarked mapping; with no implemented mapping it fails clearly rather than silently
doing nothing. Non-Qdrant adapters and the Rust Core are proposed only.

**Date.** 2026-12-21.

**Baseline.** `main` @ `d8ea78e` (clean tree). The baseline previously cited as `bbd3396` was
superseded by `7df73fc` (vector-backend abstraction and tuning profiles), `5a15a0c`
(retrieval-efficiency and token-optimization documentation), and `d8ea78e` (backend capability and
tuning hardening); the `1ddb116` baseline cited in `platform-evolution-plan.md` was superseded by
`db1cd64` and `bbd3396`, both documentation-only.

**Source documents.**
`multi-backend-vector-storage-assessment.md` (Proposed, not an ADR),
`multi-backend-vector-storage-owner-decision-review.md` (Proposed; MBR-01…MBR-11, UQ-1…UQ-11),
`platform-evolution-plan.md`, `platform-evolution-owner-decisions.md` (PD-1…PD-17),
`decisions.md` (ADR-001…ADR-006), `uuid-qdrant-contract.md`, `incremental-indexing-plan.md` (Rev 4.3).

---

## 1. Purpose and authorization boundary

This document separates two concerns that the multi-backend workstream had been conflating:

1. **Compatibility** — the portable contract every vector backend must satisfy so that one Code
   Memory deployment can run against a different vector store without changing behaviour.
2. **Performance and tuning** — how a deployment deliberately trades latency, throughput, recall,
   memory, and disk for a specific backend.

The goal is **not** six adapters for their own sake. Six adapters are the consequence of a contract,
not its purpose. Without a contract, each adapter is a separate integration project; with one, each
adapter is a bounded implementation of a known surface.

**Authorization.** This document describes architecture and records what is implemented. It does not
approve implementation of anything not already authorized. It modifies no ADR, does not change the
assessment, and does not change the incremental-indexing plan. Provider migration, Stage 0
execution, database schema changes, dependency additions, and Compose changes remain subject to
their own owner approvals.

---

## 2. Compatibility versus performance

### 2.1 The distinction

| Dimension | Compatibility (mandatory) | Performance (optional, deliberate) |
| --- | --- | --- |
| Question | Does this backend behave correctly? | Does this backend behave well *for this workload*? |
| Scope | Contract every backend must satisfy | Provider-specific settings and index choices |
| Failure mode | Explicit error at validation time | Suboptimal latency, throughput, recall, or memory |
| Change cost | Requires a contract change | Requires a configuration change |
| Cross-provider | Identical semantics | Different knobs per provider |

The critical rule: **a compatibility requirement is never satisfied by a silent downgrade.** If a
backend cannot satisfy a mandatory capability, validation fails and the deployment does not start.
If a backend cannot satisfy a tuning preference, the deployment starts with a documented deviation.

### 2.2 Why tuning must not leak into compatibility

Index build choices (index type, quantization, probe counts) change *how* results are produced, not
*what* the contract promises. A backend that returns approximate nearest neighbours under a tuning
profile still satisfies the dense-search contract. Conversely, a backend that cannot filter by
metadata fails the contract regardless of tuning. Mixing the two makes a tuning change look like a
behaviour change and makes a behaviour change look like a tuning change.

### 2.3 Consequence for the six-provider scope

The six-provider scope (Qdrant, LanceDB, Vespa, PostgreSQL/pgvector, MongoDB Vector Search, Redis 8
Search) is retained. Each provider is evaluated against the same mandatory contract, and each has a
different natural tuning surface. No provider is disqualified; the differentiators are operational
model, licensing posture, and index-visibility semantics (assessment §D.7).

---

## 3. The portable compatibility contract

### 3.1 Mandatory operations

Derived from what the existing write path, reconciliation, and isolation already depend on
(assessment §C.1). Every backend must implement all of these.

| Operation | Contract | Why it is mandatory |
| --- | --- | --- |
| `connect()` / `initialize()` | Establish client; idempotent | Startup and reconnection |
| `health()` | Reachability plus configured collection status; **never creates** | Readiness reporting; contrast `ensure_collection` which does create |
| `ensure_collection(name, vector_config)` | Create or validate; mismatch → explicit error | Collection pinning (1024 dims, Cosine) |
| `upsert(collection, records)` | Idempotent by id; batch accepted | PG-first write path |
| `delete(collection, ids)` | Mirrors PG delete; idempotent | Mirrored deletion |
| `get_by_ids(collection, ids, with_vectors=True)` | Retrieve by id **including vector values** | Migration transfer without re-embedding |
| `batch(collection, ops)` | Batched upsert/delete where supported; per-record fallback for correctness | Indexing throughput |
| `search(collection, vector, filters, limit, ...)` | Dense ANN with metadata filtering | Retrieval |
| `collection_info(collection)` | Name, dimensions, distance, count, index status | Capability and config reporting |
| `close()` | Resource cleanup; idempotent | Shutdown |

### 3.2 Mandatory semantic guarantees

These are behavioural, not method signatures. A backend passes only if it honours all of them.

- **UUIDv7 point identity.** The point id equals `code_chunks.id` (UUIDv7, ADR-003). Adapters accept
  stable external ids; none generates its own.
- **PG-authoritative ownership and membership.** PostgreSQL is authoritative for chunk ownership and
  snapshot membership (OD-8). Payload fields are scope hints, never membership authority. No backend
  may serve a chunk absent from PostgreSQL.
- **Scope isolation.** Mandatory metadata filtering on `project_id`, `repository_id`, `branch_id`,
  `commit_sha`. Isolation is enforced at the vector layer *and* re-checked by PG hydration.
- **PG-first write ordering.** The PG row commits first; the vector write follows. There is no
  distributed transaction. A failed vector write leaves the PG row intact for reconciliation.
- **Consistency and visibility.** The backend's natural visibility model is reported, not disguised.
  Qdrant is synchronous; pgvector is transactional; MongoDB is eventually consistent and must be
  handled explicitly (UQ-6), never silently accepted as equivalent.
- **Reconciliation compatibility.** Scope A/B semantics and the §7.6 three-condition deletion rule
  (id absent from the expected set **and** no `code_chunks` row **and** payload scope matches) are
  unchanged for every backend. The reconciler resolves ids against PG **before** any delete.
- **Snapshot behaviour.** Snapshot activation is a PG-only pointer update, never a vector-backend
  operation. Provider snapshots are backup mechanics, not membership.
- **Error and retry semantics.** Provider exceptions normalize into `VectorStoreError` subclasses
  (`BackendUnavailable`, `CollectionConfigError`, `CapabilityError`, `SyncError`) carrying
  collection, record ids, and stage. Per-record `SyncFailure` marking is preserved; `retry_failed`
  re-embeds preserved records; a delete supersedes a failed upsert.

### 3.3 Optional capabilities

Optional capabilities extend the mandatory contract; they never replace it (assessment §C.2,
MBR-09).

| Capability | Class | Notes |
| --- | --- | --- |
| Partial update | Optional | Sync needs only idempotent `upsert`; extension `PartialUpdateBackend` |
| Sparse vectors | Optional | Provider-specific |
| Hybrid search | Optional | Qdrant query API, Vespa, Redis `FT.HYBRID`, MongoDB `$rankFusion` |
| Full-text search | Optional | Not used by current pipelines |
| Quantization | Optional | Qdrant, Redis |
| Advanced ranking | Optional | Vespa rank profiles |
| Distributed search | Optional | Qdrant cluster, Vespa, Redis cluster policies |
| Replication / HA | Optional | Provider-specific |

**Validation rule.** A backend that does not declare a mandatory capability fails validation with an
explicit error naming the capability and the backend. There is no fallback path and no fake success.
Optional capabilities are checked before use, so a deployment that requests hybrid search against a
backend without it fails at configuration time rather than at query time.

---

## 4. Capability descriptors

### 4.1 Shape

A capability descriptor is data, not code. It declares what the backend supports so that
configuration can be validated before the deployment starts.

```
capabilities = {
  "backend": "<name>",
  "version": "<version>",
  "mandatory": {
    "dense_search": true,
    "metadata_filtering": true,
    "crud": true,
    "get_by_ids_with_vectors": true,
    "batch_interface": true
  },
  "optional": {
    "partial_update": false,
    "sparse_vectors": false,
    "hybrid_search": false,
    "full_text_search": false,
    "quantization": false,
    "advanced_ranking": false,
    "distributed_search": false,
    "replication": false
  },
  "vector_config": {"dimensions": 1024, "distance": "cosine"}
}
```

### 4.2 Reporting

The descriptor is reported at startup (assessment §E.3) alongside backend name, version,
configured collections status, and the embedding model and dimensions. `health()` reports missing
collections; it does not create them. Secrets are never logged.

### 4.3 Versioning

Capability descriptors are versioned with the contract, not with the backend. A backend may adopt a
newer contract version; a deployment pins the contract version it was validated against. Capability
drift across a backend upgrade is detected by re-validation, not assumed.

A reported version is never ambiguous about what it identifies. The adapter reports the Code Memory
adapter implementation version (`version`), the installed client package version (`client_version`),
and the server version (`server_version`, unknown until a connection is made), so a consumer can
distinguish the adapter, the client library, and the deployed provider.

---

## 5. Tuning profiles

### 5.1 Named profiles

Five workload profiles are proposed (PD-12). **None exists in any prior document**; this is
net-new. Each profile expresses intent; the mapping to provider knobs is per provider.

| Profile | Intent | Expected provider behaviour |
| --- | --- | --- |
| `balanced` | Default; no deliberate trade-off | Provider defaults, no overrides |
| `low_latency` | Minimize query latency | Smaller index candidates, fewer probes, less quantization rescoring |
| `high_throughput` | Maximize ingestion rate | Larger batches, deferred index builds, relaxed consistency where allowed |
| `low_memory` | Bound resident memory | Quantized or brute-force indexes, reduced graph residency |
| `high_recall` | Maximize result quality | Larger candidate sets, exact or near-exact search, rescore enabled |

### 5.2 Provider-specific mapping

The same nominal profile maps to **different knobs and different costs** per provider. A single
global tuning value applied to every provider is wrong (PD-12 option C).

| Provider | Representative tunables | Profile-sensitive knobs |
| --- | --- | --- |
| Qdrant | HNSW `m`, `ef_construction`; quantization (scalar int8, binary, product, TurboQuant); rescore and oversampling | `ef` at query time, quantization residency, rescore on/off |
| LanceDB | `m`, `ef_construction` (start 150), `refine_factor`, `nprobes` / `search_effort`, `bypass_vector_index` | index type (IVF_FLAT/PQ/SQ/RQ/HNSW), metric must match index or search silently falls back to brute force (UQ-5) |
| pgvector | `m` (16), `ef_construction` (64), `hnsw.ef_search` (40), `hnsw.max_scan_tuples` (20000); `ivfflat.probes`; `halfvec`; `binary_quantize()` | exact-vs-ANN choice, index type, probe count, quantization |
| MongoDB | HNSW vs exact (ENN); `$rankFusion` `rank_constant` (60) | index type, fusion parameters |
| Redis 8 | `M` (16), `EF_CONSTRUCTION` (200), `EF_RUNTIME` (10), `EPSILON` (0.01); SQ8 compression; BFLOAT16/FLOAT16/INT8 | graph residency, runtime `ef`, compression type |
| Vespa | HNSW variant parameters; rank-profile first-phase expressions; dynamic drop thresholds | rank profile, quantization, redundancy |

### 5.3 Measurement status

**No benchmark results exist.** Assessment §H.4 is methodology only. The scale anchor is ~1.2k
chunks (1184 points, 1024 dims, Cosine) — too small for scalability conclusions. `INDEXING_WORKERS=1`
is a configured value; it does not demonstrate that the GIL is the bottleneck. No profile may be
described as "measured" until §H.4 has actually run on recorded hardware.

---

## 6. Configuration modes

### 6.1 Two modes

| Mode | Purpose | Settings surface |
| --- | --- | --- |
| `compatibility` | Same behaviour across providers; portable contract only | Mandatory contract; conservative provider settings; no profile overrides |
| `native_tuned` | Deliberate provider optimization | Profile mapping plus per-provider overrides |

**Rules.**

- `compatibility` is the default and the safe path. It guarantees that switching `VECTOR_BACKEND`
  does not change observable behaviour beyond the backend's own visibility model.
- `native_tuned` is opt-in. Settings validated under `compatibility` are re-validated when the mode
  changes, because the allowed surface differs.
- `native_tuned` applies only a benchmarked per-provider mapping for the selected profile. When the
  backend has no implemented mapping for that profile, startup fails clearly instead of silently
  doing nothing; it never falls back to `compatibility` on its own.
- Mode is **deployment-scoped**, not request-scoped. Settings affect index build and query cost,
  which are not request attributes.
- Migration between modes is an explicit operator action, not an automatic fallback.

### 6.2 Scope

One selected backend per normal deployment. Profiles are scoped per Core deployment, workload, and
collection — never per request. Migration is an explicit operational workflow with no permanent
dual-write (assessment §E.1). A provider change requires draining in-flight work and re-validating
capabilities before the new configuration takes effect.

### 6.3 Relationship to existing modes

This extends, and does not replace, the assessment's normal-mode vs migration-mode distinction
(§E.1). Migration mode remains a separate operational mode with its own source/target settings.

---

## 7. Python/Rust parity and TypeScript boundaries

### 7.1 Parity strategy

Parity is **behavioural**, not API-shaped (PD-14).

- One shared set of behavioural contract tests defines correctness for both cores.
- **Python is the reference implementation.** The Rust Core implements the same contract and passes
  the same fixtures.
- The Rust Core is **independently deployable** and must not require the Dashboard.
- Language-level API parity is not the goal; Rust is not forced into Python-shaped ergonomics.

### 7.2 Rust ecosystem readiness (researched, not implemented)

Versions verified against crates.io on 2026-12-21. No Rust service directory exists yet.

| Boundary | Candidate | Version | License | Verdict |
| --- | --- | --- | --- | --- |
| Async PostgreSQL | `sqlx` | 0.9.1 | MIT OR Apache-2.0 | Clearly superior: pure Rust, compile-time-checked queries, built-in pooling |
| Async PostgreSQL (alt) | `tokio-postgres` | 0.7.19 | MIT OR Apache-2.0 | Lower-level; manual pooling via `bb8`/`deadpool` |
| Qdrant client | `qdrant-client` | 1.20.0 | Apache-2.0 | Only official option; gRPC via tonic+prost, needs port 6334 |
| Tree-sitter | `tree-sitter` + `tree-sitter-language-pack` | 0.27.3 / 2.2.0 | MIT | **426 precompiled parsers** in one crate; removes the Python subprocess |
| Markdown | `comrak` | 1.4.0 | MIT | Full CommonMark + GFM; best compliance |
| Markdown (alt) | `pulldown-cmark` | 0.13.6 | MIT | Faster pull-parser; lighter GFM |
| Embeddings | `reqwest` + `serde_json` | 0.13.5 | MIT OR Apache-2.0 | Straightforward against `/v1/embeddings`; `async-openai` 0.43.0 targets OpenAI's shape, less portable |
| Transport | `prost` + `tonic` | 0.14.6 / 0.14.11 | Apache-2.0 | Typed contracts for worker fan-out |
| Transport (alt) | `axum` + `serde_json` | 0.8.9 | MIT OR Apache-2.0 | Lower friction for a Python↔Rust boundary |
| Async runtime | `tokio` | 1.55.0 | MIT | Standard |
| OpenAPI codegen | `utoipa` | 6.0.0 | MIT OR Apache-2.0 | Generates specs *from* Rust types; no mature Rust-from-OpenAPI codegen (`utoapa`, `ugoapa`, `openmirror` all 404) |

**pgvector from Rust.** No first-class pgvector type exists in `sqlx` or `tokio-postgres`. Use raw
SQL with `::vector` casts and pass embeddings as text (`'[1,2,3]'::vector`); `query()`/`query_scalar()`
handle `<=>` and `<->` without a custom `Type` impl.

**Licensing.** Every candidate is MIT or Apache-2.0. No GPL contamination. Apache-2.0 components
(`prost`, `tonic`, `qdrant-client`) are compatible with MIT for internal use.

**Grammar reuse.** Ship `.scm` query files as data loaded at runtime; parsers come from the language
pack. No need to shell out to Python.

### 7.3 TypeScript boundaries

**No Node/TypeScript runtime in either Core** (PD-15). There is no demonstrated need for Node in a
CPU-bound indexing/retrieval path, and a subprocess would add a runtime dependency to both cores for
unproven benefit.

Shared artefacts are **data, not processes**: JSON Schema or protobuf fixtures, grammar/query
definitions, and conformance test fixtures. Drift is caught by the shared contract fixtures rather
than by a runtime bridge.

`services/` currently contains only `code-memory` (Python) and `unsloth-vulkan`. There is no
Dashboard and no Rust Core.

### 7.4 Recommendation

Native Rust is clearly superior at every boundary listed in §7.2. The one place a shared
language-neutral schema is the better mechanism is the **Python↔Rust worker API contract**: define it
once, consume it on both sides, rather than coupling the two runtimes.

**Not authorized yet.** No Rust service directory is created and no deployment architecture changes
until the Rust Core owner decision (PD-1) and its phase are approved. Benchmark promotion criteria
(PD-16) must be written before results exist.

---

## 8. Implementation status

### 8.1 Implemented (Python reference slice)

| Item | Status | Location |
| --- | --- | --- |
| Provider-independent vector-backend contract | **Implemented** | `backends/base.py` |
| Capability model with adapter-exposed vs provider-native split and version provenance | **Implemented** | `backends/capabilities.py`, `backends/errors.py`, `backends/base.py` |
| Qdrant adapter behind the contract | **Implemented** | `backends/qdrant.py` |
| Client ownership: a wrapped client is not closed by the backend | **Implemented** | `backends/qdrant.py` |
| Backend factory and `VECTOR_BACKEND` selection | **Implemented** | `backends/factory.py`, `config/settings.py` |
| Compatibility mode (default); reports that tuning was not applied | **Implemented** | `config/settings.py`, `backends/tuning.py`, `backends/factory.py` |
| Native-tuned mode: validated selection and startup report | **Implemented** | `config/settings.py`, `backends/tuning.py`, `backends/factory.py` |
| Native-tuned benchmark mapping application | **Mechanism implemented; no mapping yet** — fails clearly until a profile is benchmarked | `backends/tuning.py`, `backends/factory.py`, `backends/qdrant.py` |
| Vector backend configuration fields (`VECTOR_BACKEND`, `VECTOR_CONFIG_MODE`, `VECTOR_TUNING_PROFILE`) | **Implemented** | `config/settings.py` |
| Contract conformance and configuration tests | **Implemented** | `tests/test_backends.py` (49 tests) |

Behaviour preserved by the slice: unchanged collection names, unchanged UUIDv7 point ids, unchanged
payload fields and filtering, unchanged 1024-dim Cosine pinning, unchanged PG-first write ordering,
unchanged PG hydration and isolation checks, unchanged error and retry semantics, unchanged MCP tool
contracts.

### 8.1.1 Implementation layers and exposure

The items above sit at different maturity levels and must not be conflated:

| Layer | Status | Detail |
| --- | --- | --- |
| Contract groundwork (portable `VectorStoreBackend`, capabilities, errors, tuning) | **Implemented** | `backends/base.py`, `capabilities.py`, `errors.py`, `tuning.py` |
| Qdrant adapter behind the contract | **Implemented** | `backends/qdrant.py` |
| Features exposed by the adapter through the contract | **Dense search, metadata filtering, CRUD, get-by-ids-with-vectors, batch** | Optional capabilities (hybrid search, sparse vectors, full-text search, quantization, partial update, advanced ranking, distributed search, replication) are provider-native but **not exposed**; they are reported in `native_capabilities` and are not negotiable through the contract |
| Features used by the live application path | **Not via the contract** | The live path (`application.py`, `database/qdrant.py`, `mcp_server.py`, `retrieval/search.py`) holds and queries `AsyncQdrantClient` / `QdrantDatabase` directly; `VectorStoreBackend.search` and `upsert` are implemented but not yet on the live query path |
| Provider-independent execution-path migration | **Proposed / future** | Routing the live application path through `VectorStoreBackend` so behaviour is provider-independent; not started |

### 8.2 Proposed, not implemented

| Item | Status |
| --- | --- |
| Non-Qdrant adapters (pgvector, LanceDB, MongoDB, Redis, Vespa) | **Proposed** — deferred by MBR-03…MBR-07 |
| pgvector installation | **Proposed** |
| Provider migration tooling (§G) | **Proposed** — execution gated by OD-7 pattern |
| Rust Core | **Proposed** — no service directory exists |
| Dashboard | **Proposed** |
| Durable asynchronous indexing | **Proposed** |
| Semantic chunking | **Proposed** |
| Benchmark results | **Not run** — methodology only (§H.4) |
| Tuning profile "measured" claims | **Not claimed** — no measurements exist |

### 8.3 Explicitly not done in this slice

No non-Qdrant adapter was installed. No pgvector install. No database or schema change, no Alembic
migration, no PostgreSQL image change, no Compose change, no Redis deployment change, no
vector-store data change, no re-indexing or reconciliation, no Rust Core implementation, no Node or
TypeScript runtime in either Core, no automatic provider migration, and no permanent dual-write.

---

## 9. Owner decisions referenced

| PD | Subject | Status |
| --- | --- | --- |
| PD-8 | Vector backend selection (MBR register) | Proposed |
| PD-10 | Compatibility contract and capability negotiation | Proposed |
| PD-11 | Compatibility mode versus native-tuned mode | Proposed |
| PD-12 | Tuning profiles and provider-specific settings | Proposed |
| PD-13 | Configuration scope and runtime reconfiguration | Proposed |
| PD-14 | Python/Rust contract parity | Proposed |
| PD-15 | TypeScript boundaries | Proposed |
| PD-16 | Benchmark and Rust promotion criteria | Proposed |
| PD-17 | Adapter implementation priority | Proposed |

No PD in this document is approved by recording it. MBR-01…MBR-11 retain their existing identifiers
and **Proposed** statuses.

---

## 10. Conflicts and open items

| # | Item | Resolution path |
| --- | --- | --- |
| 1 | ADR-002 rejects pgvector; assessment proposes it | PD-8 |
| 2 | ADR-001 "never vector migration" vs transfer-first provider migration | UQ-2 — clarify or supersede before first migration |
| 3 | pgvector recall posture differs from Qdrant ANN | UQ-1 — index decision at MBR-03 implementation |
| 4 | MongoDB eventual index visibility vs PG-authoritative immediacy | UQ-6 |
| 5 | LanceDB silent brute-force fallback on metric mismatch | UQ-5 |
| 6 | Redis memory residency with no corpus-size model | UQ-7 |
| 7 | Compose Redis (cache) vs Redis 8 Search (backend) | PD-8 — independent deployment |
| 8 | OD-9 (`run_id` payload) under multi-backend architecture | UQ-9 — owner confirmation; deferral recommended |
| 9 | External Redis Sentinel infrastructure location | UQ-10 — owner question; isolation mandate applies either way |

---

*End of vector-backend-compatibility-and-tuning.md*