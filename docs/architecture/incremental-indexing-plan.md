# Code Memory — Incremental Indexing & Snapshot Consistency Implementation Plan

**Status:** Design / planning only. No implementation, migration, indexing, reconciliation,
or database mutation is performed by this document.

**Revision:** 4.3 (supersedes Revision 4.2). This is the single canonical plan; it is revised in
place rather than replaced by a competing document.

| Revision | Date | Summary |
| --- | --- | --- |
| 1 | 2026-12-20 | Initial 10-section plan; proposed incremental indexing before snapshot membership; simple `active_run_id` FK; activation gating left implicit. |
| 2 | 2026-12-20 | Corrected stage dependency (membership before incremental); explicit activation-eligibility contract; database-enforced branch-consistency composite FK; Online Chess adoption procedure; owner decisions OD-1…OD-7 recorded as **proposed, pending approval**. |
| 3 | 2026-12-20 | **Critical reconciliation fix:** split reconciliation into two explicit scopes — candidate-snapshot reconciliation (Scope A) and active-snapshot reconciliation (Scope B) — so a failed-sync candidate can be repaired before activation without contradicting the activation contract. Corrected Stage 0 vs Stage 1 capability boundary (Stage 0 = sync-only activation, no durable reconciliation; Stage 1 = durable sync state + candidate/active reconciliation + failed-sync activation). Clarified `head_commit_sha` (observed head) vs `active_run_id` (served snapshot). Verified the Stage 0 composite FK against the real `0001_baseline` schema and the prefix-of-unique-index rule. Scoped orphan handling so historical and cross-repo/branch points are preserved. Added the eight acceptance tests and the Stage 0/1 capability separation. |
| 4 | 2026-12-20 | **Qdrant snapshot identity fix:** verified the live payload carries **no `run_id`/`snapshot_id`** (§7.2), so payload filters are scope-level, not run-level. Replaced Revision 3's payload-based isolation claim with **PG-authoritative ownership resolution** before any deletion (§7.3–§7.6): a point is deleted only when it has no PG row and its payload scope matches the reconciled scope. Added historical-point deletion rules (§7.6), alternatives A/B/C with recommendation C (conservative reconciliation now; optional `run_id` payload as a gated forward enhancement, never a membership rule), the Stage 3 shared-chunk compatibility analysis (§7.12: chunk identity vs producing-run provenance vs snapshot membership vs active selection), owner decisions OD-8/OD-9, and acceptance tests 9–12. No PG schema change required. |
| 4.1 | 2026-12-20 | **Contract clarification:** Stage 0 activation requires a **read-only candidate verification pass** (§3.10) — verify expected point identity and payload scope, identify unexpected points within the candidate's payload scope, resolve unexpected ids against PG, preserve every PG-backed point (including historical same-scope points), never delete in Stage 0, and reject activation while verification is incomplete or inconsistencies remain unresolved. Stage 1 remains the durable verify-and-repair workflow. The §7.6 three-condition deletion rule is unchanged; no owner-decision status changed. |
| 4.2 | 2026-12-20 | **Owner decisions recorded:** **OD-8 APPROVED** — PostgreSQL is authoritative for chunk ownership and snapshot membership; a Qdrant point is never deleted merely because it is absent from the active or candidate snapshot being reconciled; PG-backed points (historical and shared) are preserved; the §7.6 three-condition deletion rule remains binding. **OD-9 DEFERRED** — no optional `run_id` payload field at this stage; payload identity is not a snapshot-membership mechanism; reconsider only on a demonstrated filtering, operational, or performance requirement, and any future enhancement must remain compatible with shared chunks and PG-authoritative membership. No technical contract changes; OD-1–OD-7 remain pending. |
| 4.3 | 2026-12-20 | **Final owner decisions recorded:** **OD-1–OD-8 APPROVED** (owner, 2026-12-20) and **OD-9 DEFERRED** (unchanged from rev 4.2). Binding interpretations clarified without changing technical contracts: OD-1 — activation requires a completed Stage 1 candidate reconciliation and all verification requirements; the original run status is never rewritten. OD-2 — the Online Chess audit is verification-only (no re-indexing, no record mutation, no status rewrite, no Stage 1 assumptions); adoption is conditional on satisfying the documented contract. No additional owner authorization is inferred; OD-9's deferred enhancement is not required. |

---

## 1. Scope, safety, and binding constraints

This is a documentation and design task. The following are honored and must remain honored
by any future implementation:

- Work exclusively in `/data/code-memory`.
- No changes to application source, tests, dependencies, migrations, database records,
  Qdrant collections, Redis data, Docker volumes, or runtime configuration **in this task**.
- No indexing, reconciliation, or migration **operations** are run here.
- Kilo settings/configuration are not modified.
- Existing work is not reset, force-pushed, or discarded.
- Documentation changes made by this task are committed and pushed to `origin/main`;
  local HEAD is verified equal to `origin/main` with a clean tree before finishing.
- No secrets, local environment files, or credentials are committed.

Design prohibitions carried into this revision (from the original task and the design review):

- **No lexical Git SHA comparison** to determine commit recency — use Git ancestry
  (`git merge-base --is-ancestor`).
- **No search deduplication by comparing Git SHA strings** — dedup is a consequence of
  selecting one active snapshot, not a SHA comparison.
- **No claim that a PostgreSQL transaction can atomically include Qdrant operations.**
  Consistency is eventual, with idempotent replay plus reconciliation (ADR-001).
- **No silent conversion of a failed run into a succeeded run** after reconciliation.
- **No distributed-system abstractions** without a demonstrated need; keep the design
  appropriate for a development-stage service.
- **No content-derived chunk IDs.** Chunk identity stays a UUIDv7 (ADR-003).

---

## 2. Current architecture and exact limitations

Grounded in the current repository (read-only inspection):

**Write path** (`services/code-memory/src/code_memory/indexing/repository_indexer.py`):

- `index()` (L168–233) creates a **new run per invocation** — no reuse, no dedup against a
  prior snapshot.
- `_index_checkout` (L235–322) walks the **entire checkout** via `discover_files` (L242).
  No `git diff`, no ancestry check, no deleted-file handling.
- `_flush` (L324–365): PostgreSQL commit first, then Qdrant upsert; sync failures do **not**
  roll back PG (uuid-qdrant-contract.md §3).
- `_resolve_branch` (L367–393) advances `head_commit_sha` **before** the run is created.
- Run ends `succeeded` only with zero failures and no truncation (L195–212), else terminal
  `failed` (L429–438).

**Chunk storage** (`indexing/chunks.py`): `insert_chunks` (L69–120) mints a fresh `uuid7` per
row, derives provenance from the run, and enforces uniqueness only per-run ordinal
(`uq_code_chunks_run_ordinal`). **No cross-run dedup** by `file_path`/`content_hash`.
`content_hash` is computed (L187) but never used for reuse.

**Sync** (`sync/writepath.py`): upsert by chunk UUID; `retry_failed` (L183–208) keeps failed
records **in memory only** (`_failed_records`, L76) → lost across processes/restarts.
`delete_records` exists (L155–181) but the indexer never calls it. `mcp_server.py` builds a
**fresh `QdrantSyncService` per call**, so even in-process retry state is discarded.

**Reconciliation** (`sync/reconcile.py`, `QdrantReconciler` L33): idempotent and
interruptible, but **unwired in production** (only tests and `sync/__init__` exports). Its
`source` callable returns `VectorRecord`s and it deletes points whose PG row is gone or whose
`content_hash` mismatches (L90–95) and backfills missing ones (L67–74). **The scope is entirely
whatever the `source` callable returns** — the reconciler itself does not know about
"active snapshot" vs "candidate snapshot". A repo-scoped source is required so other
repositories' points are not treated as orphans.

**Retrieval** (`retrieval/search.py`): Qdrant filters by project/repo/branch (L143–158); PG
re-checks scope (L189–193) but **not commit/run/snapshot**. Hits carry `commit_sha` (L223).
After a re-index, **both snapshots mix under the same `branch_id`**, producing duplicate hits
for unchanged files; deleted files' chunks still match.

