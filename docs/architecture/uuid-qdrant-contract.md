# UUID and Qdrant Synchronization Contract (CM-02-M1)

PostgreSQL is the authoritative store. Qdrant is a derived vector index. This contract
defines how the two stay consistent using stable UUIDs, shared collections, and
payload-based isolation.

## 1. Identity: one UUID per logical vector record

- Every embeddable PostgreSQL row (`code_chunks`, `agent_memories`,
  `documentation_chunks`) has an application-generated **UUIDv7** primary key
  (`uuid.uuid7()`, Python 3.14 stdlib). UUIDv7 is time-ordered, which keeps B-tree
  inserts efficient and gives rough chronological ordering for free.
- That same UUID, rendered as its canonical string form, **is** the Qdrant point id in
  the corresponding shared collection. No hashing, no mapping table, no secondary ids.
- Consequences:
  - Upsert by point id is idempotent: re-embedding a row overwrites its point.
  - Deletion in PostgreSQL can always be mirrored by `delete by id` in Qdrant.
  - Drift detection is a set comparison of UUIDs (PostgreSQL rows vs Qdrant points).
- UUIDs are never reused, never derived from content (content changes would break the
  linkage), and never regenerated on update.

## 2. Collections: shared, one per vector kind

Three shared Qdrant collections (already wired in config — `settings.py` and
`compose.yaml`):

| Collection | Source table | Vector payload scope fields |
| --- | --- | --- |
| `code_chunks` | `code_chunks` | `repository_id`, `branch_id`, `commit_sha` (+ `project_id` resolved at write time) |
| `agent_memories` | `agent_memories` | `scope`, `project_id?`, `repository_id?` |
| `documentation_chunks` | `documentation_chunks` | scope inherited via `source_id` (denormalized into payload at write time) |

- **No per-project collections.** Isolation comes from payload filters (see
  [ownership-and-isolation.md](ownership-and-isolation.md) Layer 2), not collection
  partitioning. Rationale: ADR-002; per-project collections would multiply collection
  count with projects and complicate global-scope search.
- All vectors are 1024-dimensional, matching `REQUIRED_EMBEDDING_DIMENSIONS` and the
  Unsloth embedding model in config. Collection creation (M2) fixes distance metric
  (proposed: Cosine) and vector size 1024; the metric must match across all three
  collections and be recorded in the collection init code.
- Payload fields that scope a query (`project_id`, `repository_id`, `scope`,
  `commit_sha`) must be indexed as payload keys in Qdrant at collection creation.

## 3. Write path: PostgreSQL first, then Qdrant

Order of operations for any create/update of an embeddable record:

1. Write/commit the PostgreSQL row (authoritative). `content_hash` = SHA-256 of content.
2. Compute the embedding for the current content.
3. Upsert the Qdrant point: point id = row UUID; payload includes
   `{id, scope fields..., content_hash, embedding_model, embedding_dimensions}`.
4. On Qdrant failure after a successful PostgreSQL commit, the record stays
   PostgreSQL-authoritative and is marked for reconciliation (see §5). The service does
   **not** roll back PostgreSQL and does **not** retry inline beyond the existing
   bounded-retry conventions of the codebase.

Delete path: delete the PostgreSQL row (or mark for TTL sweep, if OQ-2 chooses soft
delete), then delete the Qdrant point by id. Point deletion failure is non-fatal for the
PostgreSQL transaction — the row stays deleted — but it is not silent: the point id is
recorded as a pending delete with a `delete_failed` failure and surfaced through the
service diagnostics. `retry_failed` re-issues those deletes so the mirror converges
without waiting for the periodic job (§5). Reads ignore the lingering point because the
PostgreSQL lookup misses.

## 4. Read path: filter by scope, resolve through PostgreSQL

- Semantic search runs against Qdrant with mandatory scope payload filters; results are
  UUIDs (+ scores). The service then loads authoritative rows from PostgreSQL by those
  UUIDs and applies any freshness check (e.g., `commit_sha` still current for the
  branch head, or the row still exists).
- UUIDs present in Qdrant but absent (or stale) in PostgreSQL are **not returned**;
  they are queued for reconciliation cleanup. This makes PostgreSQL the tie-breaker for
  every read.
- Retrieval never falls back to another project's scope (see
  [ownership-and-isolation.md](ownership-and-isolation.md)).

## 5. Reconciliation

A periodic job (frequency proposed in M2; mechanism TBD — open question OQ-6) that:

1. **Orphan cleanup**: Qdrant points whose UUID has no matching PostgreSQL row (or whose
   `content_hash` no longer matches) are deleted.
2. **Missing-point backfill**: PostgreSQL embeddable rows with no Qdrant point (write
   path step 3 failed, or points lost) are re-embedded and upserted, batched and
   rate-limited against the embedding server.
3. **Model change**: when `embedding_model`/dimensions change, vectors are regenerated
   wholesale for affected collections (vectors are derived state; there is no vector
   migration path — see ADR-001).
4. Reconciliation is idempotent and safe to interrupt; it logs counts, never secrets.

## 6. Invariants (must hold after any sequence of operations)

1. Every Qdrant point UUID exists in exactly one source table, and its payload scope
   fields match the PostgreSQL row's scope columns.
2. No Qdrant point survives longer than its PostgreSQL row (barring reconciliation
   lag, which is bounded and monitored).
3. Every embeddable PostgreSQL row has a Qdrant point unless it was created after the
   last reconciliation and the write path is in flight.
4. `content_hash` in payload equals the PostgreSQL row's `content_hash`; mismatch
   means the point is stale and must be refreshed, never served.
5. Point ids are valid UUID strings; Qdrant never receives integer or content-derived ids.

## 7. Failure-mode summary

| Failure | Behavior |
| --- | --- |
| PostgreSQL write fails | Nothing else happens; no Qdrant point is created. |
| Embedding call fails | Row committed, point missing → backfilled by reconciliation; search returns stale-empty for that record only. |
| Qdrant upsert fails | Same as above. |
| Qdrant delete fails | Point lingers → recorded as a pending `delete_failed` failure and retried by `retry_failed`; reconciliation is the backstop. Reads ignore it (PostgreSQL lookup miss). |
| Service crash mid-write-path | Crash-consistent: PostgreSQL is committed or not; reconciliation repairs the rest on restart. |
| Duplicate/concurrent indexing runs | Prevented by the partial unique index on active runs (data-model.md §4). |