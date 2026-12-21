# Code Memory — Retrieval Efficiency and Context Optimization Architecture

**Status:** Design proposal — documentation only. No implementation, no runtime changes.
**Date:** 2026-12-21
**Baseline:** git `main` @ `bbd3396b496153b74129cea8ae82e70632077e71` (verified 2026-12-21;
`origin/main` equals HEAD; working tree carries the prior uncommitted vector-backend slice, preserved).
**Companions:**
- [platform-evolution-plan.md](platform-evolution-plan.md)
- [platform-evolution-owner-decisions.md](platform-evolution-owner-decisions.md)
- [vector-backend-compatibility-and-tuning.md](vector-backend-compatibility-and-tuning.md)
- [incremental-indexing-plan.md](incremental-indexing-plan.md) (Revision 4.3)
- [multi-backend-vector-storage-assessment.md](multi-backend-vector-storage-assessment.md)

This document specifies a target architecture for retrieval efficiency and token optimization as a
first-class Core subsystem that works with the existing Python Core and the future Rust Core. It is a
proposal: it approves nothing, authorizes no implementation, and changes no source, test, dependency,
schema, migration, Compose file, vector-store data, project record, or Git history.

---

## Verified baseline and compatibility status

All facts below were verified against source, configuration, tests, Git, and documents on 2026-12-21.
Paths are relative to `services/code-memory/` unless stated.

### Baseline and test-count resolution

- Git: `main` @ `bbd3396`, `origin/main` identical, clean HEAD, no stashes. The working tree holds the
  prior uncommitted slice (`backends/`, `QdrantBackend` extraction, config groundwork,
  `tests/test_backends.py`, and doc edits); it is preserved and untouched here.
- **Test-count discrepancy resolved.** The prior report cited "418 collected versus 186 passed +
  262 skipped". Re-running the suite: `uv run pytest --collect-only` collects **448** tests;
  `uv run pytest -q` reports **186 passed, 262 skipped** (186 + 262 = 448). The 30-test delta is
  exactly `tests/test_backends.py` (30 collected). Therefore 418 was the **pre-addition baseline** and
  448 is the post-addition total; there is **no unresolved discrepancy**. The 262 skips are
  PostgreSQL/Qdrant integration tests gated by `tests/conftest.py:30-35` (no live services in this
  environment). Ruff and mypy are clean on the changed backend files.

### Provider-independent contract vs adapter vs execution path

Three layers must be distinguished; conflating them is the source of premature compatibility claims.

1. **Provider-independent backend contract — genuine.** `backends/base.py` defines `VectorStoreBackend`
   (an ABC) plus normalized data types (`VectorPoint`, `SearchHit`, `Filter`, `FilterCondition`,
   `BatchOp`, `BatchResult`, `Distance`) and a `BackendCapabilities` descriptor. This is a real,
   provider-neutral surface: `initialize`, `health`, `ensure_collection`, `upsert`, `delete`,
   `get_by_ids`, `existing_ids`, `batch`, `search`, `collection_info`, `close`. It is implemented and
   tested (`tests/test_backends.py`, 30 tests).
2. **Qdrant adapter that exposes its underlying client — a deliberate seam.** `backends/qdrant.py`
   implements `QdrantBackend` and exposes `QdrantBackend.client` (`backends/qdrant.py:78-81`) returning
   the raw `AsyncQdrantClient`, explicitly "for services that already depend on it". The adapter also
   offers `as_backend(client)` (`backends/qdrant.py:338-347`) to wrap an existing client. This is a
   compatibility affordance, not proof of provider independence.
3. **Application execution path — NOT yet provider-independent.** `Application.startup`
   (`application.py:49-58`) builds the backend via `create_backend(settings)` but then passes
   `client=self.vector_backend.client` into `QdrantDatabase`. `mcp_server._vector_clients()`
   (`mcp_server.py:194-199`) returns `qdrant.client`. `SemanticSearchService`
   (`retrieval/search.py:94-105`) stores that raw client and calls `query_points` directly
   (`retrieval/search.py:160-166`), bypassing `VectorStoreBackend.search`. The contract's `search` and
   `upsert` are implemented on `QdrantBackend` but are **not** on the live read/write path.

**Conclusion (binding for this document):** multi-provider compatibility is **not** claimed. Only Qdrant
is a real adapter; no second backend exists; and the application path reaches through `.client` rather
than using the contract end-to-end. A compatibility claim becomes valid only when the complete
execution path (search, write, reconcile, collection bootstrap) consumes `VectorStoreBackend` methods
instead of the raw driver client. That migration is future work, not a present fact.

### Verified current capabilities