**Embedding** (`embeddings/unsloth.py`): `DEFAULT_REQUEST_TIMEOUT_SECONDS = 300.0` vs an
observed ~354 s batch → whole batch fails → run `failed`. The prior online-chess run
`01a28f2c-…` failed with 8 sync failures yet owns all 617 chunks.

**Exact limitations to fix:**

1. No "current snapshot" concept — search cannot distinguish active from historical.
2. Full re-scan every run; no incremental diff.
3. No deletion handling (deleted files keep matching).
4. No cross-run dedup; unchanged content is re-embedded and re-stored every run.
5. PG↔Qdrant is not atomic; partial sync leaves drift with no durable recovery state.
6. Execution success is conflated with vector-sync success; `failed` runs still hold
   authoritative chunks.
7. One oversized embedding batch can fail the entire run.
8. **Reconciliation scope is ambiguous (Revision 3 correction).** Revision 2 used "PG chunks
   of the **active** snapshot" as the reconciliation source of truth. That contradicts the
   activation contract: a candidate run that failed vector sync is **not yet active**, so
    reconciling "the active snapshot" never repairs the candidate's vectors, and the candidate
    can never satisfy the activation precondition. Revision 3 splits reconciliation into two
    explicit scopes (§7) to resolve this.
9. **Qdrant payload carries no run or snapshot identity (Revision 4 finding).** Points from two
   runs over the same `(repository, branch, commit)` are indistinguishable by payload alone, and
   the current `_is_orphan` rule deletes any point absent from the source regardless of PG
   backing. Revision 4 adds PG-authoritative ownership resolution and the three-condition
   deletion rule (§7.2–§7.6).

---

## 3. Snapshot lifecycle and activation contract

### 3.1 Definition

A **snapshot** is the complete, authoritative chunk set for one `(repository, branch, commit)`.
It is produced by exactly one indexing run and is identified by that run. Snapshot **content**
is the set of `code_chunks` rows belonging to the snapshot's membership (see §4). A snapshot
is bound to one commit and one branch through the existing provenance chain
(`code_chunks.(repository_id, branch_id, run_id, commit_sha)` composite FK to `indexing_runs`,
`fk_code_chunks_run_provenance`).

### 3.2 `head_commit_sha` vs `active_run_id` (Revision 3 clarification)

Two distinct pointers exist on a branch and must not be conflated:

| Pointer | Meaning | Updated by |
| --- | --- | --- |
| `repository_branches.head_commit_sha` | The **latest observed commit** during any indexing attempt. Advanced by `_resolve_branch` (L367–393) **before** the run is created. May be ahead of the served snapshot. | Every `index()` invocation, regardless of outcome. |
| `repository_branches.active_run_id` (Stage 0) | The **snapshot served by retrieval** — the run whose chunks are returned by `code_search`. | Only by an explicit, idempotent, transactional **activation** operation (§3.4). |

Rules:

- **Advancing `head_commit_sha` does NOT auto-change the active snapshot.** Observing a newer
  HEAD (or a failed/cancelled run) updates `head_commit_sha` but leaves `active_run_id`
  pointing at the previous active run (or `NULL` if none has been activated).
- On a **failed / cancelled / incomplete** run, `head_commit_sha` may already reflect the newer
  commit while `active_run_id` still serves the older snapshot. This is expected and
  acceptable; a future successful run (or Stage 4 incremental) brings the served snapshot
  current.
- Retrieval reads `active_run_id`, never `head_commit_sha`, to decide which snapshot to serve.

This explains the Online Chess state: the branch row's `head_commit_sha` may reflect the
current HEAD (`3760c5a5…`) while the active snapshot is the last complete index (`b9027c57…`).

### 3.3 Independent observable states

Activation must not overload a single status column. Four concerns are tracked independently:

| Concern | Carrier | Notes |
| --- | --- | --- |
| **Execution** | `indexing_runs.status` (`pending/running/succeeded/failed/cancelled`) | Unchanged. Terminal states: `succeeded`, `failed`, `cancelled`. |
| **Vector sync** | New durable per-run sync fields (Stage 1, §5) | Independent of execution status. |
| **Reconciliation** | Separate operation/record (Stage 1, §7) | Never a run status. |
| **Activation** | Branch pointer `repository_branches.active_run_id` (Stage 0, §5) | Explicit, idempotent, PG-only. |

### 3.4 Activation eligibility contract

A candidate run may be activated for its branch **only when all** of the following hold:

1. **Terminal execution.** `indexing_runs.status` is terminal (`succeeded` or `failed`).
   `pending`/`running` are ineligible; `cancelled` is treated as incomplete and ineligible
   by default.
2. **Complete repository scan.** `files_indexed == files_total` and the run reports no
   truncation. A truncated run is ineligible until re-run to completion.
3. **No incomplete file processing.** No per-file errors other than vector-sync failures;
   every discovered file produced its expected chunks.
4. **All expected PostgreSQL chunk records persisted.** The count of `code_chunks` for the run
   equals the expected `chunks_total`, with no duplicate ordinals and no missing chunks for
   any discovered file.
5. **All expected Qdrant vectors verified**, per the stage-capability rules in §8:
   - **Stage 0:** successful synchronization only (zero outstanding sync failures) **plus**
     verified point identity and scope, established by the **read-only verification pass** of
     §3.10. No reconciliation is available in Stage 0, so a failed-sync run is **not**
     activatable here.
   - **Stage 1:** successful synchronization **or** a completed **candidate-snapshot
     reconciliation** (Scope A, §7) that verified parity, identity, and scope for the
     candidate.
6. **Branch consistency confirmed.** The candidate run's `(repository_id, branch_id)` matches
   the branch being activated (database-enforced by the composite FK in §5, plus an explicit
   application check before the pointer update).

### 3.5 Count equality is not sufficient

Matching PostgreSQL and Qdrant counts is **necessary but not sufficient**. Activation also
requires **identity and scope** checks:

- **Point identity:** every Qdrant point id equals its chunk's UUID (ADR-003).
- **Scope agreement:** each point's payload `project_id`, `repository_id`, `branch_id`, and
  `commit_sha` match the chunk's and the run's values.
- **No orphans within scope:** no Qdrant points exist **in the candidate's (or active) scope**
  that are absent from PG. Points outside the scope are preserved (§7.5–§7.6).
- **No missing points:** no PG chunk in the snapshot lacks its Qdrant point.

A run whose counts match but whose identities or scopes disagree is **not** activatable.

### 3.6 Failed execution never silently becomes succeeded

Reconciliation may repair vector drift **after** a run has already reached terminal `failed`.
The run's `status` stays `failed`. Repair is recorded in the **vector-sync** and
**reconciliation** states (§3.3), never by rewriting `status`.

### 3.7 Explicit activation of an eligible failed-sync run (Stage 1 only)

A run that failed **only** vector synchronization, but whose chunks are complete and whose
vectors are verified by a completed **candidate-snapshot reconciliation** (Scope A), satisfies
§3.4 and may be **explicitly activated** — but only in **Stage 1**, because Stage 0 has no
reconciliation to verify the candidate's vectors:

- The activation operation sets `repository_branches.active_run_id` to that run (PG-only,
  idempotent, transactional).
- `indexing_runs.status` remains `failed`; it is **not** changed to `succeeded`.
- Activation is observable separately (e.g., an `activated_at` timestamp on the run or a
  dedicated activation record), so an activated-but-failed execution is distinguishable from
  a cleanly succeeded one.

### 3.8 Incomplete runs and historical retention

- Runs in `pending`/`running` are not eligible and do not displace the active snapshot.
- Terminal `failed`/`cancelled` runs are not auto-activated; their chunks remain queryable as
  history and may be promoted only by the explicit operation in §3.7.
- **All runs and their chunks are retained** (existing `ON DELETE RESTRICT` policy; OQ-2).
  Superseded snapshots stay queryable but are excluded from ordinary search (§6). No
  destructive cleanup by default (OD-3).

### 3.9 Safe retry of failed attempts

A terminal run cannot transition (`indexing/runs.py` `_ALLOWED_TRANSITIONS`, L30–36). Retry
means **creating a new run** that supersedes the failed one upon activation. Until the new run
activates, the previous active snapshot (or none) keeps serving. The failed run's chunks are
never mutated into `succeeded`.

### 3.10 Stage 0 read-only candidate verification (not reconciliation)

Stage 0 has **no durable reconciliation, no failed-sync recovery, and no destructive Qdrant
cleanup**. Activation eligibility (§3.4–§3.5) still requires the identity, payload-scope, and
unexpected-point checks. Stage 0 therefore performs a **read-only verification pass** before
activation:

1. **Verify expected points:** every expected candidate chunk has a Qdrant point with the
   correct point id (the chunk's UUIDv7) and payload scope (`project_id`, `repository_id`,
   `branch_id`, `commit_sha`).
2. **Identify unexpected points** within the candidate's payload scope — point ids absent from
   the candidate's expected set.
3. **Resolve unexpected ids against PostgreSQL** (one batched lookup by chunk id, per the
   resolution step of §7.4/§7.5).
4. **Preserve every point backed by a PG `code_chunks` row**, including historical points from
   another run over the same repository, branch, and commit (§7.6 rule 2).
5. **Points with no PG row** are unexpected: Stage 0 **reports** them and does **not delete**
   them. They are unresolved inconsistencies that block activation under rule 6 unless handled
   explicitly (e.g., by a later Stage 1 reconciliation or an explicit operator decision).
6. **Reject activation** when verification is incomplete or unresolved inconsistencies remain
   (missing points, mismatched payloads, or unresolved unexpected points).
7. **No side effects:** Stage 0 does not persist a reconciliation operation, does not repair
   vectors, does not delete points, and does not enable failed-sync recovery.

The distinction is binding:

| | Stage 0 verification | Stage 1 reconciliation |
| --- | --- | --- |
| Nature | Read-only evidence gathering | Durable verify-and-repair workflow |
| Purpose | Gates activation | Repairs drift |
| Backfill | No — missing points block activation | Yes — safe backfill (§7.4–§7.5) |
| Deletion | Never | Only under the §7.6 three-condition rule (unchanged) |
| Failed-sync recovery | No | Yes — explicit activation after Scope A (§3.7) |
| Persisted record | None | Reconciliation record/summary independent of run status (§7.7) |

The §7.6 three-condition deletion rule remains binding for Stage 1 and is neither weakened nor
broadened by this clarification.

---

## 4. Incremental indexing design (corrected dependency)

### 4.1 Why snapshot membership must precede true incremental indexing

A new run containing **only changed files** cannot represent a complete snapshot if retrieval
filters by `run_id`: unchanged files would be absent from the new run and therefore disappear
from search. True incremental indexing therefore requires **snapshot membership** — a stable
set of chunks that a snapshot references, decoupled from which run last produced each chunk.
Membership is introduced in **Stage 3**, before incremental diffing in **Stage 4**.

### 4.2 Chunk sharing and identity rules

- **Unchanged chunks are shared across snapshots.** A snapshot references chunk rows by a
  membership join (`snapshot_chunks`), not by re-inserting them. The chunk row keeps its
  original UUIDv7 id and its original producing-run provenance; multiple snapshots reference
  the same row. No new row, no re-embed, no new Qdrant point for unchanged content.
- **Modified files receive new chunk identities.** A modified file produces **new** `code_chunks`
  rows with fresh `uuid7` ids and the **new run's** provenance. The old chunk row is retained
  as history but is no longer in the new snapshot's membership.
- **Deleted files disappear from active membership while historical records remain.** The new
  snapshot simply does not reference the deleted file's chunks. Their PG rows and Qdrant points
  are retained (OD-3) but excluded from ordinary search because membership filtering drops
  them. Optional mirror-delete of the Qdrant points is a cleanup, not a correctness requirement.
- **Renamed files are represented as delete(old path) + add(new path).** `git diff --name-status`
  `R` entries are handled by dropping the old path's chunks from membership and inserting new
  chunks for the new path. Content identity is per-row UUIDv7, so a rename is not a chunk-id
  reuse.
- **UUIDv7 identity is preserved; no content-derived ids.** Chunk ids stay `uuid.uuid7()`
  (ADR-003). `content_hash` (sha256) is used for **change detection** and **reconciliation
  staleness**, never as identity (data-model.md §5; ADR-003 rejects content-hash keys).

### 4.3 Transactional membership creation and activation

- **Membership creation** is a PostgreSQL transaction: insert the snapshot row and its
  `snapshot_chunks` membership for the new run. This is durable and atomic within PG.
- **Vector verification** (Stage 1 candidate reconciliation, Scope A) may occur **between**
  membership creation and activation. It is not part of either PG transaction.