| Capability | Status |
| --- | --- |
| Line-window chunking (80 lines, cap 200) | **Implemented** (`indexing/chunker.py:12-13,45-81`) |
| Symbol/block chunk kinds | **Schema-only**, unused (`db_models/registry.py:13`) |
| Tree-sitter / AST chunking | **Planned** (dependency declared `pyproject.toml:15`, never imported) |
| Embedding generation (Unsloth, 1024 dims) | **Implemented** (`embeddings/unsloth.py:17-111`) |
| Embedding cache | **Absent** |
| Incremental / diff-based re-index | **Absent** (full re-embed every run) |
| Worker pool / backpressure | **Absent** (`indexing_workers` dead, `config/settings.py:48`) |
| Durable job state (PG runs) | **Implemented** (`indexing/runs.py:39-224`) |
| Qdrant dense retrieval + PG hydration | **Implemented** (`retrieval/search.py:84-232`) |
| Lexical / BM25 / hybrid | **Absent** (capability data only, `backends/qdrant.py:93-95`) |
| Exact symbol / path lookup | **Absent** |
| Reranking / score normalization / thresholds | **Absent** |
| Search-result / context / summary cache | **Absent** (Redis health-only, `database/redis.py:10-37`) |
| Memory CRUD + TTL | **Implemented, not MCP-exposed** (`memory/service.py`) |
| Documentation persistence | **Implemented, not MCP-exposed, no retrieval** |
| File/module summaries | **Absent** |
| Tokenizer adapters / token budget | **Absent** |
| Context Assembly Engine | **Absent** |
| Vector-backend contract + Qdrant extraction | **Partial** (uncommitted prior slice) |

### Binding constraints preserved by this document

- Incremental-indexing **OD-1…OD-8 APPROVED**, **OD-9 DEFERRED**; Revision 4.3 authoritative.
- **§7.6 deletion rule** unchanged: delete a point only when its id is absent from the expected set
  **and** no `code_chunks` row exists **and** the payload scope matches.
- PostgreSQL authoritative for ownership, provenance, snapshot membership, and job state (OD-8,
  ADR-005); vector storage derived; ordinary search respects the active snapshot; historical snapshots
  preserved; no implicit activation of failed-sync runs; no embedding-model change without full
  re-embedding (ADR-001); no automatic provider migration or permanent dual-write.
- ADR-002 three collections (`code_chunks`, `agent_memories`, `documentation_chunks`); ADR-003 UUIDv7
  point ids; ADR-004 `canonical_key` identity; ADR-006 explicit operator-run migrations.
- MBR-01…MBR-11 remain **Proposed**; PD-1…PD-17 remain **Proposed**; new PD-18…PD-24 are **Proposed**.

---

## 1. Objectives and measurable outcomes

### 1.1 Joint optimization target

Optimize **jointly** for task success and answer correctness, retrieval relevance and context coverage,
input tokens actually delivered, retrieval and context-assembly latency, retrieval-call count, indexing
throughput and resource consumption, and memory/CPU/storage usage. Token count is never optimized at
the expense of correctness or excessive follow-up retrieval.

**Primary efficiency metric:** *task success per 1,000 input tokens*. It is a useful combined measure,
but it is reported alongside correctness and follow-up-retrieval frequency so a token saving that costs
correctness is visible rather than hidden.

### 1.2 Token-accounting metrics

Each stage of the pipeline reports its own token accounting. These are distinct and must not be
collapsed into a single number:

| Metric | Definition | Where measured |
| --- | --- | --- |
| **Indexed tokens** | Tokens in the representations written to the index per run | Indexing job (PostgreSQL run record) |
| **Retrieved candidate tokens** | Tokens in the raw candidate set before dedup/optimization | Retrieval router |
| **Deduplicated tokens** | Tokens remaining after collapsing identical/overlapping ranges | Context Assembly Engine |
| **Optimized context tokens** | Tokens in the final assembled context after budget enforcement | Context Assembly Engine |
| **Tokens actually sent to the model** | Observed model-side input tokens, **only when the integration exposes them** | Integration layer (see §1.3) |
| **Cache hits / misses** | Per-cache hit and miss counts | Each cache (§8) |

### 1.3 Observability caveat

Code Memory **cannot assume** it observes model-side token consumption. The MCP server delivers
assembled context to the caller; whether the caller (agent runtime) counts model input tokens is
integration-dependent. Therefore:

- "Tokens actually sent to the model" is reported **only when the integration exposes it**; otherwise it
  is marked `unobserved`, never guessed.
- All internal token figures are computed by a tokenizer adapter (§6) and are explicitly labelled
  **exact** or **estimated**. A character count is never presented as a token count.

### 1.4 Non-goals

- No reduction goal is stated as a fixed percentage; every target is a design target until benchmarked
  (§12). The current corpus (~1.2k chunks) is too small for scalability claims.
- No representation, cache, or optimization is enabled by default without a measured benefit.

---

## 2. Multi-representation indexing

### 2.1 Layered representation model

Each representation is a distinct, versioned artifact with its own identity and provenance. Not every
representation receives an embedding (§2.4).