- **Activation** is a separate, idempotent, transactional PG operation that sets
  `repository_branches.active_run_id` (and the snapshot's activation marker). It is **not**
  part of the same transaction as Qdrant work (no distributed transaction — §1).
- Because membership and activation are PG-only and idempotent, a retry after interruption
  converges without duplicating state. **Membership creation and activation are two distinct
  PG transactions** whenever vector verification sits between them; each is atomic on its own.

### 4.4 Interrupted indexing leaves the previous active snapshot available

If indexing is interrupted (client cancellation, process termination) before activation, the
branch pointer still references the **previous** active snapshot, and ordinary search continues
to serve it. The interrupted run remains `pending`/`running` (or is failed/cancelled) and does
not displace the active snapshot. Qdrant may hold partial vectors for the interrupted run;
reconciliation (Stage 1) repairs drift on restart. The previous snapshot is never lost.

### 4.5 Ancestry-based incremental algorithm

Uses **Git ancestry**, never lexical SHA comparison:

```
resolve HEAD + branch
base = active snapshot's commit for this branch (via active_run_id → commit_sha)

base is None                      → FULL index (first indexing)
base == HEAD                      → SAME-COMMIT: no-op by default, return active snapshot
                                      (explicit force re-indexes)        (OD-5)
merge-base --is-ancestor base HEAD → INCREMENTAL (diff below)
otherwise (divergent/force-push)  → FULL index (safe fallback)
```

Incremental step (`git diff --name-status base HEAD`):

- **Added / modified** → re-chunk and re-embed only those files; insert new chunk rows under
  the new run; reference them in the new snapshot's membership.
- **Deleted** → exclude from the new snapshot's membership; optionally mirror-delete points.
- **Renamed** → delete(old) + add(new) per §4.2.
- **Unchanged** → reference the existing chunk row in the new membership (no re-embed).

Branch change: a branch with no prior snapshot is fully indexed; each branch has its own
lineage and pointer. Detached HEAD: **deferred/rejected initially** (OD-4). Truncation
(`MAX_FILES`/`MAX_FILE_BYTES`) makes the run ineligible for activation (§3.4).

Note: the base for the ancestry check is the **active** snapshot's commit (`active_run_id`),
not `head_commit_sha`. `head_commit_sha` may be ahead; using it as the base would skip files
that were never indexed into the active snapshot.

---

## 5. Database constraints and migration specification

> **No migration is created by this task.** This section specifies the required schema
> changes and ordering for review and future implementation, verified against the real
> `0001_baseline` schema.

### 5.1 Real schema facts (verified against `0001_baseline.py` and `db_models/registry.py`)

- `repository_branches`: PK `id`; `UNIQUE (repository_id, id)` = `uk_repository_branches_repo_id`;
  `UNIQUE (repository_id, branch_name)` = `uq_repository_branches_repo_branch`; partial
  `uq_repository_branches_default`; CHECK `ck_repository_branches_head_commit_sha`.
- `indexing_runs`: FK `(repository_id, branch_id)` → `repository_branches (repository_id, id)`
  = `fk_indexing_runs_repository_branch` (`ondelete=RESTRICT`); `UNIQUE (repository_id,
  branch_id, id, commit_sha)` = `uk_indexing_runs_repo_branch_id_commit`; partial
  `uq_indexing_runs_active`.
- `code_chunks`: 4-column composite FK `(repository_id, branch_id, run_id, commit_sha)` →
  `indexing_runs (repository_id, branch_id, id, commit_sha)` = `fk_code_chunks_run_provenance`
  (`ondelete=RESTRICT`); `uq_code_chunks_run_ordinal (run_id, ordinal)`.
- Every existing FK in the provenance chain uses `ondelete=RESTRICT`.

### 5.2 Branch-consistency constraint for `active_run_id` (Stage 0)

A simple `FOREIGN KEY (active_run_id) REFERENCES indexing_runs(id)` enforces only that the run
exists; it does **not** guarantee the run belongs to the same branch. A **composite foreign
key** is required, following the existing composite-FK pattern.

Recommended design:

- Add column `repository_branches.active_run_id UUID NULL`.
- Add composite foreign key:
  `FOREIGN KEY (repository_id, id, active_run_id) REFERENCES indexing_runs (repository_id, branch_id, id)`.

Positional mapping enforces, at the database level:

1. `repository_branches.repository_id` = `indexing_runs.repository_id`;
2. `repository_branches.id` = `indexing_runs.branch_id`;
3. `repository_branches.active_run_id` = `indexing_runs.id`.

A cross-branch or cross-repository active pointer becomes unrepresentable.

**Prefix-of-unique-index rule (verified):** PostgreSQL permits a foreign key to reference the
**leading columns (a prefix) of a unique index**, matching by position. The referenced columns
`(repository_id, branch_id, id)` are a prefix of the existing 4-column unique index
`uk_indexing_runs_repo_branch_id_commit (repository_id, branch_id, id, commit_sha)`. Therefore
the existing index **may already satisfy** this FK without adding a new constraint.

**Recommendation:** add an explicit `UNIQUE (repository_id, branch_id, id)` on `indexing_runs`
(proposed name `uk_indexing_runs_repo_branch_id`) so the FK references an exact unique index
rather than a prefix. This is more robust, does not depend on the 4-column index's prefix
property, and lets other children reference a run by `(repository_id, branch_id, id)`. Whether
the prefix form is accepted without the extra constraint **must be verified against the target
PostgreSQL 19 before implementation** (§11).

**`ON DELETE` policy:** prefer `RESTRICT`, consistent with the provenance chain
(`fk_code_chunks_run_provenance`, `fk_indexing_runs_repository_branch` all use `RESTRICT`).
`RESTRICT` prevents deleting the referenced run while the branch points to it, preserving
history. `SET NULL` (clear the pointer when the active run is removed) is the alternative but
weakens history preservation. The branch↔run reference is **circular** (`indexing_runs.branch_id
→ repository_branches` already exists); PostgreSQL supports circular FKs, but deletion ordering
under `RESTRICT` must be re-verified (§11).

### 5.3 Other required schema changes (by stage)

- **Stage 1:** durable vector-sync state on `indexing_runs` (e.g., `vector_sync_state`,
  `vector_synced_at`, structured failure counts) and, optionally, a durable sync-failure record
  replacing in-memory retry state (`writepath.py` `_failed_records`, L76). Reconciliation state
  is a separate record/operation.
- **Stage 3:** `index_snapshots` (`id` UUIDv7 PK, `repository_id`, `branch_id`, `commit_sha`,
  `produced_by_run_id`, state, `activated_at`, timestamps) and `snapshot_chunks`
  (`snapshot_id`, `chunk_id`, PK `(snapshot_id, chunk_id)`), with composite FKs enforcing
  repository/branch consistency. **Keep `active_run_id` as the branch pointer through the
  initial stages** — the active snapshot is the one produced by the active run
  (`index_snapshots.produced_by_run_id`). Do **not** generalize to `active_snapshot_id`
  without a demonstrated need; `active_run_id` avoids pointer churn and stays compatible with
  Stage 3 membership.
- **Stage 2 and Stage 4:** no schema change expected.

### 5.4 Migration ordering

1. Add `uk_indexing_runs_repo_branch_id` on `indexing_runs (repository_id, branch_id, id)`
   (verify the prefix rule against PostgreSQL 19 first; add only if the prefix form is not
   accepted or for robustness).
2. Add `repository_branches.active_run_id UUID NULL`.
3. Add the composite FK `fk_repository_branches_active_run` with the chosen `ON DELETE` policy.
4. Later stages add their own revisions (Stage 1 sync fields; Stage 3 snapshot tables), each
   separately reviewed and approved (OD-7).

All revisions are hand-written Alembic (migration-strategy.md), operator-run via
`uv run alembic upgrade head` from `services/code-memory/`, never auto-applied (ADR-006). The
schema gate's `EXPECTED_SCHEMA_REVISION` is bumped only after the corresponding revision lands.

**Revision 4 adds no PG schema change:** the reconciliation contract (§7) is enforced by
application logic against existing tables. The optional Qdrant `run_id` payload field (§7.3,
Alternative A) is not a PG migration and does not bump `EXPECTED_SCHEMA_REVISION`.
`repository_branches` is small, so the added column/FK is low-locking; the `indexing_runs`
unique constraint on a non-empty table should be reviewed for locking impact
(`NOT VALID` + `VALIDATE CONSTRAINT` where appropriate).

---

## 6. Retrieval changes

`retrieval/search.py` must select the **active snapshot**:

- Resolve `repository_branches.active_run_id` for the requested branch (never `head_commit_sha`).
- **Stage 0:** restrict results to `code_chunks` whose `run_id` equals the active run. This is
  correct while each run produces a complete chunk set (full re-index, no reuse yet).
- **Stage 3+:** restrict results to the active snapshot's **membership** (join through
  `snapshot_chunks`), which supports incremental snapshots that reference shared chunks.
- **No Git SHA string comparison** for dedup — dedup is a consequence of selecting one snapshot.
- **Deleted files disappear** from ordinary search (not in the active membership).
- **No duplicate hits** for unchanged files (single shared chunk row).
- **PG hydration verifies the selected snapshot** (extend the L189–193 scope check to verify
  membership/active run), so a hit whose chunk is not in the active snapshot is dropped and
  counted as stale.
- **Historical snapshots** are excluded from ordinary search by default (OD-6); historical
  search is deferred (no `include_history` surface in this milestone).
- Filtering is done in PG hydration (simplest, no Qdrant payload change), with Qdrant
  over-fetch to avoid limit exhaustion from non-active points; a Qdrant-side payload filter is
  a later optimization if over-fetch proves insufficient.

---

## 7. PostgreSQL/Qdrant consistency and reconciliation (Revisions 3–4)

**Hard constraint:** a PostgreSQL transaction cannot include Qdrant operations. Consistency is
**eventual**, achieved by ordered, idempotent, resumable steps plus reconciliation (ADR-001).

### 7.1 The Revision 2 defect and the Revision 3 residual ambiguity

Revision 2 used **"PG chunks of the active snapshot"** as the reconciliation source of truth.
This contradicts the activation contract: a candidate run that failed vector sync is **not yet
active**, so reconciling "the active snapshot" never touches the candidate's vectors, and the
candidate can never satisfy activation precondition §3.4(5). Revision 3 resolves this by
defining **two explicit reconciliation scopes**.

**Revision 3 residual ambiguity (fixed by Revision 4).** Revision 3 claimed the reconciler is
"is scoped by the candidate's `run_id` / payload filter". The actual Qdrant payload carries
**no `run_id` and no `snapshot_id`** (§7.2), so a payload filter isolates by
`repository_id`/`branch_id`/`commit_sha` but **cannot isolate by run**. Two runs over the same
`(repository, branch, commit)` produce points with identical payload scope and different chunk
UUIDs; the payload alone cannot tell them apart, and the current `_is_orphan` logic deletes any
point absent from the source regardless of PG backing. Revision 4 replaces the payload-based
isolation claim with **PG-authoritative ownership resolution** before any destructive operation
(§7.3–§7.6).

### 7.2 Actual Qdrant payload findings (Revision 4, verified read-only)

Verified against the live `code_chunks` collection (1184 points, read-only scroll) and the
write path (`repository_indexer.py` `_flush` L339–351; `writepath.py` L130–134;
`uuid-qdrant-contract.md` payload table):

| Payload field | Source | Present |
| --- | --- | --- |
| `id` (point id = chunk UUIDv7 string) | `writepath.py` | yes |
| `project_id`, `repository_id`, `branch_id`, `commit_sha` | `_flush` | yes |
| `file_path`, `language`, `content_hash` | `_flush` | yes |
| `embedding_model`, `embedding_dimensions` | `writepath.py` L133–134 | yes |
| `run_id` / `snapshot_id` | — | **no** |

Observed live payload keys (sample point): `branch_id`, `commit_sha`, `content_hash`,
`embedding_dimensions`, `embedding_model`, `file_path`, `id`, `language`, `project_id`,
`repository_id`.

Consequences:

1. **Payload scope is (project, repository, branch, commit) — not run.** A payload filter can
   exclude other repositories, branches, and commits, but it cannot separate two runs over the
   same commit.
2. **The ambiguity case.** Two runs R1 (older) and R2 (newer/candidate) index the same
   repository, branch, and commit. `insert_chunks` assigns a fresh `uuid7` per row
   (`chunks.py`), so R1 and R2 hold **different chunk UUIDs** for overlapping content, while
   their points carry **identical** `repository_id`/`branch_id`/`commit_sha`. A Scope A
   reconciliation over R2 encounters R1's points: their ids are absent from R2's expected set,
   yet they are **not orphans** — they are backed by R1's PG rows.
3. **The current reconciler would delete them.** `QdrantReconciler._is_orphan`
   (`reconcile.py` L90–95) treats every point absent from the source as an orphan
   (`record is None → True`) and deletes it, regardless of whether a PG row backs it. With a
   candidate- or active-scoped source, historical same-scope points are misclassified today.
   The reconciler is still unwired in production, so this is a design defect, not observed drift.
4. **The only reliable discriminator today is the point id resolved against PG.** A point whose
   id matches a `code_chunks` row belongs to that row's producing run (the composite provenance
   FK enforces repo/branch consistency); a point whose id has **no** PG row is a true orphan.

### 7.3 Safe alternatives and recommendation (Revision 4)

**Alternative A — snapshot/run identity in the payload.** Add `run_id` (or `snapshot_id`) to
every point payload.

- *Candidate filtering:* direct — filter by `run_id == candidate_run_id`; historical points are
  distinguishable without PG lookups.
- *Existing points:* the 1184 existing points lack the field. Either backfill (re-upsert every
  point; vector data unchanged, but a full collection rewrite) or treat a missing field as
  "unknown run" and fall back to PG resolution.
- *Payload updates:* the write path must always emit the field going forward; a mixed fleet
  (some points with, some without) makes filtering conditional.
- *Stage 3 insufficiency:* a shared chunk has **one producing run** but **many snapshot
  memberships**. A scalar `run_id` encodes producing-run provenance, not membership; filtering
  by `run_id == <snapshot's run>` would wrongly exclude a legitimately shared chunk produced by
  an older run. `snapshot_id` as a scalar is rejected for the same reason — membership is a
  relation, not a scalar. `run_id` alone is therefore **not sufficient** once Stage 3 lands.

**Alternative B — conservative reconciliation (no payload change).** Keep the payload schema;
prohibit destructive deletion whenever ownership is ambiguous.

- *Missing points* (in expected set, no Qdrant point) are **backfilled** — additive, always safe.
- *Mismatched points* (id in expected set, payload/content disagree) are **repaired by re-embed
  + upsert** from the authoritative PG chunk — never blind-deleted.
- *Unexpected points* (id not in expected set) are resolved against PG in one batched query:
  - PG row exists → historical, shared, or other-scope → **preserve**.
  - No PG row and payload scope matches the reconciled scope → true orphan → **delete**.
  - No PG row and payload scope differs → out of scope → **preserve** and report.
  - Ambiguous (lookup failure, or payload contradicts the PG row) → **preserve** and report.
- *Cost:* one batched PG lookup per reconciliation instead of run-level Qdrant filtering; the
  scroll is payload-scoped (repo/branch/commit) to bound the working set — that filter **is**
  supported.

**Alternative C — recommended synthesis: B now, A as a gated forward enhancement.**

- Adopt **B's conservative, PG-authoritative ownership resolution** as the reconciliation
  contract for **all stages** (§7.4–§7.6). It is safe with existing data, requires no backfill,
  and keeps PG the single source of truth (ADR-001).
- Optionally add `run_id` (**producing-run provenance**) to the payload **going forward**, so
  new points carry it; enable run-level payload filtering only for points that have the field,
  falling back to B for points without it. Backfill of existing points is optional (OD-9).
- Never use payload `run_id` as a **membership/ownership** rule in Stage 3+; shared chunks are
  reconciled by PG membership (§7.12).

**Recommendation:** Alternative C. B is the binding contract; A is an optional optimization that
must not be mistaken for a membership model.

**Owner status (2026-12-20):** OD-8 **APPROVED** — PG is authoritative for chunk ownership and
snapshot membership, and the §7.6 three-condition deletion rule remains binding. OD-9
**DEFERRED** — no `run_id` payload field at this stage; the current payload identity is not a
snapshot-membership mechanism (§11.1).

### 7.4 Scope A — Candidate-snapshot reconciliation (contract)

Reconciles a **candidate** run/snapshot that is not yet active. It is the prerequisite for
activating a failed-sync candidate in Stage 1 (§3.7).

1. **Select the snapshot:** repository + branch + candidate `run_id`, given explicitly by the
   operator or scheduler. The candidate's expected chunk set is exactly the `code_chunks` rows
   with `run_id = candidate_run_id` (Stage 3+: the candidate snapshot's `snapshot_chunks`
   membership, which may include chunks produced by older runs).
2. **Identify expected Qdrant points:** for each expected chunk, the expected point id is the
   chunk's UUIDv7 (`code_chunks.id`, stringified); expected payload scope is the candidate run's
   `project_id`, `repository_id`, `branch_id`, `commit_sha`, plus the chunk's `file_path`,
   `language`, `content_hash`.
3. **Scroll with a payload pre-filter:** filter the Qdrant scroll by `repository_id`,
   `branch_id`, and `commit_sha` (and `project_id`) to bound the working set. **This filter is
   scope-level, not run-level** — the payload carries no `run_id`, so points of other runs over
   the same commit remain in the working set (§7.2).
4. **Missing detection:** an expected chunk whose point id is absent is **missing** → backfill by
   re-embed + upsert through the write path (idempotent).
5. **Mismatch detection:** a point whose id **is** in the expected set but whose payload scope
   fields or `content_hash` disagree with the PG chunk/run is **mismatched** → repair by re-embed
   + upsert with the authoritative PG values.
6. **Unexpected-point classification:** a point whose id is **not** in the expected set is
   resolved against PG in one batched query by chunk id:
   - PG row exists → historical (a different run of the same repo/branch/commit) or any
     non-membership row → **preserve**.
   - No PG row and payload scope matches the reconciled scope → **true orphan in scope** →
     delete.
   - No PG row and payload scope differs → **out of scope** → preserve and report.
   - Ambiguous (lookup failure; payload contradicts the PG row) → **preserve** and report.
7. **Deletion rule:** delete only points satisfying all three §7.6 conditions. Everything else
   is preserved.
8. **Isolation:** other repositories, branches, and commits are excluded by the payload
   pre-filter; other runs over the same commit are preserved by the PG resolution in step 6 —
   **not** by the payload filter, which cannot see runs (§7.2).
9. **Result recording:** the reconciliation outcome is recorded **independent of the indexing
   execution status**; the run's `status` stays `failed` (§3.6).
10. **Activation gate:** activation is permitted only after **all** eligibility checks in §3.4
    pass, including a successful Scope A reconciliation.

### 7.5 Scope B — Active-snapshot reconciliation (contract)

Reconciles the **currently active** snapshot referenced by `repository_branches.active_run_id`.

1. **Select the snapshot:** resolve the branch's `active_run_id`; the expected chunk set is the
   active snapshot's membership (`run_id = active_run_id` before Stage 3; the
   `snapshot_chunks` membership from Stage 3 on).