| Representation | Purpose | Embedded? | Retrieval channel | Identity / provenance |
| --- | --- | --- | --- | --- |
| **Repository / project metadata** | Name, description, canonical key | No | Metadata | Existing registry rows |
| **File metadata** | Path, size, language, content hash, module | No | Metadata + exact lookup | `(repository_id, branch_id, file_path, content_hash)` |
| **Symbol index** | Functions, classes, methods, interfaces, traits, enums, declarations | Optional (signature text) | Exact symbol lookup | `(repository_id, branch_id, file_path, symbol_fingerprint)` + parser fingerprint |
| **Search-oriented text** | Normalized, keyword-rich text | **Yes** | Lexical + dense | `(representation_id, chunk_ordinal, content_hash)` + chunk-config fingerprint |
| **Original source** | Byte-exact source with line ranges | No (authoritative for expansion) | Source expansion | `(repository_id, branch_id, file_path, content_hash, start_line, end_line)` |
| **Structural relationships** | Parent symbols, imports, references, calls | No (graph edges) | Structural traversal | `(repository_id, branch_id, source_node, target_node)` + parse fingerprint |
| **Repository / subsystem / file summaries** | Short generated descriptions | Optional | Summary retrieval | `(repository_id, branch_id, scope, summary_version)` + `source_hashes` |
| **Architecture / decision docs** | ADRs, approved owner decisions | **Yes** (separate collection) | Dense + authority precedence | Existing `documentation_chunks` identity + approval status |

### 2.2 Searchable vs expansion-only

- **Searchable by default:** search-oriented text (lexical + dense) and architecture/decision documents
  (dense, with authority precedence). These are the only representations embedded by default.
- **Metadata/structural retrieval:** file metadata and symbol index are queried exactly (path, symbol,
  identifier) without embedding; structural relationships are traversed to expand context, not searched.
- **Expansion-only:** original source is the authoritative content returned during expansion; it is not
  embedded. Summaries and signatures are optional embeddings (§2.4).

### 2.3 Provenance and source authority

- Original source is authoritative. Every derived representation retains provenance linking to the
  exact `(file_path, start_line, end_line, content_hash)` it was derived from, plus the parser and
  chunk-config fingerprints (§3.4).
- Summaries carry `source_hashes` and a `summary_version`; a summary is stale when any source hash
  changes (§7).
- Snapshot membership is decided by **PostgreSQL**, never the vector store (OD-8): a representation is
  in the active snapshot iff its `(repository_id, branch_id, content_hash)` matches the branch head
  recorded in `repository_branches.head_commit_sha`.

### 2.4 Embedding policy — no redundant embeddings without measured benefit

- Default embeddings: search-oriented text and architecture/decision documents only.
- Optional embeddings (symbol signatures, summaries) are enabled **only when a benchmark (§12) shows a
  measured retrieval contribution** above a configured threshold, recorded as evidence, not assumed.
- Each embedded representation declares its **embedding profile** (model + dimensions); incompatible
  profiles are never mixed in one query. A model change triggers full re-embedding (ADR-001), never
  vector migration.
- Identical `(content_hash, embedding_profile)` pairs are embedded once and shared.

---

## 3. Adaptive and language-aware chunking

### 3.1 Parser architecture integration

- **Tree-sitter AST / symbol-aware parsing** for languages with a grammar in
  `tree-sitter-language-pack` (declared, currently unused). Produces `CHUNK_KIND="symbol"` chunks at
  declaration boundaries.
- **Dedicated Markdown parsing** preserving heading hierarchy and code blocks, so a Markdown chunk can
  carry its section path.
- **Dedicated parsers for structured formats** (JSON/YAML/TOML) only where justified by a benchmark.
- **Line-based fallback** for every unsupported format: the existing line-window chunker
  (`indexing/chunker.py:45-81`, 80 lines, cap 200, `CHUNK_KIND="file"`) is preserved unchanged and
  reported explicitly, never silent.

### 3.2 Chunking strategies (configurable, not one-size-fits-all)

Function-per-chunk is **not** assumed superior. Strategies combine:

| Strategy | When used | Embeds | Notes |
| --- | --- | --- | --- |
| **Line-window** (existing) | Default; fallback when no parser | Yes | Preserved exactly |
| **Symbol / AST-aware** | Languages with a grammar | Yes | `CHUNK_KIND="symbol"` at declaration boundaries |
| **Recursive AST split** | Blocks exceeding a token ceiling | Yes | Splits at statement/block boundaries, never mid-declaration |
| **Signature + summary (compact)** | Interface discovery; late expansion | Optional | Index a compact representation; expand source on demand |
| **Overlapping windows** | Configurable, off by default | Yes | Overlap only where a benchmark shows recall benefit |

Strategies are selectable **per language and per retrieval task** and benchmarked against each other
(§12). No strategy is universally superior.

### 3.3 Token limits and overlap

- Each strategy declares a token ceiling and an optional overlap; both are configuration, not constants.
- Overlap is enabled only where a benchmark demonstrates a recall benefit for the language/task.

### 3.4 Provenance model

Each chunk records, in addition to the existing `content_hash`:

- `parser_identity` — parser family and version that produced it.
- `grammar_version` — grammar artifact version.
- `chunk_config_fingerprint` — hash of the chunk configuration (chunk_lines, overlap, max_chunks,
  strategy).
- `source_hash` and the **exact source range** `(start_line, end_line)`.

These fingerprints let the system detect stale chunk configurations, trigger re-chunking on config
change, and keep Python and Rust Cores behaviorally identical for identical inputs (shared fingerprints,
PD-14).

### 3.5 Chunk configuration profiles

Chunk configuration is a **profile** scoped per deployment/workload/collection, not per request:

- `default` — line-window 80/200 (today's behaviour).
- `semantic` — tree-sitter symbol chunks where grammars exist; line-window fallback otherwise.
- `compact` — signatures + keyword summaries with late source expansion.

Switching profiles is an explicit migration (no dual-write), consistent with the compatibility/tuning
mode split (PD-11, PD-12). This is a **chunking** profile and is distinct from the vector-backend
**tuning** profile (§11.4); the two are not conflated.

---

## 4. Task-aware progressive retrieval

### 4.1 Staged retrieval pipeline

Stages execute in order; each stage declares preconditions and **can be skipped**, and the skip is
reported (never silent):

1. **Query classification / lightweight intent detection** — deterministic signals first; optional LLM
   fallback only when ambiguous and the budget allows.
2. **Exact metadata, symbol, path, and identifier lookup** — skipped when the query has no
   identifiers/paths.
3. **Lexical / BM25 retrieval** — skipped when lexical capability is unavailable or the intent is purely
   semantic.
4. **Dense vector retrieval** — attempted when an embedding is available.
5. **Hybrid candidate fusion** — applied when multiple channels produced candidates and a benchmark
   shows fusion helps; never mandatory.
6. **Optional reranking** — skipped when no reranker is configured or the candidate set is small;
   applied only when its expected benefit justifies its latency and token/cost overhead.
7. **Symbol, parent, dependency, test, or source expansion** — skipped when the intent does not require
   it.
8. **Context optimization and final budget enforcement** — always applied (§5, §6).

### 4.2 Task-specific retrieval policies

| Task | Policy |
| --- | --- |
| Exact symbol / file lookup | Symbol/path index → signature + selective source expansion; no dense search |
| Code explanation | Dense (+ optional lexical) → signature-first; expand source only if needed |
| Code modification | Symbol index → callers/callees → signature-first with dependency closure |
| Bug investigation | Dense + lexical → dependency tracing → test selection |
| Test discovery | Symbol index → test-file detection → test selection |
| Architecture / ADR questions | Summary index → decision documents with authority precedence |
| Repository-wide questions | Hierarchical summaries → progressive drill-down; bounded candidates |

### 4.3 No LLM call on every query

The router is **deterministic by default**. An LLM is invoked only for (a) ambiguous intent
classification when allowed, and (b) optional compression (§5.5). A query can complete entirely without
an LLM call. Deterministic retrieval is preferred wherever sufficient.

---

## 5. Context Assembly and Optimization Engine

A dedicated component turns retrieved candidates into the **smallest sufficient context**. It optimizes
for sufficiency, not arbitrary truncation.

### 5.1 Responsibilities

1. **Deduplication** — collapse identical `(content_hash, file_path, line_range)` candidates across
   representations.
2. **Ranking** — by relevance, authority, freshness, and task usefulness; value is a function of intent
   relevance, symbol centrality, and dependency closure, not position.
3. **Redundant-metadata removal** — strip repeated metadata and duplicated content.
4. **Signature/summary substitution** — replace a full implementation with its signature or summary when
   the task only needs the interface.
5. **Selective source expansion** — expand source only when the task needs implementation details.
6. **Selective parent/dependency inclusion** — include parent symbols and direct dependencies when the
   intent requires them; a dependency-closure item is kept even at lower relevance.
7. **Grouping** — group related results by file, symbol, and architectural topic.
8. **Provenance preservation** — every item carries `file_path`, `start_line`, `end_line`,
   `content_hash`, `language`, and snapshot provenance.
9. **Incomplete-coverage reporting** — when the budget prevents complete coverage, the response states
   exactly what was omitted and why; the engine never silently truncates mid-item and never silently
   omits a relevant constraint.

### 5.2 Output modes

| Mode | Contents | Use |
| --- | --- | --- |
| **Compact summaries** | Summaries + signatures | Broad understanding |
| **Signatures / declarations** | Interface only | Interface discovery |
| **Full source excerpts** | Verifiable code | Implementation and debugging |
| **Architecture / decision context** | ADRs + approved decisions | Design questions |

### 5.3 Deterministic compression first

- **Deterministic compression:** remove comments, collapse whitespace, drop boilerplate, shorten import
  blocks. Reproducible and cheap.
- **LLM compression is optional**, enabled only when a benchmark (§12) shows it reduces tokens without
  reducing task success, and only when the budget allows an extra call.

### 5.4 Response contract

The engine returns `items[]` (each with `file_path`, `start_line`, `end_line`, `content_hash`,
`language`, `representation`, `score`, `reason`), `budget` (allocated/used/remaining tokens),
`coverage` (required vs covered symbols/paths with explicit gaps), `omitted[]`, and `compression`
(deterministic or LLM). A summary is never presented as original source.

### 5.5 Authority precedence

Approved owner decisions and authoritative architecture contracts outrank semantically similar source
comments or generated summaries (§7.4, §10). The engine never lets a summary override an approved
decision.

---

## 6. Tokenizer-aware context budgets

### 6.1 Tokenizer adapters

Configurable adapters identify the consuming model/provider/tokenizer. Each adapter reports whether it
provides **exact** counting or **explicitly estimated** counting. Character count is **never** treated
as a token count; when only an estimate is available the response marks `token_counting: "estimated"`.

### 6.2 Budget model

```
max_context_budget (compatible with the target model's context window and tokenizer)
  ├─ reserved: system instructions + user input (where known)
  ├─ retrieval_context_budget      (the engine's allocation)
  ├─ response_metadata_budget
  └─ per-file limits / per-symbol limits
```

### 6.3 Budget profiles

| Profile | Retrieval budget | Use |
| --- | --- | --- |
| `minimal` | Smallest | Exact symbol lookup, quick checks |
| `compact` | Small | Single-file tasks |
| `balanced` | Medium | Default |
| `comprehensive` | Large | Multi-file implementation, architecture |
| `custom` | Operator-defined | Explicit per-deployment override |

Illustrative sizes are **not** universal defaults. Budget configuration is compatible with the target
model's context window and tokenizer where known. Profiles are scoped per
deployment/workload/collection, not per request (PD-12 model); switching is explicit, no dual-write.

### 6.4 Enforced limits

The server enforces a token budget for retrieved context, reserved space for system instructions and
user input (where known), per-file and per-symbol limits, a maximum result count, and a maximum snippet
size. Truncation and prioritization follow §5.1 (drop whole lowest-value items, report the drop). A
request exceeding the budget is answered with the best-fitting context plus an explicit
incomplete-coverage report (§5.1.9), never silently truncated.

---

## 7. Hierarchical repository knowledge

### 7.1 Hierarchy

```
repository → subsystem/module → file → symbol
```

Summaries exist at each level, each derived from the level below, and support retrieval at different
levels of detail.

### 7.2 Generation and lifecycle rules

- **Asynchronous.** Generated by background jobs, never inside a retrieval request.
- **Versioned and traceable.** Each summary carries `source_hashes`, a `summary_version`, and links to
  the exact source locations and architectural documents it derives from.
- **Invalidation.** A summary is regenerated or invalidated when any relevant source hash changes.
- **Deterministic before expensive.** Deterministic metadata summaries first (size, language, imports,
  exported symbols, test-file detection, structural outline); LLM summaries are optional and
  benchmark-gated (§5.3).
- **Candidate selection.** Not every file is summarized. Candidates are files referenced by retrieved
  results, files above a size/importance threshold, or explicit operator requests. Retrieval never
  triggers a summary synchronously.

### 7.3 Summaries are derived aids, never replacements

Summaries never replace source code, ADRs, approved owner decisions, or authoritative architecture
contracts. They are clearly marked as derived and carry a `knowledge_category` (§10) so retrieval can
separate them from authoritative facts.

### 7.4 Conflict resolution

When a summary conflicts with an approved owner decision or an authoritative contract, the approved
decision wins. Semantically similar comments or generated summaries never override an approved
decision. Conflicts are surfaced, not silently resolved.

---

## 8. Cache architecture

### 8.1 Distinct caches

| Cache | Key (identity) | Invalidation |
| --- | --- | --- |
| **Embedding cache** | `(text_hash, embedding_model, embedding_dimensions)` | Model/dimension change (ADR-001) |
| **Query-retrieval cache** | `(query_hash, scope, branch_id, snapshot_id, retrieval_profile)` | New snapshot / branch change |
| **Context-assembly cache** | `(query_hash, scope, budget_profile, snapshot_id)` | Snapshot / budget change |
| **Summary cache** | `(repository_id, branch_id, source_hashes, summary_version)` | Any source hash change |
| **Parser/chunking intermediate cache** | `(file_path, content_hash, parser_identity, grammar_version, chunk_config_fingerprint)` | Parser/grammar/config change |

### 8.2 Identity and invalidation

- Cache identity accounts for the relevant **repository snapshot, branch, parser/chunking profile,
  embedding profile, retrieval configuration, and authorization scope**.
- Invalidation is content-hash driven: a changed `content_hash` invalidates the embedding and parser
  artifacts for that file; a changed `head_commit_sha` invalidates snapshot-scoped caches.
- **No stale reuse across incompatible snapshots/branches/parsers/embedding profiles** without
  validating provenance. A cache entry is reused only when its provenance matches the current
  snapshot/branch/profile.

### 8.3 Concurrency and Redis role

- Cache reads/writes are bounded and non-blocking; a miss falls through to the authoritative path
  (PG + vector store); cache failures are non-fatal and reported.
- Redis remains a **signal/cache layer**, never the durable job-state store (PostgreSQL is durable,
  OD-8). The existing Compose Redis is not turned into a vector backend; a Redis 8 Search backend, if
  built, is an independent deployment (PD-8, conflict C-7).

---

## 9. Indexing efficiency and resource isolation

### 9.1 Content-addressed processing

- Each file is processed by `content_hash`. Unchanged files **skip** re-chunking and re-embedding when
  the source content **and all relevant processing fingerprints** (parser, grammar, chunk config,
  embedding profile) are unchanged.
- **Source identity vs chunk identity are distinct.** Source identity is `(repository_id, branch_id,
  file_path, content_hash)`; chunk identity additionally carries the chunk-config fingerprint and
  ordinal. Compatible derived results are reused safely; incompatible ones are recomputed.
- **Embedding-profile changes** remain subject to the existing full re-embedding rule (ADR-001); no
  vector migration.
- This is the indexing-side complement to the incremental-indexing plan's Stage 1; it does **not**
  authorize Stage 0/1 execution (§0, OD-7/PD-6).

### 9.2 Bounded asynchronous pipelines

- A bounded worker pool replaces the single synchronous `RepositoryIndexer.index()` call; the dead
  `indexing_workers` setting (`config/settings.py:48`) becomes live.
- **Backpressure:** queue depth is bounded; producers are throttled when the queue is full.
- **Retries, leases, cancellation:** jobs carry leases and bounded idempotent retry; cancellation is
  cooperative; durable job state lives in PostgreSQL (OD-8), with Redis as signal only.
- Recovery on startup requeues incomplete jobs; no implicit activation of failed-sync runs.

### 9.3 Separate resource budgets

Distinct budgets for **interactive search**, **background indexing**, **embedding generation**,
**summary generation**, and **maintenance/reconciliation**. Interactive search must not become
unresponsive because background indexing consumes all available CPU or memory; scheduling is
resource-aware (CPU and memory aware) and prioritizes interactive retrieval.

### 9.4 Batch scheduling

Embedding batches are scheduled at `indexing_batch_size` (default 8, `config/settings.py:47`), with
adaptive sizing only where a benchmark justifies it.

---

## 10. Knowledge and memory separation

### 10.1 Distinct retrieval domains

| Domain | Source of truth | Retrieval priority | Authority |
| --- | --- | --- | --- |
| **Source-code knowledge** | Code index + documentation | High | Authoritative source |
| **Architecture / ADR knowledge** | Approved ADRs | Highest | Contract |
| **Approved owner decisions** | Owner-decision register | Highest | Never overridden |
| **Project conventions / configuration** | Convention records | High | Scoped |
| **Episodic agent memory** | `agent_memories` | Medium | TTL/archive |
| **Operational diagnostics / historical runs** | Health + run records | Low | Excluded from ordinary retrieval |

### 10.2 Retrieval policies and authority precedence

- Approved owner decisions and authoritative contracts are retrieved with highest priority and are
  **never overridden** by semantically similar comments or generated summaries (§5.5, §7.4).
- Episodic memory uses the existing TTL/archive lifecycle (`memory/service.py:293-361`); a scheduler is
  proposed to invoke the currently unwired `sweep_expired`. Importance-based eviction remains deferred.
- Memory and documentation retrieval stay separate subsystems from code retrieval, consistent with the
  existing separation; new MCP tools expose them additively.

### 10.3 Historical audit without pollution

Historical records remain available for audit. Ordinary search filters to the active snapshot; audit
queries bypass that filter explicitly. Historical snapshots never pollute ordinary active-snapshot
retrieval.

### 10.4 Preservation of existing contracts

The ownership lattice (`global/project/repository/session`), composite FKs, RESTRICT/CASCADE policy, and
the `CHECK (repository_id IS NULL OR project_id IS NOT NULL)` invariant are preserved exactly. The
three-collection topology (ADR-002) and UUIDv7 point ids (ADR-003) are preserved.

---

## 11. Python and Rust compatibility

### 11.1 Language-neutral architecture

Retrieval, context assembly, token budgeting, provenance, and evaluation are specified as
**language-neutral contracts**. Python and Rust share:

- Contract definitions (identity, scope, snapshot, capability declarations, query grammar).
- JSON Schema / OpenAPI / Protobuf definitions where appropriate.
- **Cross-language fixtures** and expected retrieval / context-assembly outputs.
- Conformance tests and benchmark datasets.

Internal implementations need not be identical: mature native alternatives may provide better
performance or maintainability, provided they satisfy the shared contracts and conformance fixtures
(PD-14).

### 11.2 No TypeScript runtime in either Core

Consistent with PD-15: shared artifacts are **data** (schemas, grammar, query definitions, conformance
fixtures), not a Node process. TypeScript may be used for the Dashboard/frontend or shared schemas and
SDKs, but **no mandatory Node.js runtime** is introduced into either Core.

### 11.3 Shared fingerprints for parity

Parser fingerprints, grammar versions, and chunk-config fingerprints (§3.4) are shared data, so Python
and Rust produce identical chunk identities for identical inputs. No Rust service directory is created
until PD-1 is approved for implementation.

### 11.4 Retrieval profiles vs vector-backend tuning profiles

These are **different concerns** and must not be conflated:

- **Retrieval/chunking/budget profiles** (§3.5, §6.3) govern how candidates are produced and assembled.
- **Vector-backend tuning profiles** (PD-12, `vector-backend-compatibility-and-tuning.md`) govern
  provider-specific ANN parameters, quantization, and distance settings.

A deployment selects one of each independently; neither substitutes for the other.

### 11.5 Compatibility status (honest)

The provider-independent contract exists and is tested, but the **application execution path is not yet
provider-independent** (§0): it reaches through `QdrantBackend.client` rather than using
`VectorStoreBackend` end-to-end, and only Qdrant is a real adapter. Multi-provider compatibility is
therefore **not claimed**; migrating the execution path onto the contract is future work behind the
compatibility decisions (PD-10…PD-13, MBR register).

---

## 12. Evaluation and benchmark methodology

### 12.1 Reproducible evaluation suite

Task fixtures cover exact symbol lookup, architecture questions, bug diagnosis, dependency tracing,
interface modification, multi-file changes, repository-wide questions, and historical decision
retrieval. The **same representative fixtures** are used across Python and future Rust implementations
(PD-14, PD-16).

### 12.2 Metrics

| Metric | Purpose |
| --- | --- |
| Recall@K | Retrieval completeness |
| MRR, NDCG | Ranking quality |
| Context precision | Fraction of returned context that is relevant |
| Context coverage | Fraction of required symbols/paths present |
| Duplicate/overlap ratio | Redundancy in candidates |
| Input tokens per task | Token efficiency (with §1.2 accounting) |
| End-to-end latency | User-perceived speed |
| Retrieval latency | Interactive speed |
| Indexing throughput | Background speed |
| Cache hit rate | Repeated-work reduction |
| Follow-up retrieval frequency | Agent efficiency |
| Task success | Correctness |
| **Task success per 1,000 input tokens** | **Combined efficiency (primary)** |

### 12.3 Strategy comparison and ablation

Compare **line-based, AST-aware, symbol-aware, hierarchical, and hybrid** retrieval strategies across
representative repository sizes and task types. Include a **baseline** and an **ablation strategy** so
each optimization's actual benefit and cost can be measured. No assumption that AST chunking, vector
retrieval, reranking, or compression is universally superior.

### 12.4 No unmeasured claims

Every number that is not a measurement is marked as a **design target**, not a result. Expensive stages
(reranking, LLM compression, optional embeddings) are enabled by default **only after** a benchmark
shows measured benefit (§2.4, §5.3).

---

## 13. Implementation roadmap

Dependency-aware and staged. **Architecture approval is separate from implementation authorization:**
no phase is authorized by this document; a phase begins only when its owner decisions are approved and
the owner sets the Implementation authorization field.

| Phase | Contents | Prerequisites | Deliverables | Measurable acceptance criteria | Risks | Owner approval required |
| --- | --- | --- | --- | --- | --- | --- |
| **R1** Token accounting + baseline retrieval evaluation | Instrument §1.2 token metrics; build baseline benchmark suite | Nothing (observability only) | Token-accounting telemetry; baseline Recall@K/MRR/NDCG and latency numbers | Baseline metrics reproducible across two runs | Under-instrumented metrics mislead later phases | No (measurement only) |
| **R2** Task-aware hybrid retrieval | Intent classifier; lexical + dense fusion; reported stage skips | R1 baselines | Retrieval router; hybrid path behind capability declarations | Fusion beats dense-only on ≥1 benchmark task; skips reported, not silent | Deterministic classification accuracy (UQ-R6) | **PD-23** |
| **R3** Context deduplication + assembly | Context Assembly Engine; dedup/overlap removal; output modes | R2 candidates | Assembly engine; response contract (§5.4) | Duplicate/overlap ratio reduced; coverage reported | Over-aggressive dedup drops a needed dependency | **PD-19** |
| **R4** Tokenizer-aware budgeting | Tokenizer adapters; budget profiles; enforced limits | R3 assembled context | Budget enforcement; exact/estimated labelling | Budgets respected; char≠token rule enforced | Tokenizer availability per model (UQ-R1) | **PD-19, PD-20** |
| **R5** Symbol index + selective source expansion | Symbol index; signature-first retrieval; late expansion | R2/R3; tree-sitter adoption | Symbol index; expansion path | Exact-symbol task success improves; index size bounded | Parser coverage gaps (fallback to line-window) | **PD-5, PD-18** |
| **R6** Hierarchical repository/module summaries | Async summary jobs; deterministic-first; invalidation | R5 symbols; durable jobs (§9) | Summary store + retrieval | Repository-wide task success improves; stale summaries invalidated | Summarizing every file (cost); candidate policy (UQ-R4) | **PD-22** |
| **R7** Content-addressed processing + caches | Skip-if-unchanged; embedding/parser/context caches | R1–R6; incremental Stage 1 (OD-7/PD-6) | Cache layer; content-addressed indexing | Cache hit rate measured; re-embed avoided for unchanged files | Stale reuse across snapshots (§8.2) | **PD-21, PD-6** |
| **R8** Resource-aware scheduling + isolation | Worker pool; backpressure; separate budgets | R7 durable jobs | Live `indexing_workers`; isolated budgets | Interactive latency stable under background load | CPU/memory contention (UQ on budgets) | **PD-6** (plus plan §5.4.1) |
| **R9** Python/Rust conformance + comparative benchmarks | Shared contracts, fixtures, conformance tests | R1–R8; PD-1 approved | Conformance suite; cross-language fixtures | Python and Rust produce identical chunk identities; conformance passes | Rust maturity; promotion criteria (PD-16) | **PD-1, PD-14, PD-16** |
| **R10** Optional advanced reranking/compression | Reranker; LLM compression | Measured benefit from R1–R9 | Optional stages behind capability + benchmark gates | Enabled only when measured benefit exceeds cost | Cost/latency overhead without benefit | **PD-19, PD-20** (gated by §12.4) |

Phase ordering is dependency-aware: R1 first (measurement before optimization), R10 last (expensive
stages only after measured benefit). This roadmap **does not authorize implementation**.

---

## 14. Owner decisions requiring approval

Recorded in [platform-evolution-owner-decisions.md](platform-evolution-owner-decisions.md) as
**PD-18…PD-24**, all **Proposed**, none approved by this document:

- **PD-18 — Multi-representation indexing adoption.** Which representations receive embeddings by
  default; the no-redundant-embeddings policy; embedding-profile binding.
- **PD-19 — Context Assembly Engine adoption.** Server-enforced token budgets; budget profiles;
  explicit incomplete-coverage reporting as the response contract.
- **PD-20 — Tokenizer adapter policy.** Exact vs estimated counting; provider tokenizer sources; the
  rule that character count is never a token count.
- **PD-21 — Cache architecture adoption.** Which caches ship first; Redis promotion from health-only to
  a cache/signal layer; snapshot/branch/parser-version keying.
- **PD-22 — Hierarchical summaries policy.** Deterministic-first summaries; LLM summaries optional and
  benchmark-gated; candidate selection policy.
- **PD-23 — Task-aware retrieval router.** Intent classification without a mandatory LLM call;
  progressive stage skip rules; reported (not silent) skips.
- **PD-24 — Memory separation taxonomy.** Splitting `agent_memories` categories into source-knowledge /
  decisions / conventions / episodic / diagnostics; retrieval priority; a scheduler for `sweep_expired`.

Existing decisions referenced and preserved: PD-1…PD-17 (Proposed), OD-1…OD-8 (APPROVED), OD-9
(DEFERRED), MBR-01…MBR-11 (Proposed), ADR-001…ADR-006.

---

## 15. Unresolved questions

Recorded for resolution; not resolved by this document:

- **UQ-R1** — Which tokenizer adapters are available for the consuming models, and do any provide exact
  counting? (Gates PD-20, R4.)
- **UQ-R2** — Does any benchmark show LLM compression reduces tokens without reducing task success?
  (Gates §5.3, R10.)
- **UQ-R3** — Do optional symbol-signature embeddings improve retrieval enough to justify their cost?
  (Gates §2.4.)
- **UQ-R4** — What is the correct candidate-selection policy for summaries to avoid summarizing every
  file? (Gates §7.2, R6.)
- **UQ-R5** — Should the context engine's coverage validation be a hard gate or a reported warning?
  (Gates §5.1.9.)
- **UQ-R6** — Does deterministic intent classification achieve acceptable accuracy before an LLM
  fallback is needed? (Gates §4.3, R2.)
- **UQ-R7** — When will the application execution path migrate from `backend.client` onto
  `VectorStoreBackend` end-to-end, enabling a real multi-provider compatibility claim? (Gates §0, §11.5.)

---

## 16. Boundaries honored by this document

- No source code changes.
- No tests or dependency changes.
- No database/schema/migration changes.
- No Compose or infrastructure changes.
- No vector-store operations, indexing, reconciliation, or project-record changes.
- No re-embedding.
- No Kilo configuration changes.
- No changes to unrelated documents.
- No owner decisions recorded as approved.
- No commits, amendments, pushes, force-pushes, or history rewriting.
- All pre-existing tracked and untracked work preserved (see report).

---

*End of retrieval-efficiency-and-context-optimization.md*