2. **Identify expected points:** as §7.4 step 2, using the active run's scope.
3. **Payload pre-filter:** as §7.4 step 3 (scope-level, not run-level).
4. **Missing and mismatched points:** as §7.4 steps 4–5 (backfill; repair by re-embed + upsert).
5. **Unexpected-point classification:** as §7.4 step 6, with one addition: a point whose PG row
   belongs to **another run of the same repo/branch** is **historical** → preserve. A point whose
   PG row belongs to another repo/branch is out of scope → preserve and report.
6. **Deletion rule:** identical to §7.4 step 7 / §7.6. This corrects Revision 2's unscoped
   "delete points whose PG row is gone", and makes Revision 3's in-scope orphan rule precise:
   deletion requires the **absence of a PG row** and a **matching payload scope**, not mere
   absence from the source.
7. **Ambiguity:** preserve and report; never delete on ambiguity.

### 7.6 Historical-point deletion rules (Revision 4)

A Qdrant point may be deleted **only** when **all** of the following hold:

1. Its id is **not** in the expected set of the scope being reconciled.
2. **No `code_chunks` row exists** for that id — it is a true orphan, not a historical or shared
   chunk.
3. Its payload scope (`project_id`, `repository_id`, `branch_id`, `commit_sha`) **matches** the
   reconciled scope.

Corollaries:

- **Never** delete a historical point merely because it is absent from the currently active
  snapshot: its PG row exists, so rule 2 fails.
- **Never** delete a point belonging to another repository, branch, or commit: its payload scope
  differs, so rule 3 fails (the pre-filter also excludes it).
- **Never** delete a point whose payload contradicts its PG row without first reporting the
  drift: repair the payload, do not delete the vector.
- **Never** claim run-level isolation from a payload filter: the payload carries no `run_id`
  (§7.2). Run-level separation is achieved by PG resolution, or — if the optional Alternative A
  field is adopted — by the `run_id` field for points that carry it.
- Deletion is idempotent and convergent: re-running reconciliation with the same scope yields
  the same outcome.

### 7.7 Verification vs repair; observable outcomes

Reconciliation is **verify + repair** (two-phase), idempotent and interruptible:

1. **Verify:** detect missing points, mismatched payloads, and unexpected points **within the
   explicitly selected scope**.
2. **Repair:** backfill missing points; delete unexpected points **only when all three §7.6
   conditions hold**; repair mismatched payloads by re-embed + upsert (never blind delete).

Observable outcomes are a reconciliation record/summary (scanned, verified, repaired, failed)
that is **independent of run status**. **Count parity alone is not sufficient** — identity and
scope agreement must also hold (§3.5).

### 7.8 Write sequence (per run)

1. **PG first** (uuid-qdrant-contract.md §3): persist run + chunks (+ snapshot membership from
   Stage 3) in one PG transaction; commit.
2. **Embed + upsert** changed chunks to Qdrant, keyed by chunk `uuid7` (idempotent).
3. **Mirror deletions** for files dropped from the snapshot (or defer to reconciliation).
4. **Activate** the snapshot (PG pointer update) once §3.4 eligibility holds.

### 7.9 Failure handling

- *Partial embedding failure* → record durable per-run sync state (Stage 1); activation is
  gated on completeness, not on "zero sync errors."
- *Client cancellation / process termination* → PG state is durable; Qdrant may be partial.
  Recovery on restart is **reconciliation**, not in-memory retry (lost today).
- *Orphaned / missing vectors* → detected by the appropriate scope (A for a candidate, B for
  the active snapshot).

### 7.10 Recovery on restart (wire `QdrantReconciler`)

- **Scope A:** reconcile the candidate against the candidate's expected membership (Stage 1).
- **Scope B:** reconcile the active snapshot against the active membership (Stage 1).
- Both use a **repo- and scope-scoped source** (payload pre-filter on repo/branch/commit) and
  **PG-authoritative ownership resolution** before deletion (§7.4–§7.6), so other
  repositories', branches', and historical snapshots' points are not deleted.
- The current `_is_orphan` rule ("absent from source → delete", `reconcile.py` L90–95) must be
  replaced by the §7.6 three-condition rule.
- Idempotent and interruptible; scheduled via `reconcile_interval_seconds` (currently `0` =
  disabled) or run on demand.

### 7.11 Durable retry state

Replace in-memory `_failed_records` (`writepath.py` L76, L183–208) with a persisted record so a
restart can resume rather than re-do everything (Stage 1).

### 7.12 Stage 3 shared-chunk compatibility (Revision 4)

Four distinct concepts must not be conflated:

| Concept | Carried by | Cardinality |
| --- | --- | --- |
| **Chunk identity** | `code_chunks.id` (UUIDv7) = Qdrant point id | one row, one point, immutable |
| **Producing-run provenance** | `code_chunks.run_id` (+ composite provenance FK) | exactly one producing run per chunk |
| **Snapshot membership** | Stage 3 `snapshot_chunks (snapshot_id, chunk_id)` | many snapshots may reference one chunk |
| **Active snapshot selection** | `repository_branches.active_run_id` → the snapshot produced by that run | one active per branch |

Consequences for reconciliation:

- A **shared chunk** (unchanged content reused across snapshots) has one producing run —
  possibly an **older** one — but is a member of **multiple** snapshots, including the newer
  one.
- A naive ownership rule "a point belongs to snapshot S iff its payload `run_id` equals S's
  producing run" would classify a shared chunk produced by an older run as **not belonging** to
  the newer snapshot, and — under source-only logic — delete it as an orphan. **Wrong.**
- Under the §7.6 rule the shared point survives: its id **is** in the newer snapshot's expected
  set (via membership), so it is never "unexpected"; and even if it were, its PG row exists
  (rule 2) and its scope matches (rule 3).
- **Backfill under sharing:** a chunk in a new snapshot's membership whose point is absent is
  backfilled (re-embed + upsert); the same point id serves every snapshot that references it.
- **Deletion under sharing:** a point is deleted only when no PG row exists (§7.6 rule 2),
  regardless of how many snapshots referenced it. Excluding a deleted file from the active
  membership removes it from **membership**, not from PG — its row and point are preserved for
  history (OD-3).
- If the optional `run_id` payload field (Alternative A) is adopted, it records **producing-run
  provenance only**; membership filtering stays in PG. A scalar `snapshot_id` payload field is
  rejected for the same reason: membership is a relation, not a scalar.

---

## 8. Implementation stages (corrected capability boundary)

Dependency order (membership before incremental; Stage 0/1 capability split):

```
Stage 0  Active snapshot pointer + retrieval scoping + sync-only activation
   └─► Stage 1  Durable vector-sync state + candidate & active reconciliation + failed-sync activation
          └─► Stage 2  Embedding reliability + recovery
                 └─► Stage 3  Snapshot membership + safe chunk reuse
                        └─► Stage 4  Git-based incremental indexing
```

Each stage is independently reviewable and testable. All stages keep the implementation
practical for a development tool; no production-grade distributed infrastructure is added.

### Stage 0 — Active snapshot pointer, retrieval scoping, and sync-only activation

- **Scope:** add `repository_branches.active_run_id` (composite FK, §5.2); make `code_search`
  select the active snapshot's chunks; PG hydration verifies membership. Each run still produces
  a complete chunk set (full re-index), so run-scoped retrieval is correct.
- **Activation rule (critical):** activation is allowed **only** for a fully completed,
  non-truncated run with **successful vector sync** (zero outstanding sync failures) **plus**
  verified point identity and scope (§3.4, §3.5), established by the **read-only verification
  pass** of §3.10. **No durable reconciliation, no failed-sync recovery, and no destructive
  Qdrant cleanup in Stage 0.** A failed-sync run is **not** activatable in Stage 0; it stays
  `failed` and a future successful run supersedes it upon activation.
- **Preserve previous active snapshot** when eligibility is not established: the pointer keeps
  referencing the previous active run (or `NULL`), and search keeps serving it.
- **Activation is PG-only and transactional** (set `active_run_id`); an interrupted activation
  leaves the previous pointer intact.
- **Non-goals:** no incremental indexing, no chunk reuse, no membership table, no embedding
  reliability changes, no durable reconciliation.
- **Required schema changes:** `active_run_id` column, `uk_indexing_runs_repo_branch_id`
  (if the prefix rule requires it, §5.2), composite FK (§5.2, §5.4 steps 1–3).
- **Application changes:** activation sets `active_run_id`; `retrieval/search.py` filters to the
  active run's chunks; PG hydration verifies the active run.
- **Tests and acceptance:** see §10 (tests 1, 2, 6, 7).
- **Dependencies:** none (first stage).

### Stage 1 — Durable vector-sync state and candidate/active reconciliation

- **Scope:** persist sync outcome per run; wire `QdrantReconciler` with **both** scopes —
  candidate-snapshot reconciliation (Scope A, §7.4) and active-snapshot reconciliation
  (Scope B, §7.5); **PG-authoritative ownership resolution before deletion (§7.6)**, replacing
  the current "absent from source → delete" rule (`reconcile.py` `_is_orphan`); durable retry
  replacing in-memory state.
- **Failed-sync activation:** allow a previously failed-sync run to become **explicitly
  activatable** after a successful Scope A candidate reconciliation, **never rewriting
  execution status** (§3.7).
- **Non-goals:** no incremental indexing, no membership table.
- **Required schema changes:** durable sync-state fields on `indexing_runs` and, optionally, a
  durable sync-failure record (§5.3).
- **Application changes:** `QdrantSyncService` persists failures; `QdrantReconciler` wired with
  repo- and scope-scoped sources for Scope A and Scope B; reconciliation on interval/on demand.
- **Failure and recovery:** restart → reconciliation backfills missing points and removes
  **true orphans per §7.6** (no PG row + matching payload scope); mismatched points are repaired,
  not blindly deleted; no dependency on in-memory retry state.
- **Tests and acceptance:** see §10 (tests 3, 4, 5, 8).
- **Dependencies:** Stage 0 (the active pointer defines the Scope B source; the candidate
  pointer/run defines the Scope A source).

### Stage 2 — Embedding reliability and recovery

- **Scope:** right-size batches and add per-record fallback so one hard batch cannot fail the
  run; recover partial embedding failures.
- **Non-goals:** no incremental indexing, no membership table.
- **Required schema changes:** none expected.
- **Application changes:** `embeddings/unsloth.py` batch sizing and per-record fallback;
  timeout handling for the 300 s default vs observed ~354 s batches.
- **Failure and recovery:** per-record fallback; failed records are recorded durably (Stage 1)
  and retried; a single hard Markdown-sized batch does not leave the repository permanently
  inconsistent.
- **Tests and acceptance:** an oversized batch degrades to per-record embedding and the run
  still becomes activation-eligible; one hard batch does not block the repository.
- **Dependencies:** Stage 1 (durable failure recording enables recovery).

### Stage 3 — Snapshot membership and safe chunk reuse

- **Scope:** introduce `index_snapshots` + `snapshot_chunks`; switch retrieval to
  membership-based filtering; share unchanged chunks across snapshots; give modified files new
  chunk identities; exclude deleted files from membership while retaining history; represent
  renames as delete+add; create membership and activate transactionally (two distinct PG
  transactions when vector verification sits between them, §4.3); interrupted indexing leaves
  the previous active snapshot available.
- **Non-goals:** no Git-based incremental diff yet (Stage 4); membership is still populated from
  a full scan.
- **Required schema changes:** `index_snapshots`, `snapshot_chunks`, composite FKs (§5.3). Keep
  `active_run_id` as the branch pointer; the active snapshot is the one produced by the active
  run (`index_snapshots.produced_by_run_id`). Do not introduce `active_snapshot_id` without a
  demonstrated need.
- **Application changes:** indexing creates a snapshot + membership; retrieval filters by
  membership; chunk-reuse logic for unchanged content.
- **Failure and recovery:** membership creation is transactional (PG); activation is a separate
  transactional pointer update; interruption leaves the previous active snapshot (§4.4).
- **Tests and acceptance:** unchanged chunks are reused (same chunk row/point across snapshots,
  no re-embed); modified files get new provenance; deleted files are excluded from active
  membership while their rows/points remain; historical records are retained; transactional
  activation is atomic within PG.
- **Dependencies:** Stage 0 (pointer), Stage 1 (sync state gates activation).

### Stage 4 — Git-based incremental indexing

- **Scope:** ancestry-based diff (`git merge-base --is-ancestor`); handle added/modified/deleted/
  renamed/unchanged files; branch change; first indexing; same-commit no-op with explicit force
  (OD-5); detached HEAD deferred/rejected (OD-4).
- **Non-goals:** no distributed-system abstractions.
- **Required schema changes:** none expected.
- **Application changes:** `repository_indexer.py` uses diff + ancestry; membership is updated
  incrementally; deletion mirroring.
- **Failure and recovery:** divergent/force-push history falls back to a full re-index; an
  interrupted incremental run leaves the previous active snapshot available.
- **Tests and acceptance:** add/modify/delete/rename produce correct membership; branch switch
  and detached HEAD are handled per OD-4; same-commit re-index is a no-op by default; divergent
  history triggers a full re-index; no lexical SHA comparison is used for recency.
- **Dependencies:** Stage 3 (membership enables safe reuse).

---

## 9. Existing Online Chess snapshot adoption procedure

**Existing run:** `01a28f2c-…`

- 617 PostgreSQL chunks.
- 617/617 corresponding Qdrant vectors (parity holds currently).
- Original execution status: **failed** (8 vector synchronization failures recorded).
- Indexed commit: `b9027c57…`.
- Current repository HEAD: `3760c5a5…`.

**Do not modify this run or its data.** The procedure below is read-only verification; it does
not re-index, does not change `status`, and does not mutate chunks or points.

### 9.1 One-time adoption verification (all must pass before activation is considered)

1. **Complete scan and no truncation.** `files_indexed == files_total`; no truncation flag; no
   per-file errors other than vector-sync failures.
2. **Expected chunk persistence.** `count(code_chunks WHERE run_id = 01a28f2c-…) == 617 ==
   chunks_total`; every file discovered at `b9027c57` has its expected chunks; no duplicate
   ordinals; no missing chunks.
3. **Qdrant point identity and scope parity.** For each of the 617 chunks, a Qdrant point exists
   with `id == chunk UUID`; payload `project_id`, `repository_id`, `branch_id`, `commit_sha`
   match the chunk and run; count parity 617/617; **no orphan points in scope**; **no missing
   points**.
4. **Provenance.** `run.repository_id`, `run.branch_id`, `run.commit_sha == b9027c57…` match the
   branch row; every chunk's 4-column composite FK provenance agrees with the run.
5. **No unexpected or missing records.** No chunks point to other runs/branches; no orphan
   Qdrant points; no PG chunks without a corresponding point.

### 9.2 Activation consideration (Stage 0 vs Stage 1)

**The adoption audit must not assume Stage 1 infrastructure exists.** Under **Stage 0** there is
no durable reconciliation, so the audit is **verification-only**:

- The run `01a28f2c-…` has **recorded sync failures** (8). Under Stage 0's sync-only activation
  rule (§8, Stage 0), a failed-sync run is **not activatable** — Stage 0 cannot verify/repair
  the candidate's vectors without reconciliation.
- Therefore, under Stage 0 the audit **verifies** the chunks and vectors and **documents the
  gap**; it does **not** activate. Activation of this failed-sync run requires **Stage 1**
  (Scope A candidate reconciliation, §7.4, §3.7) **or** a fresh re-index that succeeds.
- Only after **all** checks in §9.1 pass **and** Stage 1 candidate reconciliation succeeds may
  the run be considered for **explicit activation** (§3.7, OD-1/OD-2):
  - Set `repository_branches.active_run_id` to `01a28f2c-…` (PG-only, idempotent).
  - `indexing_runs.status` **remains `failed`**; it is not rewritten to `succeeded`.
  - Activation is recorded separately (§3.7) so the activated-but-failed execution is
    distinguishable.

**Adopt rather than re-index (OD-2).** The branch's `head_commit_sha` may already reflect
`3760c5a5…` (current HEAD) while the active snapshot is `b9027c57…`; this is acceptable — the
active snapshot is the last complete index, and a future incremental index (Stage 4) will bring
it current. Re-indexing is **not** performed as part of adoption.

---

## 10. Acceptance tests (Revisions 3–4)

The following acceptance tests cover the corrected reconciliation and activation design. They
map to the stages in §8.

| # | Test | Stage | Expected outcome |
| --- | --- | --- | --- |
| 1 | Successful full indexing + activation | 0 | A fully completed, non-truncated run with successful sync activates; `active_run_id` is set; retrieval serves the active snapshot. |
| 2 | Failed vector sync blocks Stage 0 activation | 0 | A run with outstanding sync failures is **not** activatable in Stage 0; the previous active snapshot keeps serving. |
| 3 | Candidate reconciliation repairs failed-sync candidate | 1 | Scope A reconciliation backfills the candidate's missing vectors and verifies identity/scope; the candidate becomes eligible. |
| 4 | Activation after candidate verification without changing failed execution status | 1 | After a successful Scope A reconciliation, the failed-sync run is explicitly activated; `status` stays `failed`. |
| 5 | Reconciling one repo doesn't affect another | 1 | Scope A/B reconciliation of repo X leaves repo Y's points untouched (scope-scoped source). |
| 6 | Active snapshot remains available when a candidate fails | 0 | A failed candidate does not displace the active snapshot; search still serves the active run. |
| 7 | Head advancing doesn't change active snapshot | 0 | Advancing `head_commit_sha` (observed HEAD) leaves `active_run_id` unchanged; retrieval still serves the previous active snapshot. |
| 8 | Historical vectors not incorrectly deleted | 1 | Scope B deletes only points satisfying all three §7.6 conditions; points from historical snapshots and other repos/branches are preserved. |
| 9 | Two runs, same repo/branch/commit | 1 | Scope A reconciliation of the newer run preserves the older run's points even though payload scope is identical and the payload carries no run identity; preservation comes from PG resolution (§7.6 rule 2), not the payload filter. |
| 10 | True orphan vs historical point | 1 | A point with no PG row and matching payload scope is deleted; a point backed by a PG row (historical run) is preserved; out-of-scope points are untouched. |
| 11 | Shared chunk across snapshots | 3 | A chunk produced by an older run but in the newer snapshot's membership is neither deleted nor re-embedded during the newer snapshot's reconciliation; retrieval serves it through membership. |
| 12 | Payload/PG scope drift | 1 | A point whose payload scope contradicts its PG row is reported and payload-repaired, not deleted. |

Stage order remains: **0** pointer + retrieval → **1** durable sync + candidate/active
reconciliation → **2** embedding reliability → **3** membership + chunk reuse → **4** Git
incremental.

---

## 11. Owner decisions and unresolved technical questions

### 11.1 Owner decisions (final — all nine decided)

All nine owner decisions were made by the project owner on 2026-12-20 and are recorded below as
final: **OD-1 through OD-8 are APPROVED; OD-9 is DEFERRED.** The recorded interpretations are
binding. No decision other than these nine is approved, and no additional owner authorization is
inferred from this register.

| ID | Decision | Status | Affects |
| --- | --- | --- | --- |
| **OD-1** | A failed-sync run may be explicitly activated **only after** complete verification (§3.4) and a successful Stage 1 candidate reconciliation (§7.4). The original execution status remains unchanged; reconciliation must not rewrite historical run status (§3.7). | **APPROVED — owner, 2026-12-20** | §3.7, Stage 0/1 activation gating |
| **OD-2** | Authorize an audit of the existing Online Chess run `01a28f2c-…` for possible adoption rather than re-indexing it. The audit is verification-only under Stage 0: no re-indexing, no record mutation, no run-status rewrite, and no Stage 1 assumptions. Adoption is conditional on satisfying the documented contract (§9). | **APPROVED — owner, 2026-12-20** | §9 |
| **OD-3** | Preserve historical chunk data; superseded snapshots are excluded from ordinary search, not destructively erased; do not treat non-active points as disposable. | **APPROVED — owner, 2026-12-20** | §3.8, §6, §7.5–§7.6 |
| **OD-4** | Defer detached-HEAD indexing support; reject it initially. Initial indexing requires a supported branch context. | **APPROVED — owner, 2026-12-20** | §4.5, Stage 4 |
| **OD-5** | Re-indexing the same commit is a no-op by default; a deliberate, explicit force operation is required to create another run. | **APPROVED — owner, 2026-12-20** | §4.5, Stage 4 |
| **OD-6** | Ordinary code search uses only the active snapshot; historical search is deferred. | **APPROVED — owner, 2026-12-20** | §6 |
| **OD-7** | The Stage 0 migration requires its own review and explicit owner approval before execution; future migrations also require separate review and approval. | **APPROVED — owner, 2026-12-20** | §5, all stages |
| **OD-8** | PostgreSQL is authoritative for chunk ownership and snapshot membership. A Qdrant point must never be deleted merely because it is absent from the active or candidate snapshot being reconciled. Preserve PostgreSQL-backed points, including historical points and chunks shared across snapshots. The three-condition deletion rule in §7.6 remains binding, neither weakened nor broadened; payload filters provide scope-level, not run-level, isolation (§7.2). **Owner rationale:** PG is the sole ownership authority; absence from a reconciled snapshot is not evidence of orphanhood. | **APPROVED — owner, 2026-12-20** | §7, Stage 1 |
| **OD-9** | Do not add optional `run_id` (producing-run provenance) payload data to Qdrant at this stage; no backfill of existing points; the field is never a membership rule where later adopted (§7.3, §7.12). **Owner rationale:** the current payload identity is not a snapshot-membership mechanism; reconsider a payload enhancement only if a demonstrated filtering, operational, or performance requirement justifies it, and any future enhancement must remain compatible with shared chunks and PostgreSQL-authoritative membership. | **DEFERRED — owner, 2026-12-20** | §7.3, §7.12 |

### 11.2 Remaining owner decisions still open

- `ON DELETE` policy for `repository_branches.active_run_id`: `RESTRICT` (preferred) vs
  `SET NULL` (§5.2).
- Whether the branch active pointer stays `active_run_id` through Stage 3 or is generalized to
  `active_snapshot_id` (recommend keeping `active_run_id`, §5.3).
- Whether mirror-deletion of dropped Qdrant points is performed eagerly or left to
  reconciliation cleanup (§4.2, OD-3).
- Backfill of existing Qdrant points with the optional `run_id` field: **resolved by OD-9
  (DEFERRED)** — no `run_id` field is added at this stage; points rely on PG resolution (§7.3).

### 11.3 Unresolved technical questions (verify before implementation)

- Whether PostgreSQL 19 accepts the composite FK referencing a **prefix** of
  `uk_indexing_runs_repo_branch_id_commit`, or whether `uk_indexing_runs_repo_branch_id` must
  be added explicitly (§5.2). **Verify against target PostgreSQL 19.**
- Deletion ordering under the circular branch↔run FK with `RESTRICT` policies (§5.2).
- Concrete batch-sizing and per-record-fallback policy for the embedding provider (Stage 2).
- Qdrant over-fetch factor needed to avoid limit exhaustion under PG-side snapshot filtering (§6).
- If OD-9 is reconsidered in the future (currently DEFERRED), whether a Qdrant payload index on
  `run_id` is required for filter performance, and how points without the field are treated in
  filtered queries (§7.3).

---

## 12. Files changed and commit information

Documentation changes made by this task:

- **Updated:** `docs/architecture/incremental-indexing-plan.md` (this plan, Revision 4.3).
- **Updated (if title/description changed):** `docs/architecture/README.md` contents table.

No application source, tests, dependencies, migrations, database records, Qdrant collections,
Redis data, Docker volumes, or runtime configuration were changed. No indexing, reconciliation,
or migration operations were run.

Commit and push to `origin/main` are performed after these edits; local HEAD is verified equal
to `origin/main` with a clean working tree before the task is reported complete.