# Code Memory — Rust Core P4e Implementation Readiness

**Stage:** P4e — Shared Application Events and Durable Asynchronous Job Architecture
(pre-implementation design and readiness review).

**Status:** **Documentation-only.** This document records the P4e design, approved
decisions, unresolved decisions, and implementation readiness. **E0-1 (§5.1 event
coalescing) is explicitly decided and approved** — recorded as an explicit owner decision
in Revision 12 (2026-12-28; §5.1 decision record) — and is the **only** approved item;
the approval covers the design only and authorizes no implementation. The other seven E0
decisions (§5.2 retention, §5.3 payload cap, §5.4 retry policy, §5.6 cancellation race,
§5.7 idempotency scope, §5.12 outbox disposition, §5.13 gate strictness/deploy strategy)
remain **open**, and **E0 is not complete**. Every other **Recommendation** below remains
non-binding unless the owner explicitly approves it; every other **Open** item is
undecided. This document authorizes nothing: **no implementation is authorized, no
migration creation or execution is authorized, no schema or index change is authorized, no
ADR-006 action is authorized, and E1–E7 and P4f remain unauthorized unless separately
approved.**

**Date:** 2026-12-27
**Revision 2:** 2026-12-27 — documentation-only design correction after owner review
(findings 1–4 and concurrency reviews A–F). Baseline re-verified at revision time: git
`main` @ `ceb74c4` (`docs: prepare P4e durable jobs implementation readiness`), clean
working tree, `HEAD == origin/main`. No Rust source, Python source, migration, schema,
infra, or owner-decision status changed. The corrections are recorded in §9; the corrected
design lives in §2 (state machine §2.5, claim protocol §2.7, attempt/retry/recovery §2.8,
sequences/retention §2.11/§2.13, transactions §2.14, fencing §2.20, sync compatibility
§2.21) and §4 (schema §4.1, deployment ordering §4.4–§4.5).
**Revision 3:** 2026-12-27 — documentation-only fencing and event-contract correction
after review of `79dac48` (`docs: harden P4e durable jobs design`). Closes the remaining
fencing ambiguities: (1) the PostgreSQL chunk-write fencing mechanism is now an explicit
`SELECT … FOR UPDATE` fenced transaction — an unlocked SELECT is **not** a fencing
operation (§2.20, §2.14, §4.3); (2) the lease-expiration policy is chosen as **strict
expiry** with `clock_timestamp()` validity predicates, replacing the ambiguous
"valid-until-reclaimed" reading (§2.5, §2.7, §2.8.1/§2.8.3/§2.8.5/§2.8.6); (3) the Qdrant
side-effect boundary is specified — in-flight batch bound, persistence/upsert/cleanup
ordering, and the post-cleanup stale-upsert residual risk (§2.8.7, §2.20); (4) the event
`schema_version` compatibility contract is made precise — no minor version, additive
optional fields keep the version, removals/reinterpretations bump it (§2.3). Baseline
re-verified at revision time: git `main` @ `79dac48`, clean working tree,
`HEAD == origin/main`. No Rust source, Python source, migration, schema, infra, or
owner-decision status changed; OD-8, OD-9, and the incremental-indexing §7.6 deletion rule
are unchanged. The findings are recorded in §9 (Revision 3 subsection).
**Revision 4:** 2026-12-27 — documentation-only final lease-boundary and readiness
consistency correction after review of `bd11dac` (`docs: close P4e lease fencing gaps`).
(1) The strict-expiry / chunk-transaction boundary is resolved precisely: the lease-validity
decision is linearized at the locked verification point; PostgreSQL does **not** re-evaluate
the lease predicate at COMMIT and provides no mechanism for that; a transaction admitted
while the lease is valid may commit after expiry, and that is not a strict-expiry violation
— strict expiry binds the *admission* of statements, not the *completion* of admitted ones;
late-committed chunks are attributable and are deterministically removed by reclaim cleanup
(§2.5, §2.8.1, §2.14, §2.20, §4.7 item 7). (2) The obsolete §5.4 alternative suggesting that
`lease_expires_at` could be reused for backoff is removed — `next_attempt_at` is the sole
mechanism everywhere. (3) The §5.5 lease-tunables gate is resolved: the proposed defaults
are implementation defaults with configurability and validation requirements; §5.5 is not an
E0 blocker and E4 does not wait on an owner decision for tunables (§5.5, §6.1, §7).
(4) The audit additionally closed a gating gap: §5.10 REST route naming — which §5.10
itself says must be agreed before the REST implementation commits — is now an explicit
gate on E6 and appears in the §7 pre-implementation decision list (§5.10, §6.1, §7).
Baseline re-verified at revision time: git `main` @ `bd11dac`, clean working tree,
`HEAD == origin/main`. No Rust source, Python source, migration, schema, infra, or
owner-decision status changed; OD-8, OD-9, and the incremental-indexing §7.6 deletion rule
are unchanged. The findings are recorded in §9 (Revision 4 subsection).
**Revision 5:** 2026-12-28 — documentation-only final technical-consistency refinement.
Four corrections, none of which changes any contract or decision status: (1) the worker-count
settings key is corrected to the **existing** `INDEXING_WORKERS` key (verified in
`src/config.rs`; `compose.yaml` sets it to 1) — the earlier `CORE_INDEXING_WORKERS` name
does not exist and is not introduced (§2.7, §2.8.7, §2.20, §9 R3-3 record); (2) the §5.2
retention index recommendation is re-validated against the actual pruning query — the
earlier "recommended `(job_id, created_at)`" is **retracted** (the query is run-driven and
carries no event-age predicate; the existing `UNIQUE (job_id, sequence)` index suffices;
no new pruning index is required; the final index shape remains open as part of the §5.2
decision before E1) — no benchmark exists, so no optimality is claimed (§5.2, §4.1, §4.6,
§6.1 E1); (3) the §5.4 retry classification is refined into an explicit SQLSTATE-aware
whitelist of retryable/non-retryable candidates with the precise backoff formula,
attempt-number convention, and configurable BASE/CAP defaults, and the §2.16 statement
that `deadline_at` expiry is a "retryable timeout" is **corrected** — the absolute
deadline is terminal and non-retryable (§5.4, §2.16, §2.8.7); (4) the §5.5 startup check
"sweeper interval ≥ one heartbeat period" is **removed as a correctness gate** —
correctness rests on strict expiry + fencing, and `sweeper_interval ≤ lease_ttl` is
recommended only as an operational recovery-latency guard (§5.5; the R4-3 record is
annotated accordingly). Baseline re-verified at revision time: git `main` @ `c9da176`
(`docs: resolve final P4e consistency gaps`), clean working tree, `HEAD == origin/main`.
No Rust source, Python source, migration, schema, infra, or owner-decision status changed;
OD-8, OD-9, PD-6, PD-25, and the incremental-indexing §7.6 deletion rule are unchanged.
The findings are recorded in §9 (Revision 5 subsection).
**Revision 6:** 2026-12-28 — documentation-only clarification patch resolving two
technical findings from the completed read-only E0 assessment, before the owner makes the
eight E0 decisions. (1) §5.2 pruning eligibility changes from a denylist
(`event_type NOT IN` terminal classes — which would make newly introduced event types
prunable by default) to an **explicit prunable allowlist**: unknown and future event
types are retained by default; `JobProgress` is recommended as the only initially
prunable type; `JobSubmitted`, `JobStarted`, `JobAttemptFailed`, `JobRecovered`, and
`JobCancelRequested` (and any future type) require an explicit retention-policy decision
before becoming prunable; the example SQL now uses `event_type IN ('JobProgress')`
(§5.2, §2.13, §4.1, §4.6, §4.7 item 4). The 30-day default, terminal-completion
anchoring, permanent retention of run rows and terminal events, bounded-batch pruning,
and the no-new-index analysis are preserved. (2) §5.4 gains an **uncertain PostgreSQL
transaction-outcome protocol**: confirmed rollback, confirmed commit, and unknown
outcome are distinguished; a connection failure (especially after COMMIT was sent) does
not prove rollback; unknown-outcome failures must not blind-retry; reconciliation uses
a fresh connection and durable, operation-specific evidence (all fields already exist in
§4.1 — no new column or migration); when the outcome is undeterminable the worker yields
to existing lease recovery instead of inventing a rollback; class `08` remains a
retryable candidate only under this protocol (§5.4, §2.8.7, §2.16, §4.7 item 9, §6.1 E4).
No contract, classification list, constant, or decision status changed. Baseline
re-verified at revision time: git `main` @ `6b8f7c8`
(`docs: refine P4e owner-decision recommendations`), clean working tree,
`HEAD == origin/main`. No Rust source, Python source, migration, schema, infra, or
owner-decision status changed; OD-8, OD-9, PD-6, PD-25, PD-26…PD-29, MBR-01…MBR-11, and
the incremental-indexing §7.6 deletion rule are unchanged. The findings are recorded in
§9 (Revision 6 subsection).
**Revision 7:** 2026-12-28 — documentation-only factual correction of baseline-schema
attribution. The Revision 6 wording attributed **every** uncertain-transaction
reconciliation evidence field to `0001_baseline`; inspection of
`services/code-memory/alembic/versions/0001_baseline.py` shows that of the named
evidence only `indexing_runs.status` and `code_chunks.run_id` exist in `0001_baseline`,
while `indexing_runs.attempt`, `lease_epoch`, `worker_id`, `last_sequence`, and the
`job_events` table are introduced by the proposed `0002_durable_job_events` schema in
§4.1. §5.4 item 8, the §8 Revision 6 verification bullet, and §9 R6-2 are corrected to
distinguish the two levels. The technical conclusion is **unchanged**: the
uncertain-outcome protocol requires no additional migration or schema beyond the
already proposed §4.1 / `0002` design, and no reconciliation requirement is weakened
(fresh connection for unknown outcomes; durable operation-specific evidence; no
universal status-field oracle; no blind retry or re-queue; existing fencing and
idempotency guarantees remain mandatory; lease recovery remains the safe fallback).
Baseline re-verified at revision time: git `main` @ `2479d4c`
(`docs: clarify P4e retention and retry outcomes`), clean working tree,
`HEAD == origin/main`. No Rust source, Python source, migration, schema, infra, or
owner-decision status changed; no recommendation became approved. The correction is
recorded in §8 (Revision 7 verification entry).
**Revision 8:** 2026-12-28 — documentation-only refinement of the **E0-1 recommendation**
(§5.1), making the Option B proposal precise enough for an explicit owner decision.
**E0-1 remains OPEN; nothing is approved.** The refined policy states: scope (only
`JobProgress` is coalescible; all catalogued lifecycle/recovery/cancellation/terminal
events are never coalesced; future types require explicit classification); rate semantics
(**maximum** one emitted `JobProgress` per job per second — a maximum rate, not a minimum
frequency; suppressed reports superseded by latest cumulative counters); persistence and
sequence semantics (producer-side suppression only — emitted events are never overwritten
or deleted; sequences allocated only for emitted events; gapless allocation ≠ gapless
retained storage); counter semantics (§2.10 preserved — counters update in the same
transaction as the emitted event and may be briefly stale between emissions; the run row
remains authoritative; no independent counter-write path without separate justification
and owner decision); terminal semantics (no mandatory final flush; final counters commit
consistently with the terminal transition; terminal events never delayed or suppressed;
no new payload contract); and a rate-enforcement analysis distinguishing a **process-local
throttle** (weak — cannot hold the bound across worker restart, lease recovery, or retry)
from a **lock-scoped durable check** under the existing job-row lock (strong — strict
per-job bound, enforced with the already-proposed §4.1 `job_events.created_at`/
`event_type`, **no new column, index, or migration**). Remaining owner choices are listed
in §5.1: accept the 1/s maximum rate; whether the bound must hold across restarts
(weak vs strong enforcement); accept the brief counter staleness. §2.3 and §2.10 aligned;
the architecture document is **not** modified and its §6.6 questions remain unresolved.
Baseline re-verified at revision time: git `main` @ `965c3a9`
(`docs: correct P4e baseline schema attribution`), clean working tree, `HEAD ==
origin/main`. No Rust source, Python source, migration, schema, infra, or owner-decision
status changed; no recommendation became approved; E0 is not complete and E1/E3/E4 are
not authorized. The refinement is recorded in §8 (Revision 8 verification entry).
**Revision 9:** 2026-12-28 — documentation-only technical audit of the **E0-1 strong
rate-enforcement and terminal-counter consistency** gaps left by Revision 8, resolving
them before E0-1 is presented for an explicit owner decision. **E0-1 remains OPEN;
nothing is approved.** Corrections and refinements: (1) the lock-scoped rate-check query
is audited against the proposed §4.1 schema — the `UNIQUE (job_id, sequence)` index
serves `job_id` equality and the descending `LIMIT 1` without a sort, but `event_type`
is not indexed (heap-fetch filter per candidate row); the scan cost is linear in events
since the last `JobProgress`, small under the current catalog by reasoned estimate
(bounded attempts, small per-attempt lifecycle set, suppressed reports never inserted),
with **no benchmark claimed** and a possible future auxiliary index recorded as a
schema-design dependency requiring separate review (§5.1, §4.1); (2) timestamp semantics
corrected — the 1-second window must be evaluated with `clock_timestamp()` **after**
acquiring the job-row lock and `created_at` must be written with `clock_timestamp()`,
because `now()`/`transaction_timestamp()` frozen at BEGIN permits two emitted events
less than one second apart when a transaction waits on the row lock (§5.1, §4.1 note);
(3) the terminal counter contract is made explicit — the previously existing terminal
transaction descriptions never mentioned counters, so Revision 8's "as it does today"
was unsupported; the worker-driven fenced terminal transaction now commits the final
cumulative `files_indexed`/`chunks_total` in the same fenced UPDATE as the terminal
state and terminal event, while the request-handler cancel path leaves counters
unchanged (§5.1, §2.10, §2.14); (4) counter-staleness language corrected — no strict
maximum staleness duration is claimed; rate-limit suppression, reporting cadence, and
idleness are distinguished (§5.1, §2.10); (5) a heartbeat hazard is closed — progress
suppression under coalescing skips the event INSERT and counter UPDATE but **never** the
heartbeat UPDATE, or suppressing workers would lose their leases (§5.1, §2.14). The
recommended policy is otherwise preserved (Option B; `JobProgress`-only coalescing;
≤1 emitted event per job per second; strong enforcement preferred; emitted events
durable; sequences only for emitted events; no mandatory final flush; no independent
counter-write path). The three E0-1 owner choices remain explicit in §5.1. The
architecture document was **not** modified; its §6.5 invariants are preserved and its
§6.6 questions remain unresolved. Baseline re-verified at revision time: git `main` @
`be8ff17` (`docs: refine P4e E0-1 coalescing recommendation (Revision 8, still open)`),
clean working tree, `HEAD == origin/main`. No Rust source, Python source, migration,
schema, infra, or owner-decision status changed; no recommendation became approved; E0
is not complete and E1/E3/E4/P4f are not authorized. The audit is recorded in §8
(Revision 9 verification entry).
**Revision 10:** 2026-12-28 — documentation-only final correction to the **E0-1 strong
rate-enforcement performance analysis**, resolving an inconsistency left by Revision 9:
its "small constant" scan-cost estimate for the lock-scoped rate-check query rested on
two assumptions the current design does not establish. **E0-1 remains OPEN; nothing is
approved.** Corrections: (1) **repeated cancellation requests are not bounded by the
documented contract** — §2.9/§2.14/§2.3 specify only the single cancel request, and
whether repeated requests while `cancel_requested` is already true emit another
`JobCancelRequested`, return an idempotent no-event response, or are rejected is
**unspecified** and must not be assumed idempotent; resolving it belongs to the still
open §5.6 cancellation-race E0 decision (E0-5 in the E0 assessment numbering), and it
directly bounds (or fails to bound) the rate-check query's scan length (§2.9, §2.3,
§2.14, §5.1, §5.6); (2) the attempt bound is restated precisely — `max_attempts` is a
**finite per-job configured limit** with a **recommended default of 3** and a possible
**per-job override**, with **no approved global upper bound** and the retry policy open
in §5.4, so the worst-case scan length scales with the job's configured attempt budget
rather than with the default (§5.1); (3) the index analysis is reassessed — the existing
`UNIQUE (job_id, sequence)` index serves the job lookup and descending-sequence
traversal but `event_type` requires a heap-fetch filter, and two future candidate shapes
(a partial `(job_id, sequence DESC) WHERE event_type = 'JobProgress'` index and a
composite `(job_id, event_type, sequence)` index) are conceptually compared **without
measured performance and without adoption**; any future index remains a separately
reviewed schema-design dependency under ADR-006 (§4.8(4) re-listing) (§5.1). The scan-cost
estimate now explicitly depends on three open items: E0-5 cancellation-event
idempotency/duplication semantics; the §5.4 retry-limit and per-job override policy; and
any future schema/index decision. The strong correctness guarantee is **not weakened**:
job-row lock before the rate check, server-side `clock_timestamp()` for comparison and
insertion, the ≤1 emitted `JobProgress` per job per second bound, no client-clock or
process-local authority, fencing and sequence allocation, heartbeat updates under
suppression, durability of emitted events, and the Revision 9 terminal-counter
semantics all stand. The three E0-1 owner choices are unchanged. Baseline re-verified at
revision time: git `main` @ `c4ace8f`
(`docs: audit P4e E0-1 rate enforcement and terminal counters (Revision 9, still open)`),
clean working tree, `HEAD == origin/main`. No Rust source, Python source, migration,
schema, infra, or owner-decision status changed; no recommendation became approved; E0
is not complete and E1/E3/E4/P4f are not authorized. The correction is recorded in §8
(Revision 10 verification entry).
**Revision 11:** 2026-12-28 — documentation-only conditional-finiteness correction to the
**E0-1 rate-check scan-cost analysis**, resolving the last logical inconsistency left by
Revision 10: §5.1's "What remains firm" paragraph still asserted that "the whole span is
finite for any finite configured `max_attempts`" while repeated cancellation events
remained potentially unbounded until the E0-5 decision. **E0-1 remains OPEN; nothing is
approved.** Correction: the complete-span finiteness claim is now explicitly conditional
on the two possible E0-5 outcomes — **(A)** if only the false→true cancellation
transition emits `JobCancelRequested`, cancellation events are bounded to at most one
per job and, with a finite configured `max_attempts`, the whole event span is finite
under the documented catalog; **(B)** if every accepted repeated request emits
`JobCancelRequested`, their count is not bounded by the current contract, a finite
`max_attempts` does not establish a finite upper bound for the complete event span, and
the query's worst-case scan length remains unbounded by the current documented contract.
Neither outcome is assumed; E0-5 and §5.4 remain undecided, idempotency is not assumed,
and the finite per-job configured `max_attempts` / recommended default of 3 / no
approved global upper bound distinction is preserved. A consistency audit found **no
other statement unconditionally claiming a bounded or finite complete scan span** while
repeated-cancellation behavior remains unresolved (§2.9, §2.3, §2.14, §5.6, and the
Revision 10 §8 entry already qualify it; the Revision 8/9 §8 records are historical and
already annotated). The recommended Option B policy, the ≤1 emitted `JobProgress` per
job per second bound, strong lock-scoped enforcement, `clock_timestamp()` semantics,
heartbeat updates under suppression, fencing and sequence allocation, terminal-counter
semantics, the existing index analysis, and the candidate index comparison are all
unchanged. Baseline re-verified at revision time: git `main` @ `7db1c00`
(`docs: qualify P4e E0-1 rate-check scan cost (Revision 10, still open)`), clean working
tree, `HEAD == origin/main`. No Rust source, Python source, migration, schema, infra, or
owner-decision status changed; no recommendation became approved; E0 is not complete and
E1/E3/E4/P4f are not authorized. The correction is recorded in §8 (Revision 11
verification entry).
**Revision 12:** 2026-12-28 — **E0-1 owner decision recorded.** The repository owner
**explicitly approved** the exact §5.1 recommendation (approval obtained directly from
the owner before this record was written; no approval was inferred from this document or
from any prior recommendation). Recorded decisions: (1) **Policy B** — producer-side
suppression of `JobProgress` only, maximum one emitted `JobProgress` per job per second;
(2) **strong lock-scoped durable rate enforcement** — job-row lock acquired before the
rate check, predicate evaluated and `created_at` written with `clock_timestamp()` after
lock acquisition, fencing/sequence/heartbeat guarantees preserved, no client clocks or
process-local throttles as enforcement authority; (3) **documented counter-staleness
behavior accepted** — no strict maximum staleness duration, run row authoritative,
worker-driven terminal transition commits final cumulative counters atomically with
terminal state and terminal event, no mandatory final flush. **E0-1 is therefore decided**
— recorded as an explicit decision record at the end of §5.1. The other seven E0
decisions (§5.2 retention, §5.3 payload cap, §5.4 retry policy, §5.6 cancellation race,
§5.7 idempotency scope, §5.12 outbox disposition, §5.13 gate strictness/deploy strategy)
remain **open** and **E0 is not complete**. This is a design decision only: it adds no
implementation authorization, no task (E1–E7), no migration or migration execution, no
schema/index change, no ADR-006 action, and no P4f work. The Revision 11 performance
qualifications are preserved unchanged — strong-enforcement correctness is independent of
query performance, the existing `UNIQUE (job_id, sequence)` scan cost is not benchmarked,
Policy B bounds the progress-event **emission rate** and not the total event-table size,
the E0-5 repeated-cancellation semantics and the §5.4 per-job attempt budget remain
undecided, and no future index is selected. Historical Revision 8–11 records are preserved
verbatim; their "E0-1 remains OPEN / nothing is approved" statements were accurate at
those revision dates. Baseline re-verified at revision time: git `main` @ `910369e`
(`docs: qualify P4e E0-1 conditional scan bound (Revision 11, still open)`), clean working
tree, `HEAD == origin/main`. No Rust source, Python source, migration, schema, infra, or
other owner-decision status changed; E0 is not complete and E1–E7/P4f are not authorized.
The decision is recorded in §5.1 (decision record; §2.3, §2.10, §2.14, §4.1, §5 intro,
§6.1 E0 row, and §7 checklist status lines updated) and verified in §8 (Revision 12
verification entry).
**Revision 13:** 2026-12-28 — documentation-only present-tense status consistency
correction following the Revision 12 E0-1 owner decision. The opening **Status** paragraph
was stale: it still said "no owner-decision status change was performed" and that every
Recommendation is non-binding without exception. It now precisely states: E0-1 (§5.1) is
explicitly decided and approved (Revision 12 decision record) and is the only approved
item; the other seven E0 decisions remain open; E0 is not complete; every other
Recommendation remains non-binding unless explicitly approved by the owner; no
implementation, migration creation/execution, schema/index change, or ADR-006 action is
authorized; E1–E7 and P4f remain unauthorized unless separately approved. The E0-1
decision authorizes no implementation. A present-tense consistency audit found no other
global status statement contradicting Revision 12: §6.3 ("this document does not
authorize … any owner-decision status change") remains accurate because the E0-1 approval
was made by the owner, not by this document; the legend, §7 authorization-act
distinction, and all historical Revision 2–12 records are unchanged and accurate. The
Revision 12 approval basis, the E0-1 decision record, the three approved E0-1 choices, the
seven open E0 decisions, the Revision 11 performance qualifications, and all technical
architecture/schema proposals are untouched. Baseline re-verified at revision time: git
`main` @ `def5bd2` (`docs: record approved P4e E0-1 owner decision (Revision 12)`), clean
working tree, `HEAD == origin/main`. No Rust source, Python source, migration, schema, or
infra changed; no other owner-decision status changed; E0 is not complete and E1–E7/P4f
are not authorized. The correction is recorded in §8 (Revision 13 verification entry).
**Baseline verified at original authoring time:** git `main` @ `2454d62` (`test: make
transport conformance cleanup failure-safe`), clean working tree, no untracked files,
`HEAD == origin/main`. §1's source facts were re-confirmed unchanged at `ceb74c4`
(`ceb74c4` is documentation-only; no `src/` file differs between `2454d62` and `ceb74c4`).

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
| Plan §5.4.1 constraint "existing synchronous behaviour remains available so current clients are not broken" | **Binding for P4e design** — §2.18 and §2.21 below preserve the synchronous path. |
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
| Asynchronous job operations on both transports | Absent; `POST .../index` is synchronous | §2.18, §2.21 |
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
| `sequence` | i64 | Monotonic per job, starting at 1; gapless **allocation**, never reused (retention may truncate a stored prefix — surfaced explicitly, §2.11/§2.13) |
| `occurred_at` | RFC 3339 UTC | When the event happened |
| `attempt` | u32 | Attempt that produced the event |
| `progress` | optional JSON object | Progress payload; never source content, never secrets |
| `traceparent` | optional string | W3C trace context, forwarded from the submitting request (§12.1 of the architecture doc) |

**Initial event catalog** (recommended; deliberately small; extension is additive):

| Event | Class | Emitted when |
| --- | --- | --- |
| `JobSubmitted` | durable | Submission accepted (new run row committed) |
| `JobStarted` | durable | Attempt claimed the job under a lease |
| `JobProgress` | coalescible **as approved by the E0-1 owner decision (2026-12-28, §5.1)**; no other catalog type is coalescible and future types require explicit classification | Worker reports file/chunk/vector counters |
| `JobAttemptFailed` | durable | An attempt failed and a retry will follow |
| `JobRecovered` | durable | An expired lease was reclaimed by recovery |
| `JobSucceeded` | durable (terminal) | Terminal success committed |
| `JobFailed` | durable (terminal) | Terminal failure committed |
| `JobCancelRequested` | durable | Cancellation requested while active. Emission semantics for **repeated** cancel requests (flag already true) are **not specified** — open §5.6 cancellation-race E0 decision (E0-5 in the E0 assessment numbering); this affects the §5.1 rate-check scan-cost estimate (§2.9) |
| `JobCancelled` | durable (terminal) | Terminal cancellation committed |

Terminal events (`JobSucceeded`, `JobFailed`, `JobCancelled`) are **always durable and
never coalesced or pruned ahead of the run's other terminal record** — this preserves
the architecture doc §6.6 invariant candidates. Events never carry credentials,
secrets, or source-file content (architecture §6.1).

**Event contract rules (recommended; binding on P4e implementers and P4f projections):**

1. **Closed catalog, additive extension.** `event_type` values come only from the catalog
   above. New event names may be added in later revisions, but an existing name's meaning
   never changes. Producers may only emit catalog names; a consumer must not assume any
   name outside the catalog it understands.
2. **Versioned, additive-only payloads — exact compatibility contract (clarified in
   Revision 3).** `schema_version` covers envelope + payload together, is a **single
   integer** starting at 1, and has **no minor component** — a separate minor version is
   *intentionally absent*: one integer plus the additive-only rule below is sufficient at
   current scale, and a minor version would make per-field presence guarantees ambiguous
   and grow the contract surface without benefit. The contract, stated precisely:
   - **Additive optional fields do NOT change `schema_version`.** Adding a new optional
     envelope or payload field is backward-compatible by construction: a reader that does
     not recognize the field ignores it and behaves identically. Readers **MUST** ignore
     unrecognized optional fields rather than reject the event.
   - **Removal, renaming, or reinterpretation of an existing field REQUIRES a
     `schema_version` bump** (plus a documented migration note). A reader that receives a
     `schema_version` higher than the one it implements **MUST skip the event** (not fail),
     because it cannot know the contract of a field that was removed or redefined.
   - **Unknown `event_type` values are skipped, never failed on** — the same
     forward-compatibility requirement, since P4f subscribers outlive individual server
     revisions. Producers only emit catalog names (rule 1); consumers treat any name they
     do not implement as ignorable.
   - The version is **transport-independent**: no HTTP/gRPC/Redis-specific versioning, and
     no version field is added beyond `schema_version` (constraint §3.8).
3. **Required vs optional envelope fields.** Required: `event_type`, `schema_version`,
   `job_id`, `sequence`, `occurred_at`, `attempt`. Optional: `progress`, `traceparent`.
   A consumer may rely on required fields being present and correctly typed in every
   stored event row.
4. **Payload cap.** Each event payload is capped at 4 KB (recommended; §5.3). Exceeding
   it is an `InvalidInput`-class producer error, never silent truncation. Large detail
   belongs in run-row counters, not JSON.
5. **No transport types.** The envelope and payloads contain only primitive/serde types
   (constraint §3.8): no Axum/Tonic/ prost types, no `Vec<u8>` binary blobs, no secrets,
   no source content.
6. **Event attribution.** Every event records the `attempt` that produced it. Events
   emitted by a recovering sweeper (not the owning worker) record the attempt they
   *describe* — see the attempt-counting contract in §2.8.2.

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
| `attempt`, `max_attempts` | Bounded retries (attempt incremented only at claim, §2.8.2) |
| `next_attempt_at` | Retry-backoff eligibility gate; claim refuses future values (§2.7, §2.8.7) |
| `cancel_requested` | Boolean; distinct from terminal `status` (§2.9) |
| `deadline_at` | Per-job wall-clock bound (architecture §8.4) |
| `traceparent` | Inherited from submitting request |
| `idempotency_key` (+ partial unique index) | Optional client-supplied key (§2.6; open, §5.7) |
| `last_sequence` | Last committed event sequence for the job (denormalized to make sequence assignment cheap and lock-scoped) |

Job state remains the existing five-value `status` vocabulary (`pending, running,
succeeded, failed, cancelled`) — **no new status values**. The application transition
table gains exactly **one new edge**: `running → pending` (retry re-queue), required
because a bounded-retry design must return a failed attempt to the queue. This was
previously described here as "no state-machine change", which contradicted §2.5 and the
E3 task; that claim is **corrected**. The correction is an application-code change in
`src/runs.rs` (the transition map at `src/runs.rs:29-35`), not a schema change: the
`ck_indexing_runs_status` CHECK enumerates status *values*, not transitions, so it needs
no modification (§4.1). `invalid_run_transition` semantics and both transports' existing
projections stay exact for every transition that exists today; the only behavioral delta
is that `running → pending` stops being rejected.

### 2.5 Job lifecycle

```text
  (submit)          (claim)                (complete)
pending ──────▶ running ─────────────▶ succeeded
   │  ▲            │  ▲   ▲  (retry after attempt failure / lease expiry:
   │  │            │  │  │      running → pending, attempt unchanged,
   │  │            │  │  │      JobAttemptFailed or JobRecovered)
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

**Complete P4e transition table (recommended; supersedes the partial sketch above):**

| From | To | Trigger | Attempt effect | Lease effect | Event |
| --- | --- | --- | --- | --- | --- |
| `pending` | `running` | Worker claim (§2.7) | `attempt + 1` (sole increment site) | lease acquired (`worker_id`, `lease_epoch+1`, `leased_at`, `lease_expires_at`) | `JobStarted` |
| `pending` | `cancelled` | Cancel operation before any claim | none | cleared | `JobCancelled` |
| `pending` | `failed` | Non-retryable rejection at claim-adjacent validation, or operator action | none | cleared | `JobFailed` |
| `running` | `succeeded` | Worker commits terminal success (fenced, cancel-checked) | none | cleared | `JobSucceeded` |
| `running` | `failed` | Non-retryable failure, or retryable failure with `attempt >= max_attempts` (fenced) | none | cleared | `JobFailed` |
| `running` | `cancelled` | Worker observes `cancel_requested` at a batch boundary (fenced) | none | cleared | `JobCancelled` |
| `running` | `pending` | **NEW** — retryable failure with attempts remaining, or lease-expiry recovery (§2.8) | none (re-queue never increments) | cleared (`worker_id`, `leased_at`, `lease_expires_at`, `last_heartbeat_at` set NULL; `lease_epoch` **kept** for fencing history); `next_attempt_at` set per backoff (§2.8.7) | `JobAttemptFailed` (worker-observed failure) or `JobRecovered` (sweeper-observed expiry) — never both (§2.8.3) |
| `succeeded` / `failed` / `cancelled` | *(nothing)* | Terminal statuses admit nothing | — | — | — |

**Invariants (each enforced by a conditional UPDATE, never by read-then-write):**

1. Every transition is a single fenced conditional UPDATE — `UPDATE ... WHERE id = $job
   AND status = $expected AND worker_id = $w AND lease_epoch = $e AND lease_expires_at >
   clock_timestamp()` for worker-driven transitions — so a stale or duplicate actor matches
   zero rows and emits nothing (§2.8.3, §2.14). The `lease_expires_at > clock_timestamp()`
   predicate is the **strict-expiry fence** chosen in Revision 3: a worker whose lease has
   expired matches zero rows *even if the sweeper has not yet run*, so it can neither renew
   its lease, re-queue, nor commit a terminal state after losing ownership. `clock_timestamp()`
   (real time at statement execution) is used rather than `now()` (the transaction-start
   timestamp) so a transaction that begins while the lease is still valid and commits after
    it expires cannot extend validity with a stale timestamp (§2.8.1). **Revision 4
    clarification:** the predicate is evaluated at the *statement-execution instant* — it
    linearizes the **admission** of a statement, not the **completion** of admitted ones. A
    transaction admitted while the lease is valid may COMMIT after `lease_expires_at` passes;
    that is not a strict-expiry violation. PostgreSQL provides no commit-time re-evaluation
    of the predicate, and none is claimed; every subsequent statement of the transaction
    rechecks and matches zero rows, and late-committed chunk rows are deterministically
    removed by reclaim cleanup (§2.8.7). The full admission-vs-completion semantics are
    specified in §2.8.1 and tested in §4.7 item 7. The current
   `transition()` in `src/runs.rs` is read-then-unconditional-UPDATE; P4e replaces that
   pattern in the job paths. **PostgreSQL chunk writes are not transitions** — they write a
   second table and are fenced by the separate `SELECT … FOR UPDATE` mechanism of §2.20/§4.3,
   not by this conditional UPDATE; an unlocked SELECT is never a fence.
2. **Only the claim increments `attempt`.** Re-queue (`running → pending`) and recovery
   never increment it (§2.8.2). `max_attempts` is therefore an upper bound on the number
   of *claims*, checked at the two decision points that would otherwise exceed it: the
   retryable-failure re-queue and the terminal-failure decision.
3. A stale worker cannot re-queue its own attempt: the re-queue UPDATE is fenced on
   `(worker_id, lease_epoch)`, `status = 'running'`, **and** `lease_expires_at >
   clock_timestamp()` (invariant 1); once the lease is stolen or expired, the stale
   worker's fence fails and it can only observe, never write.
4. `uq_indexing_runs_active` (partial unique on `(repository_id, branch_id)` where
   status in `('pending','running')`) is **not modified** and keeps its guarantee across
   retries: `running → pending` moves the row between two statuses that are *both inside*
   the partial index, so the row occupies the same uniqueness slot before and after the
   re-queue. No second concurrent run can be created for the same branch while a retried
   job exists, and the re-queue itself can never violate the constraint.
5. No schema CHECK change is needed for the new edge: `ck_indexing_runs_status`
   enumerates status values, not transitions (§4.1).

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

- A **WorkerPool** runs `INDEXING_WORKERS` (the **existing** settings key, verified in
  `src/config.rs`: default 1, range-validated 1–64 at load; `compose.yaml` sets 1)
  in-process Tokio tasks. P4e **reuses this key and introduces no new worker-count
  configuration** — the existing key already provides the validated bound, so a separate
  `CORE_INDEXING_WORKERS`-style key would duplicate it. Concurrency is bounded by this
  validated configuration, never by request arrival (architecture §8.3).
- Claim protocol (single statement, safe under multiple workers):

  ```sql
  UPDATE indexing_runs
     SET status='running', worker_id=$w, lease_epoch=lease_epoch+1,
         leased_at=clock_timestamp(), lease_expires_at=clock_timestamp()+$lease,
         last_heartbeat_at=clock_timestamp(), next_attempt_at=NULL,
         attempt=attempt+1, started_at=COALESCE(started_at, now())
    WHERE id = (
      SELECT id FROM indexing_runs
       WHERE status='pending'
         AND (next_attempt_at IS NULL OR next_attempt_at <= now())
       ORDER BY created_at
       FOR UPDATE SKIP LOCKED
       LIMIT 1)
  RETURNING *;
  ```

  followed by the `JobStarted` event insert **in the same transaction** (§2.14). Four
  properties of this statement are load-bearing — the first corrected in Revision 3, the
  rest in Revision 2:

  - **Lease time uses `clock_timestamp()`, not `now()` (Revision 3).** Every *lease*
    column (`leased_at`, `lease_expires_at`, `last_heartbeat_at`) is computed with
    `clock_timestamp()`, the real time at statement execution. `now()` freezes to the
    transaction-start timestamp for the whole transaction: a claim transaction that
    begins while a *previous* lease is still valid and commits after it expired would
    compute an expiry timestamp that under-counts elapsed wall time, and — more
    importantly — every *validity check* of the form `lease_expires_at > now()` (§2.8.1,
    §2.8.3, §2.8.6) would accept a transaction that started before expiry and commits
    after it. All lease-validity comparisons in P4e therefore use `clock_timestamp()` on
    both sides. Deliberately **not** changed: the `next_attempt_at` eligibility predicate
    and `started_at` above keep `now()`, because they are scheduling/observability values,
    not lease-validity decisions — eligibility is checked once inside a `FOR UPDATE SKIP
    LOCKED` claim and cannot be extended by a stale timestamp in any harmful way.

  - **Backoff predicate.** Eligibility is gated on `next_attempt_at` (§2.8.7), *not* on
    lease columns. The earlier draft reused `lease_expires_at < now()` as the
    not-yet-eligible test, which conflated "lease expired" with "backoff elapsed" and
    would let a freshly re-queued job be re-claimed immediately, defeating backoff. The
    lease predicate is removed: every transition into `pending` (§2.5) clears the lease
    columns, so a `pending` row's lease fields are always NULL and carry no eligibility
    information.
  - **Sole attempt increment.** `attempt=attempt+1` appears here and *only* here. The
    recovery sweep and the retry re-queue do **not** increment (§2.8.2); they only move
    the row and set `next_attempt_at`.
  - **`FOR UPDATE SKIP LOCKED`** on the inner select keeps concurrent claims from
    contending on the same row; the outer UPDATE is the fence (a second worker's claim of
    the same id would match zero rows because `status` is no longer `'pending'`).
- The existing `IndexingOptions` per-batch semaphore stays the intra-job bound; the
  worker pool is the inter-job bound. Pipeline staging (discovery/embed/persist overlap
  across jobs) is **deferred** — plan §5.4.1 lists it as the target shape, but P4e's
  acceptance is durable lifecycle, not throughput.
- The worker observes `cancel_requested` at batch boundaries (between semaphore
  acquisitions), not mid-batch, so cancellation is prompt-but-graceful.

### 2.8 Leases, heartbeats, retries, crash recovery (§2 topic 8)

Revision 2 rewrites this section to remove an attempt-counting double-increment, to make
the retry/recovery behavior exhaustive and mutually exclusive, and to point at the
fencing analysis. Revision 3 tightens the lease-expiration semantics (§2.8.1), the
reclaim/validity predicates (§2.8.3, §2.8.6), and the epoch-vs-expiry distinction
(§2.8.5). Sub-parts are labeled 2.8.1–2.8.7.

#### 2.8.1 Lease and heartbeat

- **Lease.** On claim, `lease_expires_at = clock_timestamp() + CORE_JOB_LEASE_SECONDS`
  (recommended default 120s; implementation default under the §5.5 disposition policy,
  Revision 4). `leased_at` and `last_heartbeat_at` are set
  at claim. Both timestamps use `clock_timestamp()` (real time), not `now()`
  (transaction-start time) — see §2.7 for why this matters.
- **Strict-expiry policy (chosen in Revision 3).** A lease is valid if and only if
  `lease_expires_at > clock_timestamp()` at the instant the statement executes. Ownership
  is therefore void the moment `lease_expires_at` passes, **independent of whether the
  sweeper has run**. Concretely:
  - An expired lease **cannot be renewed by its former owner**: the renewal/progress/
    heartbeat UPDATE carries `AND lease_expires_at > clock_timestamp()` (§2.8.3) and
    matches zero rows once the lease has expired, so the former worker stops rather than
    reviving its own lease.
  - Progress, heartbeat, terminal, and retry transitions are all rejected for an expired
    lease by the same predicate — expiry is a *write fence*, not merely a recovery hint.
  - The **sweeper reclaims** expired leases per §2.8.6 (re-queue or terminal `failed`),
    but reclamation is the *only* path back to `pending`; the former owner can never
    regain ownership, even if the sweeper is delayed, because every write it attempts
    fails the validity predicate.
  - **Rejected alternative:** *reclaimer-based expiry* — lease stays "valid" until the
    sweeper reclaims it, so a stale worker may keep writing between expiry and sweep.
    That policy grants writes by default and makes correctness depend on sweeper liveness;
    it is rejected. Under strict expiry, correctness depends only on the lease timestamp
    and the sweeper affects *latency of recovery*, not *safety*.
- **Linearization semantics of strict expiry (specified in Revision 4).** The
    lease-validity decision of any statement is made **at the instant that statement
    executes** — `clock_timestamp()` is evaluated when the statement runs, under whatever
    lock the statement holds. Two consequences must be stated precisely, because
    PostgreSQL has **no mechanism to evaluate a lease predicate at the moment of
    COMMIT** and this document does not claim one:
    - **Admission, not completion, is fenced.** A transaction that is *admitted* — a
      conditional UPDATE matching rows, or a `SELECT … FOR UPDATE` verification that
      passes (§2.20) — while the lease is valid may *complete* after `lease_expires_at`
      has passed, and its writes commit. That is not a violation of the strict-expiry
      contract: the contract bounds **which actors may be admitted**, not when admitted
      work finishes. A single SQL statement executes atomically with respect to the row
      lock it holds; there is no second evaluation point between execution and commit.
    - **No subsequent admission is possible on the expired lease.** Every *later*
      statement by the former owner — heartbeat, progress, terminal, re-queue, or the next
      chunk-write verification — re-evaluates `lease_expires_at > clock_timestamp()` at
      its own execution instant and matches zero rows / rolls back. The expired worker can
      therefore never be admitted again, regardless of when it wakes.
    - **The row lock serializes admission against reclaim.** While an admitted transaction
      holds the job row lock, a concurrent sweeper reclaim UPDATE on the same row blocks
      until commit/rollback (§2.20), so the sweeper cannot interleave with an in-flight
      admitted transaction; and any chunk rows such a transaction commits are attributable
      to that attempt and are removed by the reclaim cleanup (§2.8.7). The PostgreSQL
      ownership invariant — *only an actor whose lease is valid at its statement-execution
      instant is admitted, and reclaim cannot overtake admitted work* — is therefore
      preserved without needing a commit-time check.
- **Heartbeat.** Every `CORE_JOB_HEARTBEAT_SECONDS` (recommended 30s) the worker extends
  the lease **and** commits any accumulated progress in one fenced transaction; a progress
  update doubles as a heartbeat, so an active worker need not do two writes. The heartbeat
  UPDATE is fenced on `(job_id, worker_id, lease_epoch, status='running')` **and** on
  `lease_expires_at > clock_timestamp()` (§2.8.3, §2.8.5); a zero-row match means the lease
  was lost — whether stolen or expired — and the worker stops. Heartbeats and chunk-write
  transactions are distinct operations: a chunk-write transaction does **not** renew the
  lease (§2.20); renewal stays a separate periodic fenced UPDATE.
- **Lease expiry is the recovery trigger, not the failure trigger.** A worker that is
  merely slow (not dead) keeps heartbeating and is never reclaimed. Only a *missed
  heartbeat past `lease_expires_at`* makes the row recoverable (§2.8.6) — and at that
  instant the worker's own writes are already fenced out (§2.8.3), before any sweep occurs.

#### 2.8.2 Attempt-counting contract (corrected)

The Revision 1 text incremented `attempt` in **both** the claim statement and the recovery
sweep, which double-counts a single logical execution and can exhaust `max_attempts`
before the job ever runs its allowed number of times. The corrected contract:

- `attempt` starts at **0** on submission.
- **The claim is the sole increment site** (§2.7). Entering `running` means "this is
  attempt *N*", where *N* is the value just written.
- **Re-queue (`running → pending`) never increments.** A retryable failure returns the
  row to `pending` with the *same* `attempt` value; the next claim will increment it.
- **Recovery never increments.** A lease-expiry reclaim moves `running → pending` (or to
  terminal `failed`) without touching `attempt`; the next claim increments it.
- Therefore **`max_attempts` is an upper bound on the number of claims**, i.e. the number
  of times the job body actually executes. The bound is checked at exactly two decision
  points, both *before* committing a transition:
  1. the retryable-failure re-queue: re-queue only if `attempt < max_attempts`, else
     commit terminal `failed`;
  2. the terminal-failure decision for a non-retryable failure: always terminal regardless
     of `attempt`.
- **Events report the claim attempt.** Every event's `attempt` field is the value of the
  run row's `attempt` column at the time the event is emitted. A `JobStarted` emitted by a
  claim records the just-incremented attempt. A `JobAttemptFailed` emitted by the failing
  worker records the attempt that failed. A `JobRecovered` emitted by a sweeper records
  the attempt it *interrupts* (the current `attempt` value), because the sweeper does not
  own an attempt of its own.

Worked examples (`max_attempts = 3`):

| Scenario | `attempt` trace | Claims executed | Terminal |
| --- | --- | --- | --- |
| Succeeds first try | `0 →(claim)→ 1 →(success)→ 1` | 1 | `succeeded` |
| Fails retryably twice, then succeeds | `0 →1 →(requeue)→ 1 →2 →(requeue)→ 2 →3 →(success)→ 3` | 3 | `succeeded` |
| Fails retryably every time | `0 →1 →2 →3 →(requeue refused: 3 ≥ 3)→ 3` | 3 | `failed` |
| Crashes once (lease expiry), then succeeds | `0 →1 →(recover, stays 1)→ 1 →2 →(success)→ 2` | 2 | `succeeded` |

In every row the increment happens only on a claim; re-queue and recovery leaves `attempt`
unchanged. In the third row the re-queue decision sees `attempt (3) >= max_attempts (3)`
and commits terminal `failed` instead of re-queueing, so the job body executes at most 3
times.

#### 2.8.3 Retry and recovery behavior (exhaustive, mutually exclusive)

Each case below is a distinct transition; the event each case emits is chosen so that
**no two cases can emit for the same logical failure**. The key exclusivity rule: a
*worker-observed* failure emits `JobAttemptFailed`; a *sweeper-observed* lease expiry
emits `JobRecovered`; and because a stale worker that lost its lease emits **nothing**
(§2.8.5), `JobAttemptFailed` and `JobRecovered` are mutually exclusive for any given
attempt — the loser of the fencing race is silent.

| # | Case | State transition | `attempt` | Lease columns | Event emitted | Next eligibility |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | Retryable failure, attempts remain | `running → pending` (worker, fenced) | unchanged | cleared; `next_attempt_at` set | `JobAttemptFailed` (attempt=N) | `now() + backoff(N)` (§2.8.7) |
| 2 | Non-retryable failure | `running → failed` (worker, fenced) | unchanged | cleared | `JobFailed` (attempt=N) | terminal |
| 3 | Retryable failure, `attempt >= max_attempts` | `running → failed` (worker, fenced) | unchanged | cleared | `JobFailed` (attempt=N) | terminal |
| 4 | Worker crash / process exit mid-run | *(no worker write)* — row stays `running` with stale lease | unchanged | stale until swept | *(none yet)* | recovery sweep (§2.8.6) reclaims |
| 5 | Lease expires (heartbeat missed) | `running → pending` (sweeper, fenced on expired lease) | unchanged | cleared; `next_attempt_at` set | `JobRecovered` (attempt=N, the interrupted attempt) | `now() + backoff(N)` |
| 6 | Lease expires **and** `attempt >= max_attempts` | `running → failed` (sweeper) | unchanged | cleared | `JobFailed` (attempt=N) | terminal |
| 7 | Stale worker wakes after its lease was stolen/expired | *(no write — fence fails)* | unchanged | — | **none** | — |

Case 7 is the dual-worker hazard closed: once case 5 has reclaimed the row (bumping
`lease_epoch` on the *next* claim, and clearing this worker's `worker_id`), the stale
worker's next fenced UPDATE matches zero rows, so it can neither re-queue nor emit a
competing `JobAttemptFailed`. Only the sweeper's `JobRecovered` is recorded.

**Fencing mechanics** (why a stale worker is silent): every worker write — progress,
heartbeat, terminal, re-queue — carries `WHERE id=$job AND worker_id=$w AND
lease_epoch=$e AND status='running' AND lease_expires_at > clock_timestamp()` (Revision
3: the validity predicate makes *expiry* a fence, not just a generation change). A
zero-row match is treated as *fatal for that attempt*: the worker emits nothing further
and returns; the job is either already re-leased or awaiting recovery. Note what the two
predicates fence independently: `worker_id`/`lease_epoch` fence the **generation** (who
owns this lease), `lease_expires_at > clock_timestamp()` fences the **clock** (whether the
generation is still within its validity window); a write needs both (§2.8.5). The
sweeper's reclaim UPDATE is predicated on the complement —
`status='running' AND lease_expires_at <= clock_timestamp()` (§2.8.6) — and never on
`worker_id`, because the dead worker cannot predicate for itself; clearing the lease
columns and status in the same UPDATE is what prevents double-reclaim. See §2.20 for the
full fencing analysis including the chunk-write and Qdrant boundaries.

#### 2.8.4 Event-ownership rules

- A **worker** owns events for the attempt it currently holds the lease for: `JobStarted`
  (at claim), `JobProgress`, `JobAttemptFailed` (retryable failure it observed), and the
  terminal `JobSucceeded`/`JobFailed`/`JobCancelled` it commits.
- A **sweeper** (recovery) owns `JobRecovered` and the terminal `JobFailed` it commits
  when an expired lease is reclaimed with no attempts remaining.
- **Nobody** owns events for an attempt whose lease was lost: the losing worker is fenced
  out and emits nothing (§2.8.3 case 7). This is what makes `JobAttemptFailed` and
  `JobRecovered` mutually exclusive per attempt.
- The **cancel operation** (a request handler, not a worker) owns `JobCancelRequested`
  and, if it commits the terminal transition itself on an already-`pending`/`running` row
  per §2.9, `JobCancelled`.

#### 2.8.5 Fencing token and epoch semantics

`lease_epoch` is a monotonic counter on the run row, incremented **only on claim**
(`lease_epoch = lease_epoch + 1` in §2.7). It is never reset by re-queue or recovery, so
it strictly increases across the job's lifetime and uniquely identifies each lease
generation. A worker holds `(worker_id, lease_epoch)` for exactly one generation; any
write bearing an older epoch is stale. The epoch is *not* written into event payloads or
into the vector store (§2.20) — it is a database-side fencing token only.

**Generation fencing vs expiry fencing (clarified in Revision 3).** `lease_epoch` fences
*generations*: it detects that ownership moved to another lease generation (a new claim).
It does **not** detect that the current generation's *time window* has lapsed — a worker
holding the latest epoch whose lease simply expired un-renewed would still pass an
epoch-only check until the next claim bumped the counter. That gap is closed by the
separate validity predicate `lease_expires_at > clock_timestamp()` carried on every
worker write (§2.8.1, §2.8.3). Both are required: the epoch alone misses un-reclaimed
expiry; the timestamp alone would not distinguish "my lease, still valid" from "my old
lease, superseded by a new claim with a fresh window." Together they fence both failure
modes, and the epoch's monotonicity additionally guarantees the sweeper's reclaim and a
concurrent new claim cannot both succeed on the same generation.

#### 2.8.6 Recovery triggers

1. **Startup sweep** — at process boot, every `running` row whose
   `lease_expires_at <= clock_timestamp()` is reclaimed per §2.8.3 cases 5/6 (re-queue
   with `JobRecovered`, or terminal `failed` with `JobFailed` if no attempts remain). This
   catches work orphaned by a process restart.
2. **Periodic sweeper** — a low-frequency Tokio task (recommended every 30s; implementation
   default under the §5.5 disposition policy, Revision 4) re-checks `running` rows with
   expired leases while the process runs. This catches a worker *task* that died (panic,
   cancellation) without the process exiting, and a worker whose heartbeat stopped but whose
   process lives.

Both triggers use the same fenced reclaim UPDATE —
`UPDATE ... SET status=..., lease columns cleared, next_attempt_at set WHERE id=$job AND
status='running' AND lease_expires_at <= clock_timestamp()` (Revision 3: `clock_timestamp()`,
not `now()`; predicate on expiry only, never on `worker_id`/`lease_epoch`, since the dead
worker cannot predicate for itself) — so they cannot double-recover a row: the first
reclaim clears the lease columns and changes `status`, so a second sweep sees no matching
`running`+expired-lease row. Under the strict-expiry policy (§2.8.1) the sweeper's role is
**recovery latency, not safety**: the moment a lease expires, the former worker's writes
are already fenced out by its own validity predicate, so a delayed sweep cannot let a
stale worker act — it can only delay the row's return to `pending`/terminal state.

#### 2.8.7 Retry policy, backoff, and re-execution safety

- **Bounded retries.** `max_attempts` (recommended default 3; **open**, §5.4) bounds the
  number of *claims* (§2.8.2). Only retryable failure classes are retried; classification
  is **open** (§5.4) and — per the Revision 5 refinement — is a SQLSTATE-aware
  whitelist: embedding/vector-provider transient unavailability and connection-level
  PostgreSQL failures (SQLSTATE class `08`, `40001`, `40P01`) are retryable candidates;
  invalid input, identity errors, and deterministic constraint/data errors are not.
  Connection-level class `08` failures are retryable **only under the §5.4
  uncertain-outcome protocol** (Revision 6): a connection failure after COMMIT was sent
  does not prove rollback, so re-queue requires fresh-connection reconciliation against
  durable evidence — never a blind retry.
- **Backoff via `next_attempt_at`.** A retryable re-queue sets
  `next_attempt_at = now() + backoff(attempt)`, recommended exponential
  `BASE × 2^(attempt-1)` with `BASE = 30s` capped at `CAP = 10m` (**open**, §5.4). The
  claim predicate (§2.7) refuses any `pending` row whose `next_attempt_at` is in the
  future, so backoff is enforced by the database, not by worker sleep. **Reusing
  `lease_expires_at` for backoff is rejected**: it would conflate "lease expired" (a
  recovery signal) with "not yet eligible" (a scheduling signal) and reintroduce the
  double-meaning bug this revision removes. `next_attempt_at` is a dedicated column
  (§4.1).
- **Re-execution safety (corrected).** Revision 1 claimed re-execution was idempotent
  "because UUIDv7 chunk ids make re-transfer idempotent". That is **false**: chunk ids are
  random UUIDv7 generated per insert (`src/chunks.rs:165`), and
  `uq_code_chunks_run_ordinal` is unique on `(run_id, ordinal)`, so a naive re-run that
  re-inserted the same ordinals under the same `run_id` would collide. The corrected
  re-execution protocol is:
  1. On reclaim of a partially-completed attempt, the new attempt first **deletes the
     prior attempt's chunk rows for this `run_id`** (`DELETE FROM code_chunks WHERE
     run_id = $job`) and the corresponding Qdrant points (resolved from the rows about to
     be deleted, before deletion), so the run starts from a clean chunk set; then
  2. re-runs discovery → chunk → persist → embed/upsert from the repository's current
     checkout.

  This is safe because a run's chunks are wholly owned by that `run_id`; deleting and
  re-inserting them under the same run never touches another run's data. The
  PostgreSQL-first write order is preserved, so a crash between chunk-commit and
  vector-sync still leaves committed rows for reconciliation (§2.16).

- **Qdrant boundary of cleanup and re-execution (specified in Revision 3).** The reclaim
  cleanup deletes Qdrant points by resolving point ids from the PostgreSQL-recorded
  `code_chunks.id` rows *before* deleting those rows — never by scanning Qdrant — so
  cleanup can only ever touch points this run actually recorded. Two residual windows
  remain and are **acknowledged, not closed**:
  1. **In-flight stale upsert.** A reclaimed attempt's worker may have a batch mid-flight
     (embed or Qdrant upsert in progress) when the lease expires. No transactional
     fencing is possible between the PostgreSQL lease check and the Qdrant upsert (they
     are different systems; §2.20). Such an upsert may therefore complete *after* cleanup
     has deleted the run's points, recreating an orphan point. The in-flight window is
     bounded per worker task by the existing per-batch semaphore (§2.7): with the
     recommended default of 1 in-flight batch per worker, at most one stale upsert per
     reclaimed attempt can land late (generally: batch concurrency × `INDEXING_WORKERS`).
     An **optional** pre-upsert lease re-check narrows this window but does not close it,
     and correctness does **not** depend on it.
  2. **Crash between row-delete and point-delete.** Leaves recorded points undeleted.
  In both cases the residual point is a §7.6-true orphan — its id is not in the run's
  expected chunk set, it has no `code_chunks` row, and its payload scope matches the run —
  handled by the future reconciliation stage, not by P4e (§2.20). P4e does **not** claim
  complete Qdrant fencing; the guarantee is: cleanup is precise (id-resolved from
  PostgreSQL), late writes are bounded (semaphore), and residuals are identifiable and
  reconcilable.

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

**Repeated cancel requests (unspecified — audit recorded in Revision 10).** The
description above does not define what a cancel request does when `cancel_requested` is
**already true**: whether a repeated request emits another `JobCancelRequested` event,
returns an idempotent response without another event, or is rejected is not specified
anywhere in this document — the §2.3 catalog row, the §2.14 "Cancel request" row, and
§5.6 all describe the single-request case only, and idempotency **must not be assumed**
without evidence. Resolving it is part of the still-open §5.6 cancellation-race E0
decision (E0-5 in the E0 assessment numbering), and it directly affects the §5.1
rate-check query's scan-cost estimate: only a documented false→true emission rule would
bound `JobCancelRequested` to at most one event per job; if repeated accepted requests
each emit an event, their number between emitted `JobProgress` events is not bounded by
the current catalog. No repeated-request behavior is decided here (§5.1, §5.6).

**Cancellation fencing boundaries (clarified in Revision 3).** Two paths can commit the
terminal `cancelled` state, and their fencing differs deliberately:

- The **worker-driven** path — the worker observes `cancel_requested` at a batch boundary
  and commits `running → cancelled` — is fully lease-fenced: it carries the same
  `(worker_id, lease_epoch, status='running', lease_expires_at > clock_timestamp())`
  predicate as every other worker write (§2.8.3), so a stale or expired worker cannot
  commit a cancellation.
- The **request-handler** path — the cancel operation committing the terminal transition
  directly on a `pending`/`running` row — is **not** lease-fenced. It is authorized by the
  authenticated cancel request rather than by lease ownership, and it is safe without a
  lease check because terminal-wins plus the conditional status check guarantee at most
  one terminal outcome per run: whichever path commits first wins, and the other's
  conditional UPDATE matches zero rows.

Both paths converge on the same terminal-wins invariant (§5.6); the difference is only
*which authority* admits the write (lease vs. request), and neither path can produce two
terminal outcomes.

### 2.10 Durable progress reporting (§2 topic 10)

Progress is committed to PostgreSQL, never only to a channel: counter columns on the run
row (`files_indexed`, `chunks_total` already exist) are updated in the same transaction
as the `JobProgress` event (§2.14). A client that never subscribes can still poll run
state and get accurate counters — this satisfies plan §5.4.1 "observable through the same
operational surface". Whether `JobProgress` events may be coalesced is **open** (§5.1);
under the §5.1 policy (approved by the E0-1 owner decision, 2026-12-28), counters are committed **only
in transactions that also emit a catalog event** (an emitted `JobProgress` or a terminal
event), and may therefore be **stale between emitted events** — no strict maximum
staleness duration is claimed; §5.1 distinguishes rate-limit suppression, reporting
cadence, and idleness as distinct causes. The durable run row remains authoritative for
the latest committed counters, and no independent counter-write path exists. The fenced
terminal transaction commits the final cumulative counters together with the terminal
state and the terminal event (worker-driven path; the request-handler cancel path leaves
counters unchanged) — §5.1 terminal semantics.

### 2.11 Event sequence numbers and ordering (§2 topic 11)

- Per job: `sequence` starts at 1 and **allocation** increases by exactly 1 — enforced by
  assignment inside the job row's lock:

  ```sql
  SELECT last_sequence + 1 FROM indexing_runs WHERE id = $job FOR UPDATE;
  -- then INSERT INTO job_events (job_id, sequence, ...) VALUES ($job, $seq, ...);
  -- then UPDATE indexing_runs SET last_sequence = $seq WHERE id = $job;
  ```

  All event inserts for a job occur in transactions that hold the job row lock, so
  sequences are allocated gaplessly and monotonically without a global sequence generator.
- **Gapless *allocation* is not the same as gapless *storage*.** Revision 1 said "no
  gaps" without qualification, which collided with the retention/pruning design (§2.13,
  §5.2): pruning deletes old event *rows*, so a client replaying an old cursor can observe
  a gap between the lowest retained sequence and the next. The corrected guarantee is:
  - **Allocation** is gapless and never reuses a sequence number, for the lifetime of the
    job row. `last_sequence` only ever increases; a pruned sequence is never reissued.
  - **Storage** may have a truncated *prefix* after retention pruning. The server exposes
    `earliest_retained_sequence` (and `next_sequence` / a truncated flag) on the run/event
    read path so a client can tell "you are behind retention" from "events were skipped".
  - A replay whose cursor is below `earliest_retained_sequence` receives the explicit
    `events_retention_truncated` error carrying that sequence (§4.6, §5.8), never a silent
    partial result.
- Global (BIGSERIAL-style) event ids are **rejected**: they create gaps across jobs and
  make "replay everything after cursor N" ill-defined per job. The event row still gets
  a UUIDv7 primary key (ADR-003) for cross-store identity; ordering uses `(job_id,
  sequence)`.
- **At-least-once** is the delivery contract; **exactly-once is not claimed** (approved
  direction, architecture §6.5). Duplicates are expected at the subscriber edge and
  deduplicated by `(job_id, sequence)`. Because sequence numbers are never reused,
  `(job_id, sequence)` is a stable dedup key even across retries and recovery.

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
  terminal state.
- **Run row is the source of truth for state.** Because the run row (`indexing_runs`)
  carries `status`, counters, `attempt`, and `last_sequence`, a job's authoritative state
  is recoverable even if *all* of its events are pruned. Event history is an audit/replay
  overlay, not the state store; pruning can therefore never make a job's state ambiguous.
- **Terminal events: retained (recommended).** The recommended retention policy (§5.2,
  §4.6) keeps each run's terminal event (`JobSucceeded`/`JobFailed`/`JobCancelled`) for at
  least as long as the run row, so the final outcome is always auditable alongside the
  state. Non-terminal classes are pruned **only if explicitly allowlisted** under the
  §5.2 prunable allowlist (Revision 6; recommended: `JobProgress` only) within the
  configured window — every other class, including any non-allowlisted non-terminal class
  and any future type, is retained by default. Whether terminal events are retained
  *forever* or under the same window is part of the §5.2 decision; the recommendation is
  to retain them with the run row.
- **Behavior when all events are pruned.** A replay request with any cursor returns
  `events_retention_truncated` (or an empty result with the truncation flag set), and the
  client resyncs from the run row's current state and counters. No component infers state
  from the absence of events.
- Replay read path: `SELECT ... WHERE job_id=$j AND sequence>$cursor ORDER BY sequence`
  — served in P4e by a bounded unary polling operation, and in P4f by SSE
  (`Last-Event-ID`) and gRPC server-streaming with a resume cursor. The read path also
  returns `earliest_retained_sequence` so the client can detect a cursor that fell behind
  retention (§2.11).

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
| Progress | UPDATE counters + `JobProgress` event + heartbeat columns (under the approved §5.1 coalescing policy (E0-1, 2026-12-28), suppression skips the event INSERT and the counter UPDATE but **never** the heartbeat UPDATE — §5.1) |
| Chunk persist | Fenced `SELECT … FOR UPDATE` lease verification + `INSERT INTO code_chunks` — one short transaction, **no lease renewal** (§2.20) |
| Retry re-queue | UPDATE (`running → pending`) + `JobAttemptFailed` event |
| Recovery | UPDATE (`running → pending`/`failed`) + `JobRecovered` event |
| Terminal | Conditional UPDATE (fenced; the worker-driven path also commits the final cumulative counters in the same fenced UPDATE — §5.1) + `JobSucceeded`/`JobFailed`/`JobCancelled` (request-handler cancel: no counter update) |
| Cancel request | UPDATE `cancel_requested` + `JobCancelRequested` event. Repeated-request emission semantics (flag already true) are **unspecified** — open §5.6 (E0-5); see §2.9 |

**Per-transaction consistency analysis (Revision 2, review F).** Isolation level:
PostgreSQL default **READ COMMITTED** is sufficient — every state mutation is a
conditional UPDATE that re-evaluates its predicate against the latest committed row
version, so no transaction needs SERIALIZABLE or advisory locks. The concurrency control
is *row locks plus conditional predicates*, and the discipline is **single-row lock
scope**: a transaction locks at most one `indexing_runs` row (plus inserts into
`job_events` and `code_chunks`, which take no competing row locks on the job row because
`(job_id, sequence)` is unique and append-only and chunk rows are owned by their `run_id`).
No transaction ever holds a job row lock across non-database I/O (§4.3). The one exception
shape — the chunk-persist transaction of §2.20 — holds the job row lock only across the
`code_chunks` INSERT itself, which is a pure database operation.

| Operation | Race / crash window | Why it is safe |
| --- | --- | --- |
| Submit | Two concurrent submits for the same (repo, branch) | `uq_indexing_runs_active` partial unique index admits exactly one `pending`/`running` row; the loser gets `active_run_exists`. Idempotency-key replay (§2.6) is checked in the same transaction. |
| Claim | Two workers claim the same `pending` row | `FOR UPDATE SKIP LOCKED` serializes selection; the outer conditional UPDATE re-checks `status='pending'`, so the second claimant matches zero rows. |
| Claim vs cancel | Cancel arrives while a claim commits | Both are conditional UPDATEs on the same row; whichever commits second re-evaluates `status` and either cancels a `running` row (legal) or finds it terminal (no-op). No interleaving can produce two terminal states. |
| Progress/heartbeat vs lease theft or expiry | Worker writes after its lease was reclaimed or expired | Fenced UPDATE on `(worker_id, lease_epoch, status='running', lease_expires_at > clock_timestamp())` matches zero rows; the worker observes the miss and stops (§2.8.3). The reclaimer's writes are unaffected. |
| Chunk persist vs recovery reclaim | Sweeper reclaims the row while a chunk-write transaction is in flight | The chunk transaction locks the job row with `SELECT … FOR UPDATE`, verifies the lease under the lock, INSERTs the chunks, and commits promptly (§2.20). The reclaim UPDATE blocks on the row lock until that commit, so reclaim cannot land between verification and write; if the locked check finds the lease expired or stolen, the chunk transaction rolls back and writes nothing. |
| Chunk persist vs lease expiry between verification and COMMIT | Lease expires after step-2 verification passed but before the chunk transaction commits (Revision 4) | The transaction was **admitted** while the lease was valid and holds the row lock, so it commits — PostgreSQL does not re-evaluate the lease predicate at COMMIT and no mechanism exists to (§2.8.1, §2.20). This does not violate strict expiry: admission is fenced, completion is not. The sweeper is blocked on the row lock until commit, then reclaims; the late-committed chunk rows are deleted by the reclaim cleanup, and the worker's **next** fenced write fails the validity predicate, so nothing further is admitted on the expired lease. |
| Retry re-queue vs recovery sweep | Worker re-queues the same row the sweeper is reclaiming | Both target `status='running'` with the same fencing predicate; exactly one commits (the row is no longer `running` for the other). The emitted event is therefore unique (§2.8.3). |
| Terminal vs cancel request | Worker commits `succeeded` while a cancel is in flight | Terminal-wins rule (§2.9, §5.6): the cancel re-reads status in its transaction and no-ops on a terminal row; the worker's terminal UPDATE re-checks `cancel_requested` first. At most one terminal outcome commits. |
| Event insert vs state change | Crash between state UPDATE and event INSERT | **Impossible by construction**: both happen in one transaction, so they commit or roll back together. This is the property that replaces the outbox dispatch-cursor window. |
| Sequence allocation vs concurrent event insert | Two transactions allocate the same `sequence` | Both hold the job row lock (`FOR UPDATE` on `indexing_runs`) while reading `last_sequence`; the second waits, then allocates `last_sequence + 1`. `UNIQUE (job_id, sequence)` is the belt-and-braces enforcement. |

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
as a fresh full attempt, **after the prior attempt's chunk rows and Qdrant points for this
`run_id` are deleted** per the corrected re-execution protocol (§2.8.7 — chunk ids are
random per insert, so re-execution is not inherently idempotent and requires the cleanup
step); `error_message` remains the human-readable terminal detail. **`deadline_at`
exhaustion is terminal and non-retryable (corrected in Revision 5):** `deadline_at` is an
absolute wall-clock bound, so a job that reaches it cannot complete within it and
re-queueing cannot change that — exhaustion commits terminal `failed` regardless of
attempts remaining, and retry scheduling never extends `deadline_at` (§5.4). Transient
*per-attempt* timeouts (embedding/Qdrant/PostgreSQL) remain retryable candidates under
the §5.4 whitelist; a PostgreSQL connection failure of unknown outcome additionally
requires the §5.4 uncertain-outcome reconciliation protocol before any re-queue
(Revision 6). The earlier text classifying `deadline_at` expiry as a "retryable
timeout when attempts remain" conflated the absolute job deadline with per-attempt
transient timeouts and is superseded.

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

### 2.20 Worker fencing analysis (Revision 2, review B; completed in Revision 3)

Fencing must cover **every** write a worker performs, and the stores differ in what they
can enforce. This section enumerates them and states honestly where fencing is complete
and where it is only mitigated. Revision 3 replaced the Revision 2 chunk-write description
("the same conditional UPDATE **or a fence-check read** within the same transaction")
with one explicit mechanism — an unlocked fence-check read is **not** a fencing operation
— and specified the Qdrant in-flight boundary.

**Write surfaces of an indexing attempt:**

| Surface | Fencing mechanism | Completeness |
| --- | --- | --- |
| `indexing_runs` state/lease/counter updates | Conditional UPDATE with `WHERE id=$job AND worker_id=$w AND lease_epoch=$e AND status='running' AND lease_expires_at > clock_timestamp()` (§2.8.3, Revision 3 validity predicate) | **Complete.** A stale epoch or an expired lease matches zero rows; the write cannot land. |
| `job_events` inserts | Emitted only inside the same fenced transaction as the state change (§2.14); a fenced-out worker emits nothing (§2.8.4) | **Complete.** No event can be written by a worker that no longer holds the lease. |
| `code_chunks` inserts (PostgreSQL) | Fenced transaction: `SELECT … FOR UPDATE` on the job row, lease verified **under the row lock**, INSERT performed while holding the lock (§2.20 below) | **Complete** for PostgreSQL. An unlocked SELECT is not this mechanism — see below. |
| `code_chunks` deletes (PostgreSQL, reclaim cleanup) | Performed by the sweeper/reclaiming attempt, which owns the row by then (§2.8.7); no lease predicate needed because the reclaiming actor has already won the row | **Complete** — cleanup runs only after reclaim. |
| Embedding computation | Stateless (provider call; no persisted side effects) | **Not applicable** — nothing to fence. |
| **Qdrant point upserts** | **No database-side fence exists.** Qdrant has no transaction with PostgreSQL and no lease concept. | **Incomplete — mitigated and bounded; residual risk recorded below.** |

**The chunk-write fence — explicit mechanism (specified in Revision 3).** The Revision 2
wording allowed "the same conditional UPDATE **or a fence-check read**" and left the read
variant undefined. It is now pinned to one mechanism, because the read variant as written
would not fence anything:

> An **unlocked** `SELECT` verifying the lease is not a fence. Under READ COMMITTED its
> predicate is evaluated once at statement start with no lock held; the subsequent
> `INSERT INTO code_chunks` carries no lease predicate of its own; and a sweeper reclaim
> UPDATE can commit in between — the chunk rows would then be written by a worker that no
> longer owns the job.

The chosen mechanism is a **short fenced transaction with a row lock**:

1. `SELECT id, status, worker_id, lease_epoch, lease_expires_at FROM indexing_runs
   WHERE id = $job FOR UPDATE;` — acquires the job row lock and reads the current state.
2. Verify **under the lock**: `status = 'running'`, `worker_id = $w`,
   `lease_epoch = $e`, and `lease_expires_at > clock_timestamp()`. If any check fails,
   `ROLLBACK` and abandon the attempt (§2.8.3: the worker emits nothing further).
3. `INSERT INTO code_chunks ...` **while still holding the lock**, then `COMMIT` promptly.

Why the lock is the fence: a concurrent sweeper reclaim UPDATE on the same row **blocks
until this transaction commits**, so reclaim cannot land between step 2's verification and
step 3's write; and if the lease was already expired or stolen at step 1, the locked read
sees it (the lock guarantees the read reflects the latest committed state) and the
transaction rolls back without writing. The transaction is short — lock held only across
the INSERT, a pure database operation — so it does not violate the no-locks-across-I/O
discipline of §4.3; embedding and Qdrant I/O happen strictly outside it.

**Linearization point of the chunk-write fence (specified in Revision 4).** The
lease-validity decision happens at **step 2's verification instant** (`clock_timestamp()`
evaluated while holding the row lock), not at COMMIT. PostgreSQL provides no mechanism to
re-evaluate a predicate at COMMIT, and this design does not claim one. Therefore:

- A transaction whose step-2 verification passed while the lease was valid **may commit
  after `lease_expires_at` passes** — its `code_chunks` rows are durable. This is the
  documented boundary of strict expiry (admission fenced, completion not): the worker was
  admitted at a moment when it legitimately held the lease, and the row lock guaranteed
  the verification could not be overtaken by a reclaim.
- The sweeper **cannot interleave**: its reclaim UPDATE on the same row blocks on the row
  lock held from step 1 through COMMIT, so it observes the committed state, never a
  half-verified transaction.
- Immediately after such a commit with an expired lease: the **next** operation the former
  worker attempts — heartbeat, progress, terminal transition, re-queue, or the next
  chunk-write's step-1/step-2 — re-evaluates the validity predicate at its own execution
  instant and fails (zero-row match or rollback). No subsequent operation is admitted on
  the expired lease. The already-committed chunk rows are attributable to the interrupted
  attempt and are deleted by the reclaim cleanup (§2.8.7), which deletes **all** chunk rows
  for the `run_id` — including rows committed in this window.
- The existing cleanup behavior is therefore **sufficient** to preserve the PostgreSQL
  ownership invariant: no design change is required. The invariant is scoped honestly —
  *admission* of writes requires a valid lease at the statement-execution instant, and
  committed-late rows are swept by reclaim — not "no write ever commits after expiry".

Two consequences are deliberate:

- **The chunk-write transaction does not renew the lease.** Renewal stays a separate
  periodic fenced UPDATE (§2.8.1); progress commits must not silently extend ownership.
- A guarded-CTE variant (a single statement combining the lease check and the INSERT with
  the check as a CTE predicate) is an acceptable implementation detail — it is equivalent
  to steps 1–3 when the check reads the row under the statement's own lock — but the
  two-step form above is the normative description because it states the lock semantics
  explicitly.

**The Qdrant boundary (honest limitation; boundary specified in Revision 3).** A stale
worker whose lease was reclaimed can still be mid-flight on a Qdrant upsert batch when its
fence fails on the next PostgreSQL write. The per-batch order is fixed: **fenced
chunk-persist transaction (§2.20 above) → embedding (no lock held) → Qdrant upsert** —
the lease check cannot be made transactional with the upsert because Qdrant does not
participate in the PostgreSQL transaction, and no amount of ordering makes the upsert
itself lease-checked. Concretely:

- A stale worker **cannot overwrite the current attempt's points**: chunk point ids are
  random UUIDv7 per insert (`src/chunks.rs:165`), and the Qdrant point id *is* the chunk
  id, so the reclaimed attempt's points have different ids from the stale worker's
  in-flight points. Same-id overwrite is impossible.
- A stale worker **can create orphan points** within the same payload scope — both the
  points it upserted before its fence failed, and any **in-flight batch upsert that
  completes after the reclaim cleanup has already run** (§2.8.7 window 1). The orphan
  count is bounded by the in-flight batch count at the moment of lease loss, not by the
  whole job: the existing per-batch semaphore bounds concurrency per worker task, and with
  the recommended default of 1 in-flight batch per worker (§2.7) at most one stale upsert
  per reclaimed attempt can land late (generally: batch concurrency ×
  `INDEXING_WORKERS`).
- An **optional pre-upsert lease re-check** (a cheap fenced read immediately before each
  upsert) narrows the late-landing window but does not close it — the check and the
  upsert are still not atomic — and **correctness does not depend on it**; it is a
  best-effort mitigation, not part of the fence.
- Orphans left this way satisfy the §7.6 three-condition deletion rule's preconditions
  (id not in the expected set; no `code_chunks` row pointing at it; payload scope
  matches) and are therefore **reconcilable by the future Incremental Indexing Stage 1
  reconciliation**, which is not part of P4e. P4e does not implement that reconciliation.
  Cleanup resolves point ids from the PostgreSQL-recorded `code_chunks.id` rows *before*
  deleting the rows (§2.8.7), so cleanup never guesses which points belong to the run.

**Mitigations (recommended):**

1. **Fence before each upsert batch.** The worker completes its fenced chunk-persist
   transaction (§2.20 above) for a batch *before* embedding and upserting that batch's
   points to Qdrant. If the fence fails, the batch is abandoned before any Qdrant write
   for it — so a stale worker's Qdrant writes are confined to batches whose chunks were
   already committed under a valid lease.
2. **Cleanup on reclaim.** The recovering attempt deletes the prior attempt's chunk rows
   and their Qdrant points — point ids resolved from the to-be-deleted `code_chunks` rows
   (§2.8.7) — which removes the stale worker's committed points for the same `run_id` in
   the common case.
3. **Bound the in-flight window.** The per-batch semaphore (recommended default: 1
   in-flight batch per worker task) caps how many stale upserts can land after cleanup
   (§2.8.7 window 1). The optional pre-upsert lease re-check narrows the window further
   but is best-effort only.
4. **Residual orphans are left to Stage 1.** Points created by a stale worker in the
   window between its last successful fence and lease loss — including any late in-flight
   upsert completing after cleanup — whose rows were already deleted by cleanup, are
   §7.6-true orphans; recording them as a known limitation for the reconciliation stage
   is the honest disposition. Adding P4e-side orphan sweeping was **rejected** as scope
   creep into Incremental Indexing Stage 1. P4e therefore claims **precise, bounded,
   identifiable** Qdrant effects — not complete Qdrant fencing.

**Rejected: fencing token in the Qdrant payload.** Embedding a `lease_epoch` (or `run_id`
as a new payload field) into Qdrant points was considered and rejected: (a) it conflicts
with the scope-level payload design and OD-9 (Deferred — no `run_id` payload field) in
the incremental-indexing plan; (b) it would change the vector contract that the existing
search/reconcile paths rely on; (c) Qdrant payload fields are not enforced at write time
against a PostgreSQL lease, so it would be a convention, not a fence — false assurance.
The fencing token stays database-side only (§2.8.5).

### 2.21 Synchronous path compatibility (Revision 2, review C)

The binding constraint (plan §5.4.1) is that the existing synchronous `POST .../index`
and `IndexRepository` behavior remains available and unchanged for current clients. The
Revision 1 text preserved the *client-visible* contract but did not specify how the
synchronous path interacts with the new claim protocol. The corrected design:

- **One claim point.** The synchronous path acquires the job through the **same** claim
  protocol as the async worker (§2.7): it creates the run row (`pending`), claims it with
  a per-request synthetic `worker_id` (a fresh UUIDv7), and executes inline. There is
  exactly one place in the codebase where a run transitions `pending → running`, so
  attempt counting, leasing, and fencing have a single definition.
- **No dual execution.** Because the sync path claims the run before executing, an async
  worker can never claim the same run concurrently (`status` is already `running`, and
  `uq_indexing_runs_active` plus the claim predicate exclude it). A run is never executed
  on both paths.
- **Crash semantics.** If the process dies mid-sync-request, the run row is left
  `running` with a stale lease; the startup/periodic sweeper (§2.8.6) reclaims it exactly
  as for an async job. The synchronous *client* is gone (its connection died), but the
  job's durable lifecycle continues under the job runtime — which is strictly better than
  today's behavior, where a crash leaves a `running` row with no recovery at all.
- **Client contract unchanged.** Response shapes, status codes, error codes, and the
  `IndexRunResult` projection for the synchronous operations are byte-for-byte unchanged;
  the new columns and events are invisible to existing clients. The OpenAPI document and
  `proto_contract` pin are updated only for the *new* operations (§2.18), never for the
  existing ones.
- **Heartbeat during sync runs.** A long synchronous run heartbeats its lease from the
  request task (progress already doubles as heartbeat, §2.8.1), so a slow-but-alive sync
  run is never reclaimed mid-flight.
- **Identical lease semantics (Revision 3 note).** The sync path gets no special
  exemption: its lease obeys the same strict-expiry policy (§2.8.1) and the same fenced
  chunk-write transaction (§2.20). A sync request task that stalls without heartbeating
  has its writes fenced out the moment `lease_expires_at` passes, and the sweeper reclaims
  the row per §2.8.6 — the same recovery shape as an async job.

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
6. **Sequence numbers support reliable replay**: per-job, gapless *allocation*,
   monotonic, never reused; retention truncation of stored events is explicitly surfaced,
   never silent (§2.11, §2.13).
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
| `created_at` | `timestamptz` NOT NULL | Insert time; the §5.2 pruning query is run-driven and carries no `created_at` predicate. **Revision 9 contract note:** for the E0-1 rate-limit path (policy approved 2026-12-28, §5.1), `created_at` must be written with `clock_timestamp()` evaluated under the job-row lock — never `now()`/`transaction_timestamp()` (§5.1). This refines how the proposed column is populated; it is not a schema change and authorizes no migration |

Constraints and indexes:

- `UNIQUE (job_id, sequence)` — the replay/dedup contract, database-enforced.
- `CHECK (sequence >= 1)`, `CHECK (event_type <> '')`.
- Index `(job_id, sequence)` is provided by the unique constraint.
- **Pruning index shape — open, part of the §5.2 decision; settled before E1.** The
  earlier "recommended `(job_id, created_at)`" is **retracted (Revision 5)**: the pruning
  query specified in §5.2 is run-driven and joins on `job_id`, which the existing
  `UNIQUE (job_id, sequence)` index already serves, so no new pruning index is required
  under the recommended policy — and neither `(job_id, created_at)` nor `(created_at)`
  matches that query's predicates. If the owner's §5.2 decision implies a different query
  shape, the matching index is re-evaluated against real data and re-listed here and
  under §4.8 (no benchmark exists; no optimality is claimed for any shape).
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
| `next_attempt_at` | `timestamptz` NULL | — |
| `cancel_requested` | `boolean` NOT NULL | false |
| `deadline_at` | `timestamptz` NULL | — |
| `traceparent` | `varchar(255)` NULL | — |
| `idempotency_key` | `varchar(128)` NULL | — |
| `last_sequence` | `bigint` NOT NULL | 0 |

`next_attempt_at` is the retry-backoff eligibility gate (§2.8.7): the claim predicate
(§2.7) refuses any `pending` row whose `next_attempt_at` is in the future. It is a
dedicated column because reusing `lease_expires_at` would conflate lease expiry (a
recovery signal) with backoff (a scheduling signal). Existing rows read as NULL (always
eligible), which is correct for pre-P4e runs.

New indexes/constraints:

- Partial unique: `uq_indexing_runs_idempotency ON indexing_runs (idempotency_key) WHERE
  idempotency_key IS NOT NULL` — scope of the key (global vs per-repository) is **open**
  (§5.7); global is the recommendation because it simplifies replay semantics.
- Partial index for claim/recovery scans:
  `ix_indexing_runs_claim ON indexing_runs (created_at) WHERE status = 'pending'` (the
  claim predicate additionally filters `next_attempt_at IS NULL OR next_attempt_at <=
  now()` on top of this index), and
  `ix_indexing_runs_lease ON indexing_runs (lease_expires_at) WHERE status = 'running'`
  (the recovery sweep scans this index for expired leases).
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

**Revision 3 clarification — the chunk-write fence complies with this rule by
construction.** The §2.20 chunk-persist transaction holds the job row lock (`SELECT …
FOR UPDATE`) only across the `code_chunks` INSERT — a database write — and commits
promptly; embedding and Qdrant upserts happen strictly outside any transaction that holds
the lock (fenced persist → embed → upsert, per batch). The lock therefore never spans
non-database I/O, and the fence does not relax §4.3. An implementation that instead
renewed the lease inside the chunk transaction, or held the lock across the embed/upsert
call, would violate both §2.20 and this rule.

### 4.4 Migration ordering and rollback

- **Ordering:** a single new Alembic revision (proposed name `0002_durable_job_events`)
  applied by the operator via `alembic upgrade head`. Existing `0001_baseline` databases
  upgrade in place; no backfill is required (all new columns are nullable or defaulted;
  existing rows read as "no lease, attempt 0, no cancel request, no pending retry,
  last_sequence 0").
- **Rollback (`alembic downgrade`):** drops `job_events`, drops the new columns and
  indexes from `indexing_runs`. **Data-loss note:** downgrade destroys event history and
  lease/cancellation state; this must be stated in the migration docstring. A
  downgrade while jobs are active would orphan in-flight work — the downgrade procedure
  should require a drained queue (operator-checked), recorded in the migration runbook.
- **Compatibility (corrected — Revision 1 was wrong here).** Revision 1 claimed "the old
  service binary keeps working against the new schema (it ignores new columns) — safe for
  mixed-version deploys". That is **false** under the current gates: both the Rust gate
  (`src/pg.rs:19`) and the Python gate pin `EXPECTED_SCHEMA_REVISION = "0001_baseline"`
  with **exact-equality, fail-closed** comparison (§4.5, verified in source). Applying
  `0002` moves `alembic_version` to `0002_...`, which makes every *currently deployed*
  binary — Rust **and** Python — report `schema_incompatible` and fail closed on every
  database-dependent operation. The new columns being ignorable is irrelevant: the gate
  rejects the revision before any query runs. There is therefore **no zero-downtime
  mixed-version ordering** available without a gate change.
- **Required deployment sequence (recommended; maintenance window):**
  1. Stop the Rust Core and Python service (drain in-flight work; the queue should be
     empty or near-empty since P4e jobs are new).
  2. Operator runs `alembic upgrade head` (applies `0002_durable_job_events`).
  3. Deploy the updated binaries — Rust with the bumped `EXPECTED_SCHEMA_REVISION` pin
     and the new job code, Python with its updated gate pin (§4.5).
  4. Start the services; verify the gate reports compatible and the new operations
     respond.
  The window is bounded by deploy time, not by data movement (the migration is additive
  DDL). A rolling/mixed-version deploy is **not** safe under exact-match gates and must
  not be attempted unless the gate change below is approved first.
- **Alternative (owner decision, not assumed):** relax both gates from exact-equality to
  **range acceptance** (accept `0001_baseline ≤ version ≤ 0002_...`), which would allow
  old-but-range-compatible binaries to run against the new schema and enable a
  rolling deploy. This is a **code change in both services** and requires explicit owner
  approval; until then the maintenance-window sequence above is the only safe ordering.
  Recorded as an open decision (§5.13).

### 4.5 Schema-gate impact (important, cross-service)

- **Verified (Revision 2, re-confirmed in source):** Rust pins
  `EXPECTED_SCHEMA_REVISION = "0001_baseline"` (`src/pg.rs:19`); the Python
  `SchemaGate` (`services/code-memory/src/code_memory/database/schema.py:19`) pins the
  same constant. **Both comparisons are exact-equality and fail closed**; a
  multiple-heads `alembic_version` is also treated as incompatible. Neither gate accepts a
  range of revisions today.
- Applying `0002` changes `alembic_version` to `0002_...`, which makes the **current**
  binaries' gates (Rust **and** Python) report incompatible and fail closed on every
  database-dependent operation. Therefore the revision bump and the gate-pin update in
  **both** services must ship together with the migration in the deploy sequence, and the
  deployment must use the maintenance-window ordering in §4.4 (stop → migrate → deploy →
  start). This is a code change inside the P4e implementation authorization — it is
  called out here because it is the single most likely way a schema rollout breaks a
  running deployment. A rolling/mixed-version deploy is only possible if the gate is
  first relaxed to range acceptance, which is an owner decision (§4.4, §5.13).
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
- **Retention (open, §5.2):** recommended baseline — prune **only the explicitly
  allowlisted event classes** (§5.2, Revision 6; recommended: `JobProgress`) for
  terminal jobs after a configurable window (default 30 days); unknown and future event
  types are retained by default. **Always retain the run
  row and its terminal event** (or the run row alone with terminal state; the terminal
  event itself is small and recommended for retention). Pruning is a periodic maintenance
  task, not a trigger; the concrete batched pruning query, its eligibility definition,
  and the index evaluation are specified in §5.2.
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
   **only allowlisted classes** (§5.2, recommended: `JobProgress`), retains every
   non-allowlisted class — terminal classes and lifecycle classes alike — and replay
   reports truncation.
5. Existing suites must stay green: `rest_contract`, `proto_contract`,
   `transport_conformance` are extended (not weakened) with the new operations.
6. **Strict-expiry fencing tests (Revision 3):** with the sweeper *disabled*, expire a
   lease and assert the former worker's renewal/progress/terminal/re-queue UPDATEs all
   match zero rows and emit nothing; assert the row becomes reclaimable only via the
   sweeper's `lease_expires_at <= clock_timestamp()` predicate.
7. **Chunk-write fence tests (Revision 3; extended in Revision 4):** concurrent sweeper
   reclaim and chunk-persist transaction on the same row — assert the reclaim blocks on the
   row lock and the chunk transaction either commits wholly (lease valid at lock time) or
   rolls back wholly (lease expired/stolen at lock time); assert no `code_chunks` rows
   exist for an abandoned attempt and no lease renewal occurs inside the chunk transaction.
   **Revision 4 addition — expiry between verification and completion:** a test that
   deliberately makes the lease expire *after* the chunk transaction's locked verification
   passed but *before* its COMMIT (e.g. a very short test lease plus a controlled delay
   inside the transaction between the verification and the INSERT, or a lease set to expire
   mid-transaction by the test harness) must distinguish and assert all four of:
   (a) the transaction admitted while the lease was valid **commits** — its `code_chunks`
   rows exist after commit even though `lease_expires_at` has since passed (admission is
   fenced, completion is not, §2.8.1/§2.20 — the test must not assert a commit-time
   re-check, because PostgreSQL provides no such mechanism);
   (b) a transaction attempting the fence check *after* expiry (a second worker write, or
   a second chunk transaction starting after `lease_expires_at`) **matches zero rows /
   rolls back** and writes nothing;
   (c) the sweeper's reclaim UPDATE issued during the admitted transaction **blocks on the
   row lock** and applies only after that transaction commits (assert reclaim's effect is
   visible after, not during, the chunk transaction);
   (d) after reclaim, the final state is consistent: the run is back to
   `pending`/terminal with lease columns cleared, and the **late-committed chunk rows are
   deleted by the reclaim cleanup** (assert no `code_chunks` rows remain for the
   interrupted attempt and `attempt` was not incremented by recovery, §2.8.2).
8. **Event-contract tests (Revision 3):** a reader skips (never fails on) an unknown
   `event_type` and a higher `schema_version`; ignores an unrecognized optional payload
   field; `(job_id, sequence)` dedup holds across a version-compatible payload change.
9. **Uncertain-outcome retry test (Revision 6, §5.4):** a harness that fails the
   connection after COMMIT was sent (or otherwise produces an unknown transaction
   outcome) must assert the worker performs **no blind retry/re-queue**: reconciliation
   runs on a fresh connection against durable, operation-specific evidence; the
   reconciled operation is not repeated non-idempotently and its effects are not
   duplicated; and when the outcome cannot be determined, the run is safely reclaimed via
   lease expiry and the sweep (§2.8.6) rather than an assumed rollback.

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

None of these is decided by this document — **exception: §5.1 (E0-1) was decided by
explicit owner approval on 2026-12-28 and is recorded as a decision record at the end of
§5.1; the decision came from the owner, not from this document.** Each entry lists
alternatives, trade-offs, the author's recommendation, and the cost of postponing.
**Recommendations are not approvals.**

### 5.1 Event coalescing policy *(E0-1 — **decided: explicit owner approval recorded 2026-12-28**; carried open from architecture §6.6)*

- **Alternatives:** (A) persist every event, no coalescing; (B) coalesce `JobProgress`
  only (latest-wins per job, sequence still allocated per emitted event); (C) coalesce
  before persistence (worker skips writing a progress event if a newer one will
  supersede it within a time window).
- **A:** simplest, fully auditable; cost: table growth proportional to progress volume.
  **B:** bounded growth; sequences stay gapless because coalescing happens *after* the
  decision to emit (gapless allocation — the worker simply emits less often); clients can detect
  skipped updates only via counters, not sequences. **C:** smallest table; cost:
  "skipped" is invisible and sequence semantics get subtle.
- **Recommendation (refined in Revisions 8–9; approved by the explicit owner decision
  recorded at the end of this section, 2026-12-28):** **B** — producer-side coalescing of `JobProgress` only, while keeping
  every *emitted* event durable and gap-sequenced. Preserves all §6.5 invariants. The
  policy, stated precisely for an explicit owner decision:

  - **Scope.** Only `JobProgress` in the current catalog (§2.3) is coalescible. All
    catalogued lifecycle, recovery, cancellation, and terminal events (`JobSubmitted`,
    `JobStarted`, `JobAttemptFailed`, `JobRecovered`, `JobCancelRequested`,
    `JobSucceeded`, `JobFailed`, `JobCancelled`) remain durable and are **never**
    coalesced. **Future event types require explicit classification** before they could
    ever be coalescible; a new type is never automatically coalescible (this mirrors the
    §5.2 fail-safe allowlist principle).
  - **Rate semantics.** **Maximum one emitted `JobProgress` event per job per second.**
    This is a **maximum rate, not a minimum emission frequency**: the worker is never
    required to emit artificially when progress has not meaningfully changed, and quiet
    periods emit nothing. Suppressed intermediate progress reports are superseded by the
    latest **cumulative** counters — coalescing never loses information that the run row
    does not already carry.
  - **Persistence and sequence semantics.** Coalescing is **producer-side suppression
    only**: previously emitted events are never overwritten or deleted as a coalescing
    mechanism (that would be option C's territory, and it is rejected here). Every
    emitted event is durably inserted; sequence numbers are allocated **only for events
    actually emitted** (§2.11), so allocation stays gapless and monotonic and the
    existing transaction/fencing guarantees (§2.14) are untouched. Gapless *allocation*
    remains distinct from gapless *retained storage*: retention pruning (§5.2) may still
    truncate a stored prefix, surfaced via `earliest_retained_sequence` (§2.11) —
    coalescing changes neither.
  - **Counter semantics (refined in Revision 9).** The §2.10 recommendation is
    preserved: run counters (`files_indexed`, `chunks_total`) are updated **in the same
    transaction as the emitted `JobProgress` event**, and — stated as the complete
    rule — counters are committed **only in transactions that also emit a catalog
    event** (an emitted `JobProgress` or a terminal event). No independent counter-write
    path (a counter UPDATE without an event in the same transaction) is introduced
    without a separate design justification and owner decision. **Staleness, stated
    without an unsupported bound:** between emitted events the counters reflect the
    state as of the last emitted event; **no strict maximum staleness duration is
    claimed**, because the 1/s cap does not bound it. Three distinct causes must not be
    conflated: (1) *rate-limit suppression* — work performed between two emitted events
    is unreflected until the next emission; its magnitude is bounded by worker
    throughput in that interval, not by the cap itself; (2) *reporting cadence* — if
    the worker only reports at batch boundaries, staleness reflects the batch
    duration and is independent of the rate cap; (3) *idleness* — a job with no
    meaningful progress emits nothing and has nothing to go stale. The **durable run row
    remains authoritative** for the latest committed counters at all times, and
    staleness always resolves at the terminal transaction, which commits the final
    cumulative counters atomically with the terminal state (next bullet).
  - **Terminal semantics and the terminal counter contract (made explicit in
    Revision 9).** There is **no mandatory final `JobProgress` flush**. Verification
    finding: the previously existing terminal-transaction descriptions (§2.14 "Terminal"
    row, §2.9) specified only the fenced conditional UPDATE and the terminal event —
    they never mentioned counters, so Revision 8's phrase "as it does today" was
    unsupported by any existing contract. Revision 9 makes the contract explicit, as a
    refinement of the proposed design — **no schema change** (the counters are existing
    `0001_baseline` columns) and no migration authorized:
    - **Worker-driven terminal transactions** (committing `succeeded`, `failed`, or a
      worker-driven `cancelled`) are one transaction under the job-row lock: (1) the
      fenced conditional UPDATE `status → terminal` **also sets
      `files_indexed`/`chunks_total` to the worker's final cumulative values within the
      same fenced UPDATE**, so a zero-row predicate match writes nothing at all,
      counters included; (2) sequence allocation and terminal-event INSERT (§2.11);
      (3) commit. Atomicity: a committed terminal state never exists without its final
      counters and its terminal event, and a rollback loses all three together.
      Terminal-wins and fencing semantics (§2.9, §2.8.3) are unchanged.
    - The **request-handler cancel path** (§2.9) commits `cancelled` + `JobCancelled`
      but does **not** update counters: the handler holds no authoritative final
      values, so the last committed progress counters stand and the run row remains
      authoritative.
    - Terminal events remain durable and are never delayed or suppressed by progress
      coalescing. No new terminal-event payload contract is invented (§2.3 contract
      rules apply unchanged).
  - **Rate enforcement across the worker lifecycle.** The stated bound must be analyzed
    against worker restart, lease recovery, and retry, because the throttle's natural
    implementation is **process-local** (a last-emission timestamp in the worker task):

    - **Process-local throttle (weak form).** Zero extra queries, but the guarantee is
      per *process*, not per *job*. After a worker restart, a lease-recovery reclaim
      (§2.8.6), or a retry re-queue, the new attempt has no memory of the previous
      attempt's last emission and may emit `JobProgress` immediately — so
      "≤1 emitted `JobProgress` per job per second" can be **temporarily violated across
      attempt boundaries**. It also cannot be enforced across two different workers
      processing the same job sequentially.
    - **Lock-scoped durable check (strong form, no schema change) — query and timestamps
      audited in Revision 9.** The progress transaction already holds the job-row lock
      for sequence allocation (§2.11: `SELECT last_sequence + 1 … FOR UPDATE`). Inside
      that same locked transaction, the worker checks the job's most recent emitted
      `JobProgress`:

      ```sql
      SELECT created_at FROM job_events WHERE job_id = $j AND event_type = 'JobProgress'
      ORDER BY sequence DESC LIMIT 1
      ```

      and, if the window has not elapsed, skips the event INSERT and its counter
      UPDATE — **but never skips the heartbeat columns**: the progress transaction
      still runs and commits the heartbeat UPDATE (§2.14 "Progress" row; §2.8),
      because a worker that suppressed heartbeats while suppressing progress reports
      would have its lease expire and trigger recovery churn. Because the check runs
      under the same row lock as allocation, two concurrent progress transactions
      cannot both pass within the window. Fencing is unaffected: a stale worker's
      fenced write fails regardless (§2.8.3).

    - **Index suitability and scan-cost dependencies (audited in Revision 9;
      dependencies qualified in Revision 10).** The only index over `job_events` in
      the proposed §4.1 schema is `UNIQUE (job_id, sequence)`. It serves the query's
      `job_id` equality and `ORDER BY sequence DESC LIMIT 1` as a backward index scan
      with **no sort**, but `event_type` is **not** in the index: every candidate row
      needs a heap fetch to evaluate the filter. The query is therefore **not**
      unconditionally cheap — its cost is linear in the number of event rows between
      the job's latest sequence and its most recent `JobProgress`, and Revision 8's
      "bounded" claim is corrected to a reasoned estimate, not a measured fact.
      **Revision 10 qualification:** Revision 9's estimate of that span as "a small
      constant" rests on two assumptions the current design does **not** establish,
      and neither may be resolved here without an owner decision:

      1. **Repeated cancellation requests are not bounded by the documented contract
         (§2.9, §5.6 — E0-5 open).** Revision 9 counted "at most one
         `JobCancelRequested`" per span. The documented contract specifies only the
         single cancel request: whether repeated requests while `cancel_requested` is
         already true emit another event, return an idempotent no-event response, or
         are rejected is **unspecified**, and idempotency must not be assumed. If
         E0-5 establishes that only the false→true transition emits
         `JobCancelRequested`, at most one such event exists per job and the span's
         cancellation contribution is bounded; if repeated accepted requests each emit
         an event, their number between emitted `JobProgress` events is **not bounded
         by the current catalog** and the scan-cost estimate loses that term.
      2. **The attempt bound is per-job configured, not globally fixed (§5.4 open).**
         Revision 9 wrote "bounded by `max_attempts` (default 3)". Precisely:
         `max_attempts` is a **finite per-job configured limit** with a **recommended
         default of 3** and an explicitly possible **per-job override** (§4.1); there
         is **no approved global upper bound**, and the retry classification,
         constants, and override policy remain the open §5.4 decision. A job
         configured with a larger `max_attempts` emits proportionally more lifecycle
         events (`JobStarted` per claim, `JobAttemptFailed` **or** `JobRecovered` per
         re-queue, §2.8.3 mutual exclusivity), so the worst-case scan length scales
         with the job's configured attempt budget, not with the recommended default.

      What remains firm under both open items: suppressed progress reports are not
      inserted at all, so quiet periods add no rows; terminal events are emitted once;
      and the **lifecycle-event contribution** to the span (`JobStarted` per claim,
      `JobAttemptFailed` **or** `JobRecovered` per re-queue, terminal event once) is
      finite for any finite configured `max_attempts`. **Whether the complete event
      span is finite is conditional on the undecided E0-5 outcome (corrected in
      Revision 11 — Revision 10 left this sentence unconditional):**

      - **Outcome A — only the false→true cancellation transition emits
        `JobCancelRequested`:** cancellation events are bounded to at most one per job,
        and with a finite configured `max_attempts` the whole event span is finite
        under the documented event catalog.
      - **Outcome B — every accepted repeated cancellation request emits
        `JobCancelRequested`:** their count is not bounded by the current contract; a
        finite `max_attempts` does **not** establish a finite upper bound for the
        complete event span, and the query's worst-case scan length remains
        **unbounded by the current documented contract**.

      Neither outcome is assumed — E0-5 semantics are undecided, idempotency is not
      assumed, and the per-job `max_attempts` distinction above (finite per-job
      configured limit; recommended default 3; no approved global upper bound; §5.4
      open) applies identically under both outcomes. This is
      still **reasoning, not a benchmark**: no performance measurement exists, and none
      is claimed. The rate-check performance estimate therefore explicitly depends on
      three open items: (1) the §5.6 (E0-5) cancellation-event
      idempotency/duplication semantics; (2) the §5.4 retry-limit and per-job override
      policy; (3) any future schema/index decision below.

    - **Possible future indexes (conceptual comparison only — no measured performance,
      no adoption, no migration).** Given the existing unique index's limitations
      (job lookup and descending-sequence traversal served; `event_type` filtered via
      heap fetch), two candidate shapes are evaluated for this query:
      - **Partial index `(job_id, sequence DESC) WHERE event_type = 'JobProgress'`.**
        Conceptually the closest fit for *this exact query*: the index contains only
        `JobProgress` rows in scan order, so the `LIMIT 1` lookup touches only matching
        rows and applies no per-row filter. Conceptual costs: an additional index over
        the hot insert path, and a size proportional to emitted progress events. Its
        limitation is that it serves this query shape only — other `event_type`-scoped
        access patterns still need their own treatment.
      - **Composite index `(job_id, event_type, sequence)`.** The more general option:
        serves this query and any future `event_type`-scoped access pattern (relevant
        if the catalog grows high-frequency non-progress types), at the cost of a
        larger general-purpose index over all event rows.
      Neither shape is chosen or authorized here. If either becomes necessary, it is a
      **schema-design dependency requiring separate review and the applicable ADR-006
      authorization (§4.8(4) re-listing)** — recorded, not adopted, and **no index or
      migration is added by this document**. Retention pruning (§5.2) cannot disturb
      the query: pruning deletes events only for **terminal** runs, while the rate
      check matters only for **active** jobs, so the rows it scans are never pruned
      while the check is in use; and if no `JobProgress` was ever emitted for the job,
      the scan finds nothing and the first emission proceeds.

    - **Timestamp semantics (corrected in Revision 9).** The 1-second window must be
      evaluated against wall-clock time at the evaluation instant, not against
      transaction-start time. PostgreSQL `now()`/`transaction_timestamp()` is frozen
      at BEGIN, so a transaction that waits on the job-row lock carries a timestamp
      older than its actual emission. Concrete violation under `now()`: transaction A
      begins at T and waits on the row lock; it acquires the lock at T+5s and emits
      with `created_at = now() = T`; transaction B begins at T+5.2s, reads
      `created_at = T`, passes the ≥1s check, and emits at T+5.3s — two emitted events
      0.3s apart despite the check passing. The contract is therefore:
      - the rate predicate compares
        `clock_timestamp() - last_progress.created_at >= interval '1 second'`,
        evaluated **after acquiring the job-row lock**;
      - the INSERT writes `created_at` via `clock_timestamp()` — both server-side, in
        the same locked transaction, on a single PostgreSQL server: **no client-clock
        dependency, no inter-worker clock-skew dependency, and no process-local state
        as the authority** for the strong guarantee;
      - by induction, every emission requires the previous `created_at` to be ≥1s old
        and the new `created_at` is evaluated after that check, so consecutive
        `created_at` values differ by ≥1s, and the row lock orders them;
      - **`created_at` insertion-time contract:** for the rate-limit path, `created_at`
        must be written with `clock_timestamp()` at statement execution under the
        job-row lock (noted in §4.1). This refines how the already-proposed
        column is populated; it is **not a schema change**, and no migration is
        authorized here.

    - **Limitation, stated honestly.** A process-local throttle **cannot guarantee** the
      per-job bound across restart/recovery/retry; only the lock-scoped check can. The
      document does not claim a guarantee the weak form does not provide. Choosing the
      weak form means accepting documented bound violations at attempt boundaries in
      exchange for zero extra queries per progress report; choosing the strong form
      means one extra indexed read per progress report attempt, whose cost profile is
      the reasoned estimate above (no benchmark; possible future index dependency if
      the catalog grows).
  - **E0-1 owner decision — APPROVED (explicit owner decision, 2026-12-28).** All three
    previously open E0-1 choices were resolved by **explicit owner approval of the exact
    recommendation above**, obtained directly from the repository owner before this
    record was written; no approval was inferred from this document, from the Revision
    8–11 records, or from any prior recommendation. Recorded decisions:

    1. **Coalescing policy — Policy B, approved.** Producer-side suppression of
       `JobProgress` **only**, at a **maximum of one emitted `JobProgress` event per job
       per second**. Only `JobProgress` is initially coalescible; suppressed reports are
       **not persisted as events**; every **emitted** event remains durable and is never
       overwritten or deleted as a coalescing mechanism; sequences are allocated **only
       for emitted events** (§2.11 — allocation stays gapless and monotonic); all other
       catalogued lifecycle, recovery, cancellation, and terminal events (`JobSubmitted`,
       `JobStarted`, `JobAttemptFailed`, `JobRecovered`, `JobCancelRequested`,
       `JobSucceeded`, `JobFailed`, `JobCancelled`) remain durable and are **never**
       coalesced; **future event types require explicit classification** before they
       could ever be coalescible. This bounds the progress-event **emission rate** — it
       does **not** impose a fixed total event-table size: a long-running job can still
       accumulate progress events over time (retention remains the open §5.2 decision).
    2. **Rate enforcement — strong lock-scoped durable check, approved.** The job-row
       lock is acquired **before** checking the job's last emitted `JobProgress`; the
       rate predicate is evaluated with `clock_timestamp()` **after** acquiring the lock,
       and `created_at` is written with `clock_timestamp()` (Revision 9 contract).
       Fencing (§2.8.3), sequence allocation (§2.11), and heartbeat guarantees (heartbeat
       UPDATE runs even under suppression) are preserved. Client clocks and
       process-local throttles are **not** enforcement authority.
    3. **Counter staleness — documented behavior accepted.** No strict maximum staleness
       duration is promised; the three distinct causes (rate-limit suppression, reporting
       cadence, idleness) remain distinguished (§2.10); the durable run row remains
       authoritative for the latest committed counters; the worker-driven fenced
       terminal transaction commits the final cumulative counters **atomically** with the
       terminal state and terminal event (request-handler cancel path writes no counters;
       last committed counters stand); there is **no mandatory final `JobProgress`
       flush**.

    **Scope of this approval:** the E0-1 design only. It is **not** implementation
    authorization; it authorizes no task (E1–E7), no migration or its execution, no
    schema/index change, no ADR-006 action, and no P4f work. **E0 remains incomplete**
    until the other seven decisions (§5.2 retention, §5.3 payload cap, §5.4 retry
    policy, §5.6 cancellation race incl. repeated-request semantics, §5.7 idempotency
    scope, §5.12 outbox disposition, §5.13 gate strictness/deploy strategy) are each
    decided.

    **Performance qualifications preserved (Revision 11 unchanged):** strong-enforcement
    **correctness is independent of query performance** — the lock-scoped check, the
    server-side `clock_timestamp()` contract, and the ≥1s separation hold regardless of
    scan length; the existing `UNIQUE (job_id, sequence)` index scan cost is **not
    benchmarked** (reasoned estimate only); repeated-cancellation emission semantics
    remain unresolved by the still-open §5.6 (E0-5) decision; the per-job configured
    `max_attempts` budget has **no approved global upper bound** (§5.4 open); and **no
    future index is selected** — either candidate shape remains a separately reviewed
    schema-design dependency requiring ADR-006 re-listing (§4.8(4)) with real-data
    evidence.
- **Postponement cost:** *(superseded — E0-1 was decided by explicit owner approval on
  2026-12-28; see the decision record above. Historical text:)* schema is unaffected
  either way; but worker reporting code and retention sizing cannot be finalized, so this
  should be decided **before** P4e worker implementation starts.

### 5.2 Event retention and pruning

- **Alternatives:** (A) retain forever; (B) age-based pruning of non-terminal classes
  after terminal state (configurable window); (C) age-based pruning of all classes;
  (D) per-class retention.
- **Recommendation:** **B**, default 30 days, configurable; terminal events and run rows
  retained. Pruning is a periodic task in the worker runtime (or a documented operator
  job) — **open** whether in-process or operator-run.
- **The actual pruning query (specified in Revision 5; the earlier index recommendation
  is retracted below).** Eligibility under policy B is anchored at the *run's terminal
  completion time*, not at event age: an event row is eligible only when its run is
  terminal, the retention window has elapsed since that terminal completion, **and the
  event type is explicitly on a prunable allowlist**. The query this policy implies,
  executed in **bounded batches** (one short transaction per batch, repeated until zero
  rows, with a pause between batches so a large backlog cannot monopolize the
  10-connection pool):

  ```sql
  -- one batch; $batch_size keeps each transaction short and bounded.
  -- 'JobProgress' is the proposed prunable allowlist (Revision 6); types are added
  -- only through an explicit retention-policy decision, never by default.
  WITH batch AS (
    SELECT e.id
      FROM indexing_runs r
      JOIN job_events e ON e.job_id = r.id
     WHERE r.status IN ('succeeded', 'failed', 'cancelled')
       AND COALESCE(r.finished_at, r.updated_at) <= now() - $retention
       AND e.event_type IN ('JobProgress')
     LIMIT $batch_size
  )
  DELETE FROM job_events e USING batch b WHERE e.id = b.id;
  ```

  This identifies terminal jobs via `r.status`, measures the retention window from the
  terminal completion timestamp (`finished_at`, falling back to `updated_at` for rows
  where it was never set), and selects only the explicitly-allowlisted event classes of
  those jobs. Terminal events, the run rows themselves, and every event type **not** on
  the allowlist are never touched.
- **Fail-safe allowlist semantics (Revision 6 refinement; still a *recommendation
  requiring owner approval* — not approved).** The Revision 5 query used a denylist
  (`event_type NOT IN ('JobSucceeded', 'JobFailed', 'JobCancelled')`), which makes every
  newly introduced or unknown event type eligible for deletion **by default** — a
  fail-unsafe default for a catalog whose types are extended additively (§2.3). The
  allowlist inverts that: **unknown and newly introduced event types are retained by
  default**, and an event is pruned only if its type appears on the allowlist. Three
  distinct things must not be conflated:
  - **The proposed retention policy** — policy B with the allowlist predicate above —
    remains an **open recommendation** under the §5.2 E0 decision. Nothing in this
    refinement is approved.
  - **Explicitly prunable event types (recommended):** `JobProgress` only. It is the
    high-frequency, coalescible progress feed (§2.10, §5.1); losing it after terminal
    completion affects neither the run's authoritative state (§2.13) nor audit of the
    outcome.
  - **Event types whose pruning eligibility still requires an explicit retention-policy
    decision:** `JobSubmitted`, `JobStarted`, `JobAttemptFailed`, `JobRecovered`,
    `JobCancelRequested`, and every future catalog type. These must never silently
    become prunable — adding any of them to the prunable set is part of the §5.2 owner
    decision, not an implementation detail.
- **Index evaluation for that query (no benchmark exists; no optimality is claimed).**
  The query is **run-driven**: the filtering predicates are on `indexing_runs`
  (terminal status + old terminal completion), and the join into `job_events` is on
  `job_id`. Consequences:
  - The events side of the join is already served by the existing
    `UNIQUE (job_id, sequence)` index (§4.1) — its leading column is `job_id`. The
    `event_type` filter applies after the row fetch, at the documented per-run event
    volume (tens to low hundreds of rows, §4.6).
  - The runs side filters on `status`/`finished_at`; `indexing_runs` holds one row per
    run, so a scan is acceptable at P4e scale. If run volume ever grows to make this
    expensive, a partial index on `(finished_at)` restricted to terminal statuses is the
    candidate to evaluate against real data at that time — not now.
  - **`(job_id, created_at)` — retracted.** Its leading column `job_id` only helps a
    *per-job* (equality-driven) pruning query, but the retention predicate is age-based
    across all jobs, and the analyzed query carries **no event-age predicate at all**
    (eligibility is anchored at terminal completion, not at `created_at`). Neither
    column matches the query's access path; the earlier "recommended `(job_id,
    created_at)`" was made without a defined query and is withdrawn.
  - **`(created_at)`** would only match an *event-age-driven* pruning variant (delete
    events older than a cutoff, then check each run's state). That variant implements a
    different policy (events of long-running jobs would be pruned before terminal
    completion, contradicting policy B), so `(created_at)` does not serve the recommended
    policy either.
  - **Disposition:** under the recommended policy and the query above, **no new pruning
    index is required** — the existing `(job_id, sequence)` unique index suffices. The
    final index shape is nonetheless **left open** as part of the §5.2 decision: if the
    owner selects a different pruning policy or query shape, the matching index must be
    re-evaluated against real data volumes before the migration is written. No benchmark
    results exist, so this document makes no optimality claim for any shape.
- **Decision boundaries (must be preserved):** the **retention policy and any required
  migration index shape are decided before E1**, because they are part of the `0002`
  migration DDL and its ADR-006 approval scope (§4.8(4) re-lists any index change). The
  **pruning task implementation** (in-process periodic task vs operator-run job) may be
  delivered later — it is implementation, not schema. **Replay-cursor behavior after
  truncation remains a P4f decision** under §5.8.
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
- **Recommendation:** **C + B** — classify at the failure site, exponential backoff via
  `next_attempt_at`, `max_attempts = 3` as the normal per-job default. The backoff
  mechanism is **already settled and not an alternative here**: it is the dedicated
  `next_attempt_at` column (§2.8.7, §4.1); reusing `lease_expires_at` for backoff is
  rejected (Revision 4 removed the obsolete "or reuse of `lease_expires_at` semantics"
  alternative that earlier revisions left in this section — it contradicted §2.7/§2.8.7
  and would reintroduce the recovery-signal/scheduling-signal conflation). What remains
  open is the classification list below and the backoff constants (BASE, cap).
- **Retry classification (refined in Revision 5; a **recommendation requiring owner
  approval** — it does **not** imply every PostgreSQL error is retryable).**
  Classification is SQLSTATE-aware at the failure site and is a **whitelist**: an error
  is retryable *only* if it appears on the retryable list; every other error — including
  database errors outside the listed SQLSTATE classes — is non-retryable by default
  (fail-closed: the job terminates with the error recorded, rather than spinning retries
  on a deterministic fault).

  **Retryable candidates:**

  | Category | Examples | Signal |
  | --- | --- | --- |
  | Embedding-service transient failure | provider unavailable, request timeout, transient server error (5xx) | provider error class |
  | Qdrant transient failure | store unavailable, timeout, transient server error (5xx) | client error class |
  | Transient PostgreSQL connection failure | pool-acquire timeout, connection reset/closed — retryable **only under the uncertain-outcome protocol below** | SQLSTATE class `08` and driver connection errors |
  | PostgreSQL serialization failure | concurrent-update conflict | SQLSTATE `40001` |
  | PostgreSQL deadlock | deadlock detected | SQLSTATE `40P01` |
  | Other explicitly identified transient infrastructure failures | must be individually enumerated at implementation; never inferred | explicit list only |

  **Non-retryable candidates:**

  | Category | Examples |
  | --- | --- |
  | Invalid input | malformed request/command |
  | Missing or invalid identity | project, repository, or branch not found or invalid |
  | Deterministic constraint/data errors | SQLSTATE class `23` (constraint violations), class `22` (data exceptions), class `42` (syntax/object) |
  | Schema incompatibility | schema-gate `schema_incompatible` — fail closed; a retry cannot fix a version mismatch (§4.5) |
  | Authorization or permission failures | denied operation |
  | Cancellation | job cancellation is a terminal outcome (§2.9), not a retryable failure |
  | Deadline exhaustion | `deadline_at` is absolute — see the §2.16 correction and the deadline clarification below |

- **Uncertain PostgreSQL transaction outcomes (clarified in Revision 6; an implementation
  requirement attached to the §5.4 recommendation, not a new decision).** A database
  transaction that ends in a connection failure has three distinct possible outcomes, and
  the design must distinguish them: **confirmed rollback** (the server rejected or
  aborted the transaction and the driver observed it — e.g. an error response received
  before COMMIT was sent, or `40001`/`40P01`, where PostgreSQL rolls the transaction back
  server-side and the connection stays usable); **confirmed commit** (the server
  acknowledged COMMIT); and **unknown outcome** (the connection failed while the
  transaction was in flight or after COMMIT was sent, with no acknowledgment received).
  A connection failure — especially after COMMIT has been sent — **does not prove the
  transaction rolled back**; it may have committed. Requirements:

  1. A connection-level failure with an **unknown outcome must not trigger an
     unconditional blind retry** or blind re-queue that assumes the failed operation left
     no durable trace.
  2. Reconciliation must use a **fresh database connection** — the failed connection
     carries no trustworthy view of what committed.
  3. Reconciliation must inspect **durable, operation-specific evidence** for the run
     being reconciled: the run row (`status`, `attempt`, `lease_epoch`, `worker_id`,
     `last_sequence`), the event rows allocated under `UNIQUE (job_id, sequence)`, and
     the durable effects specific to the operation being reconciled (e.g. committed
     `code_chunks` rows for a chunk-persist transaction; a committed terminal transition
     for a terminal write).
  4. **No single field is a universal outcome oracle.** Checking `status` or
     `last_sequence` alone does not always prove the outcome of every operation — the
     evidence that decides an outcome is operation-specific, and the reconciliation
     logic must be written per operation rather than generalized to one status check.
  5. Reconciliation must **reuse the existing guarantees** wherever applicable:
     conditional transition UPDATEs (§2.7), the `UNIQUE (job_id, sequence)` constraint,
     lease fencing (§2.8.3, §2.8.5), the fenced chunk-write transaction (§2.20), and
     idempotent submit (§2.6). These already make some operations safely replayable and
     make their effects attributable; reconciliation must not duplicate or bypass them.
  6. If the outcome **cannot be conclusively determined** from durable evidence, the
     implementation must not invent a successful rollback and must not repeat a
     non-idempotent operation blindly. The safe default is to **yield to existing lease
     recovery**: the worker stops writing (its next fenced write fails anyway, §2.8.3
     case 7 — a stale worker is silent), and the periodic/startup sweep (§2.8.6)
     reclaims the run via lease expiry like any crashed attempt. Any operation whose
     effects cannot be attributed to a lease generation requires an explicit
     reconciliation mechanism instead, documented at implementation time.
  7. SQLSTATE class `08` remains a retryable candidate **only when this
     uncertain-outcome protocol is respected**; a bare "retry on any `08`" reading is
     rejected. The rest of the classification above is unchanged: `40001` and `40P01`
     remain retryable candidates; deterministic constraint/data errors remain
     non-retryable; unknown errors fail closed; cancellation and deadline exhaustion
     remain terminal; attempts increment only at claim (§2.8.2); backoff uses
     `next_attempt_at`; the absolute deadline is never extended.
  8. **No additional schema is required beyond the already proposed §4.1 /
     `0002_durable_job_events` design.** The evidence fields named in item 3 are split
     across two schema levels: `indexing_runs.status` and per-`run_id` `code_chunks`
     rows already exist in `0001_baseline`; `indexing_runs.attempt`, `lease_epoch`,
     `worker_id`, `last_sequence`, and the `job_events` table under
     `UNIQUE (job_id, sequence)` are introduced by the proposed `0002` migration in
     §4.1. The protocol itself introduces no further column, index, or migration. If a
     future operation's evidence would require additional schema or a materially
     different protocol, that operation must document the gap and stop rather than
     invent an implementation or add a column solely for this clarification.

- **Backoff formula and attempt-number convention (stated precisely).** After the claim
  that just failed, the re-queue sets `next_attempt_at = now() + min(BASE ×
  2^(attempt-1), CAP)`, where `attempt` is the **1-based, post-claim value** written by
  the claim statement (§2.8.2 — the first claim writes `attempt = 1`), so the first
  retry delay is `BASE × 2^0 = BASE`. The claim predicate (§2.7) admits a `pending` row
  only when `next_attempt_at IS NULL OR next_attempt_at <= now()`, so the backoff is
  enforced by the database, not by worker sleep.
- **`max_attempts = 3` is the normal per-job default** (§4.1 column default; the column
  permits a per-job override). It bounds *claims* (§2.8.2) — re-queue and recovery never
  increment it.
- **BASE and CAP are configurable defaults, not hardcoded constants:** recommended
  `BASE = 30s`, `CAP = 10m`, each a named settings key with startup validation
  (`BASE > 0`, `CAP >= BASE`); violating values fail closed at boot.
- **Role of CAP with per-job attempt overrides:** CAP bounds each *individual* backoff
  delay regardless of the job's `max_attempts`; a job with a larger `max_attempts`
  receives the same capped delays — CAP does not scale with `max_attempts` and is never
  raised to accommodate a longer attempt budget.
- **The absolute deadline is never extended by retry scheduling.** Backoff only defers
  `next_attempt_at`; `deadline_at` is an absolute wall-clock bound (§4.1, architecture
  §8.4) that retry scheduling never moves. A job that reaches its deadline is terminally
  failed, not re-queued (§2.16, corrected in Revision 5).
- **Policy invariants this decision must not disturb** (already specified in §2.7,
  §2.8.2, §2.8.3, §2.8.7, §4.1; restated so the §5.4 decision cannot silently reopen
  them): attempt increments **only at claim**; re-queue and recovery never increment;
  `max_attempts` bounds **claims**; retry classification is explicit at the failure site;
  backoff is enforced through `next_attempt_at` in the claim predicate; lease expiry is
  exclusively a lease/recovery concern (§2.8.1) and never a scheduling signal.
- **Postponement cost:** moderate — retry behavior is core to the worker runtime; a
  later change touches the state machine and tests.

### 5.5 Lease expiration and worker recovery parameters

- **Alternatives:** short lease + frequent heartbeat (fast recovery, more writes) vs
  long lease (fewer writes, slow recovery).
- **Recommendation:** lease 120s, heartbeat 30s (progress doubles as heartbeat), startup
  sweep + 30s periodic sweeper. All configurable.
- **Disposition policy (chosen in Revision 4; resolves the §5.5/§7/E0/E4 inconsistency).**
  The proposed defaults above are accepted as **implementation defaults, not owner
  decisions**: they are operational tunables, not contract semantics, and gating E0/E4 on
  them adds review surface without changing behavior. The corresponding requirements that
  make this safe without an owner decision:
  - **Configurability:** every tunable (lease TTL, heartbeat interval, periodic sweeper
    interval, startup sweep on/off) is a named settings key with the §5.5 defaults as
    values; no tunable is hardcoded.
  - **Validation at startup (corrected in Revision 5):** the settings loader rejects
    invalid relations — heartbeat interval must be meaningfully shorter than the lease TTL
    (recommended invariant: `heartbeat ≤ lease TTL / 3`); violations fail closed at boot
    rather than degrading recovery. The previously proposed check "the sweeper interval
    must be at least one heartbeat period" is **removed as a correctness gate**: under
    strict lease expiry (§2.8.1) with `clock_timestamp()` validity predicates (§2.7) and
    the fenced `SELECT … FOR UPDATE` chunk-write fence (§2.20), correctness does not
    depend on the relation between sweeper interval and heartbeat period. A sweeper that
    runs more often than heartbeats cannot steal a live lease (the lease-validity
    predicate rejects it); a sweeper that runs less often cannot corrupt state — it only
    delays recovery of a dead worker's job. Sweeper frequency is therefore an
    operational recovery-latency knob, not a fencing requirement.
  - **Operational guard (recommendation, not a correctness requirement):** keep
    `sweeper_interval ≤ lease_ttl` so that recovery of a dead worker's job begins within
    one lease period of its expiry, bounding worst-case recovery latency. Exceeding this
    bound is a startup **warning** (recovery may be slower than the lease period implies),
    not a fail-closed rejection — it does not affect correctness.
  - **Not an E0 blocker:** §5.5 is therefore **excluded from the E0 owner-decision list**
    (§6.1) and from the §7 pre-implementation decision list; the owner may still override
    the defaults during §7 review, which is an ordinary configuration choice, not a
    decision gate.
- **What is *not* open here (Revision 3):** the lease *semantics* are decided, not
  deferred — strict expiry (§2.8.1), `clock_timestamp()` validity predicates (§2.7), and
  the `SELECT … FOR UPDATE` chunk-write fence (§2.20) are the chosen design and are listed
  in §7 as owner *confirmation* items, not alternatives. Only the *tunables* above are
  implementation defaults under this section's disposition policy.
- **Postponement cost:** none — with the defaults shipped as validated configuration,
  field tuning is a settings change, not a code or owner decision.

### 5.6 Cancellation race conditions

- **Alternatives:** terminal-wins (recommended, §2.9) vs cancel-wins (cancel overrides a
  concurrent success) vs first-writer-wins with explicit conflict error.
- **Recommendation:** **terminal-wins with idempotent no-op cancel** on terminal rows;
  worker re-checks `cancel_requested` inside the completing transaction.
- **Repeated-request semantics belong to this open decision (recorded in Revision 10).**
  §2.9 does not specify what a cancel request does when `cancel_requested` is already
  true — another `JobCancelRequested` event, an idempotent no-event response, or a
  rejection. This is part of the open decision above, is not decided here, and it also
  settles a dependency of the §5.1 rate-check query's scan-cost estimate: only an
  explicit false→true emission rule bounds the number of `JobCancelRequested` events
  per job; if repeated accepted requests each emit an event, that count is unbounded
  by the current catalog between emitted `JobProgress` events.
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
  wire contract. **Revision 4:** this makes §5.10 an explicit gate on **E6** (the REST +
  gRPC job-operations task) — recorded in the E6 dependency column and in the §7
  pre-implementation decision list; it is not an E0 blocker.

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

### 5.13 Schema-gate strictness vs deploy strategy *(new in Revision 2)*

- **Context.** Both schema gates are exact-equality and fail closed (§4.5), so applying
  `0002` forces a maintenance-window deploy (§4.4). A rolling/mixed-version deploy is
  impossible without changing the gates.
- **Alternatives:** (A) keep exact-equality gates and accept the maintenance-window
  deploy (recommended for P4e — simplest, no gate semantics change); (B) relax both
  gates to range acceptance (`0001_baseline ≤ version ≤ 0002_...`) to enable rolling
  deploys; (C) introduce a versioned gate protocol (gates advertise supported ranges) —
  heavier, deferred.
- **Recommendation:** **A** for P4e. The migration is additive DDL with no backfill, so
  the maintenance window is bounded by deploy time. Revisit B/C only if operational
  pressure for zero-downtime schema rollouts materializes.
- **Postponement cost:** none for P4e if A is accepted. Choosing B later is an additive
  code change in both services (gate comparison logic), not a schema change.

---

## 6. Phase 6 — P4e / P4f implementation plan

Dependencies are capability-level (architecture §14.3, plan §8). Schema-gated tasks are
marked; everything else needs only ordinary implementation authorization. **Nothing here
is authorized by this document.**

### 6.1 P4e tasks

| ID | Task | Depends on | Schema approval? | Acceptance criteria (measurable) |
| --- | --- | --- | --- | --- |
| E0 | Owner decisions on §5 items needed before code: coalescing (§5.1) — **decided: explicit owner approval recorded 2026-12-28 (§5.1 decision record)**, retention (§5.2), payload cap (§5.3), retry policy (§5.4), cancel-race rule (§5.6), idempotency scope (§5.7), outbox disposition (§5.12), gate strictness/deploy strategy (§5.13). **Excluded by the §5.5 disposition policy (Revision 4):** lease tunables are validated implementation defaults, not an E0 owner decision — the owner may override the defaults during §7 review, which does not gate E0 | — | No | Each listed item has a recorded owner decision; no recommendation is treated as approved by silence; §5.5 defaults are present as validated settings keys with boot-time relation checks (§5.5) |
| E1 | Migration `0002_durable_job_events` (§4.1) + schema-gate pin updates in Rust and Python (§4.5) | E0 (final column list incl. `next_attempt_at`; retention policy and any required pruning-index shape per §5.2, Revision 5; §5.13 deploy strategy), **separate ADR-006 authorization** | **Yes — items §4.8(1)–(3)** | Migration applies cleanly on a `0001_baseline` database; downgrade documented; **old binaries fail closed against the new schema as expected (§4.5) — the deploy follows the maintenance-window sequence in §4.4**; gate tests pass both directions (§4.7.2) |
| E2 | Application event definitions (`application/events.rs`), commands/queries/results for job operations, new stable error codes + gRPC projections | E0 | No | Event envelope serializes without transport deps; catalog matches §2.3 and obeys the §2.3 contract rules (closed catalog, additive payloads, required/optional split, 4 KB cap); new codes appear in `application/errors.rs` and both projection tables; `proto_contract`/`rest_contract` pins updated and passing |
| E3 | Durable job persistence layer: submit/claim/transition/cancel/recover SQL with fencing; `src/runs.rs` transition table extended (`running → pending`) and job-path transitions converted from read-then-update to conditional UPDATE; all lease-validity predicates use `clock_timestamp()` (§2.7) | E1, E2 | No (consumes E1 schema) | Unit/gated tests: gapless sequence *allocation* under concurrency, fencing rejects stale epochs **and expired leases with the sweeper disabled (§4.7.6)**, `UNIQUE(job_id,sequence)` enforced, idempotent submit replays, claim honors `next_attempt_at` backoff (§4.7.1) |
| E4 | Worker runtime: bounded pool, lease/heartbeat, retry with `next_attempt_at` backoff, deadline, startup + periodic recovery sweep; attempt counted only at claim (§2.8.2); chunk writes via the §2.20 fenced `SELECT … FOR UPDATE` transaction (no lease renewal inside; admission-fenced, completion-not-fenced linearization per §2.8.1); reclaim cleanup deletes prior chunk rows + id-resolved Qdrant points (§2.8.7); lease tunables from validated settings defaults (§5.5) | E3, E0(§5.4, §5.6) | No | Crash-injection test: killed worker's job is recovered via lease expiry, retried ≤ max_attempts *claims*, exactly one terminal event and no competing `JobAttemptFailed`/`JobRecovered` for the same attempt (§2.8.3); chunk-write vs reclaim concurrency test **and the lease-expiry-between-verification-and-commit test (§4.7 item 7)**; in-flight Qdrant batches bounded by the per-batch semaphore (§2.20); worker count bounded by config; no unbounded channel (assert via bounded-capacity constructors); uncertain-outcome retry tested per §4.7 item 9 (no blind retry on unknown PostgreSQL transaction outcome; safe lease-recovery fallback, §5.4) |
| E5 | Async indexing bridge: wire `RepositoryIndexer` into a worker-executed job; synchronous `POST .../index` behavior **unchanged** and routed through the same claim protocol with a synthetic worker id (§2.21) | E4 | No | Existing synchronous integration tests pass unchanged; a sync run is never concurrently claimable by a worker (test); crashed sync request is recovered by the sweep (§2.21); new async path produces the same terminal `IndexRunResult` shape; partial progress visible via run query mid-run |
| E6 | REST + gRPC job operations (§2.18): submit, get, list, cancel, poll events; OpenAPI + proto updated in the same commit | E3, E5, §5.10 route naming (wire contract, Revision 4) | No | `rest_contract` and `proto_contract` extended and green; `transport_conformance` fixtures cover submit/get/cancel/poll parity across both transports (same stable codes, §7.4 projections) |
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

The checklist items below are **distinct authorization acts** and must not be conflated:
(1) reviewing/confirming this design changes no code; (2) authorizing P4e implementation
(tasks E2–E7) is ordinary implementation authorization; (3) the `0002` migration requires
its **separate ADR-006 authorization** with the explicit §4.8 change list; (4) executing
the migration in an environment (`alembic upgrade head`) is a further operational act
listed separately in §4.8(2); (5) P4f (F1–F3) requires its own authorization after E7
acceptance. **Approving the design does not authorize implementation, the migration, or
its execution.**

- [ ] Review and accept (or request changes to) this readiness document, **Revision 6**
      (including the §9 design-review findings and their resolutions — the Revision 2
      table, the Revision 3 subsection, the Revision 4 subsection, the Revision 5
      subsection, and the Revision 6 subsection).
- [ ] Confirm the **one state-machine addition** — `running → pending` retry re-queue
      (§2.5) — as an explicit design decision, including its `src/runs.rs` code change and
      the invariant that no schema CHECK change is required.
- [ ] Confirm the **Revision 3 fencing decisions** (chosen design, listed for
      confirmation — not open alternatives): **strict lease expiry** with
      `clock_timestamp()` validity predicates on every worker write (§2.7, §2.8.1,
      §2.8.3); the **`SELECT … FOR UPDATE` chunk-write fence** as the sole PostgreSQL
      chunk-write mechanism, with an unlocked SELECT explicitly rejected as a fence
      (§2.20, §2.14, §4.3); and the **precise event `schema_version` contract** — single
      integer, no minor version, additive-optional fields do not bump it,
      removal/reinterpretation does, unknown types/versions are skipped (§2.3).
- [ ] Confirm the **Revision 4 linearization semantics** of the strict-expiry contract
      (§2.8.1, §2.20): the lease-validity decision is linearized at the statement-execution
      instant (the locked verification point for chunk writes); PostgreSQL provides **no**
      commit-time predicate re-evaluation and none is claimed; a transaction admitted while
      the lease is valid may commit after expiry without violating the contract; no
      subsequent operation is admitted on an expired lease; and reclaim cleanup deletes
      late-committed chunk rows, preserving the PostgreSQL ownership invariant without a
      design change.
- [ ] Decide the §5 open items needed before implementation: **§5.1 coalescing — decided: explicit owner approval recorded 2026-12-28 (§5.1 decision record); the remaining items below are still open — §5.2
      retention, §5.3 payload cap, §5.4 retry policy, §5.6
      cancellation race, §5.7 idempotency scope, §5.10 REST route naming (gates E6's wire
      contract, Revision 4), §5.12 outbox disposition, §5.13 gate
      strictness / deploy strategy** (§5.8–§5.11 may be deferred to P4f/operations, except
      §5.8 which gates P4f and §5.10 which gates E6). **§5.5 lease tunables are excluded from this list** by the
      §5.5 disposition policy (Revision 4): they ship as validated settings defaults, and
      an override here is an ordinary configuration choice, not an E0/E4 gate.
- [ ] Authorize **P4e implementation** (tasks E2–E7), noting E1's schema dependency.
- [ ] **Separately**, authorize the **`0002` migration under ADR-006** with the explicit
      change list in §4.8 (table, columns incl. `next_attempt_at`, indexes, gate-pin
      updates, deploy ordering per §4.4).
- [ ] **Separately**, authorize **operational execution** of the migration
      (`alembic upgrade head`, §4.8(2)) per environment; this is not implied by the ADR-006
      authorization above.
- [ ] Confirm the synchronous `POST .../index` compatibility constraint (plan §5.4.1) is
      preserved in the authorized implementation scope, including the §2.21 same-claim-
      protocol design for the synchronous path.
- [ ] Acknowledge the **residual Qdrant fencing limitation** (§2.20, §2.8.7): stale
      workers can create bounded orphan points — including in-flight upsert batches that
      land *after* reclaim cleanup — that are deferred to Incremental Indexing Stage 1
      reconciliation; the in-flight window is bounded by the per-batch semaphore; no
      P4e-side orphan sweeping is implemented, and no `lease_epoch`/`run_id` is added to
      the Qdrant payload. P4e claims precise, bounded, identifiable Qdrant effects — not
      complete Qdrant fencing.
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

**Revision 2 verification (2026-12-27, baseline `ceb74c4`):**

- Git state re-verified before editing: `HEAD == origin/main == ceb74c4`
  (`docs: prepare P4e durable jobs implementation readiness`), clean working tree.
  `ceb74c4` is documentation-only; no file under `services/` differs between `2454d62`
  and `ceb74c4`, so all §1 source facts remain valid at the Revision 2 baseline.
- `src/runs.rs:29-35` transition map re-read: `pending → [running, failed, cancelled]`,
  `running → [succeeded, failed, cancelled]`, terminal admits nothing; `running → pending`
  is rejected today. `transition()` re-read: read-then-unconditional-UPDATE, no
  optimistic-concurrency predicate — the basis for the §2.5 invariant 1 and §2.14
  conditional-UPDATE requirement.
- `src/chunks.rs:165` re-read: chunk ids are random `Uuid::now_v7()` per insert;
  combined with `uq_code_chunks_run_ordinal` unique `(run_id, ordinal)` in
  `0001_baseline.py`, this falsifies the Revision 1 "UUIDv7 idempotency" claim and
  motivates the §2.8.7 cleanup step.
- `src/indexing.rs` pipeline re-read: claim-adjacent flow (`create_run` → `start_run` →
  batch flush), Qdrant point id = chunk id, PostgreSQL-first write order — the basis for
  the §2.20 fencing analysis.
- `src/application/service.rs:94-118` re-read: synchronous index flow — the basis for
  §2.21.
- Schema gates re-read in source: `src/pg.rs:19` and
  `services/code-memory/src/code_memory/database/schema.py:19` both pin
  `EXPECTED_SCHEMA_REVISION = "0001_baseline"` with exact-equality fail-closed comparison
  — the basis for the §4.4/§4.5 deployment-ordering correction and §5.13.
- Incremental-indexing plan §7.6 deletion rule and OD-8 (APPROVED) / OD-9 (DEFERRED)
  re-confirmed present and **unmodified**; §2.20 references them without change.
- Revision 2 changed **only** this documentation file. **No Rust source, Python source,
  Cargo manifest, proto, OpenAPI document, SQL migration, database, Qdrant, Redis,
  Compose, or Dashboard artifact was created, modified, or executed.** No
  owner-decision status changed; no recommendation was converted to an approval.

**Revision 3 verification (2026-12-27, baseline `79dac48`):**

- Git state re-verified before editing: `HEAD == origin/main == 79dac48`
  (`docs: harden P4e durable jobs design`), clean working tree; `git fetch` confirmed the
  remote had not advanced. `79dac48` is documentation-only, so all §1/§8 source facts
  remain valid at the Revision 3 baseline.
- Source facts re-read and unchanged: `src/runs.rs:29-35` transition map and
  read-then-unconditional-UPDATE `transition()`; `src/chunks.rs:165` random UUIDv7 chunk
  ids; `src/indexing.rs` batch flow (PostgreSQL-first, Qdrant point id = chunk id,
  per-batch semaphore); `src/application/service.rs:94-118` synchronous index flow;
  `src/pg.rs:19` and `database/schema.py:19` exact-equality fail-closed schema gates;
  `0001_baseline.py` constraints (`uq_indexing_runs_active`, `uq_code_chunks_run_ordinal`,
  status CHECK enumerates values only).
- Incremental-indexing plan §7.6 three-condition deletion rule, OD-8 (APPROVED), and
  OD-9 (DEFERRED) re-confirmed present and **unmodified**; §2.8.7/§2.20 reference them
  without change, and no `lease_epoch`/`run_id` payload field is introduced.
- Revision 3 changed **only** this documentation file. **No Rust source, Python source,
  Cargo manifest, proto, OpenAPI document, SQL migration, database, Qdrant, Redis,
  Compose, or Dashboard artifact was created, modified, or executed.** No migration was
  written or run; no re-indexing or operational cleanup was performed; no
  owner-decision status changed; no recommendation was converted to an approval.

**Revision 4 verification (2026-12-27, baseline `bd11dac`):**

- Git state re-verified before editing: `HEAD == origin/main == bd11dac`
  (`docs: close P4e lease fencing gaps`), clean working tree, no untracked files;
  `git fetch` confirmed the remote had not advanced. `bd11dac` is documentation-only, so
  all §1/§8 source facts remain valid at the Revision 4 baseline.
- Full-document consistency audit performed: strict-expiry wording; every lease-validity
  predicate (all use `clock_timestamp()`; `now()` remains only for `next_attempt_at`
  eligibility and `started_at`, per §2.7); chunk-write lock/transaction boundaries
  (§2.14, §2.20, §4.3); Qdrant in-flight upsert limitations (§2.8.7, §2.20 — statement not
  weakened); `next_attempt_at`/retry semantics and attempt counting (§2.7, §2.8.2,
  §2.8.7, §4.1 — the stale §5.4 `lease_expires_at`-reuse alternative removed); event
  versioning (§2.3); cancellation authority (§2.9); outbox disposition (§2.14, §5.12);
  migration/schema-gate deployment order (§4.4, §4.5); E0–E7 dependencies and the §7
  checklist (now mutually consistent: §5.5 excluded from E0/E4 gating; §5.10 route naming
  added as an explicit E6 gate and §7 pre-implementation item; the separate
  design-confirmation / implementation-authorization / ADR-006 / operational-execution /
  P4f authorization acts made explicit in §7).
- The §4.7 item 7 lease-expiry-between-verification-and-commit test was checked against the
  documented linearization semantics: it asserts commit of an admitted transaction,
  rejection of post-expiry admission, sweeper blocking on the row lock, and cleanup of
  late-committed rows — and explicitly does **not** assert a commit-time predicate
  re-evaluation, because PostgreSQL provides no such mechanism.
- Incremental-indexing plan §7.6 three-condition deletion rule, OD-8 (APPROVED), and
  OD-9 (DEFERRED) re-confirmed present and **unmodified**.
- Revision 4 changed **only** this documentation file. **No Rust source, Python source,
  Cargo manifest, proto, OpenAPI document, SQL migration, database, Qdrant, Redis,
  Compose, or Dashboard artifact was created, modified, or executed.** No migration was
  written or run; no re-indexing or operational cleanup was performed; no
  owner-decision status changed; no recommendation was converted to an approval.

**Revision 5 verification (2026-12-28, baseline `c9da176`):**

- Git state re-verified before editing: `HEAD == origin/main == c9da176`
  (`docs: resolve final P4e consistency gaps`), clean working tree, no untracked files;
  `git fetch` confirmed the remote had not advanced. `c9da176` is documentation-only, so
  all §1/§8 source facts remain valid at the Revision 5 baseline.
- Source facts re-verified against the code: the worker-count settings key is
  `INDEXING_WORKERS` (`services/code-memory-rs/src/config.rs` — range-validated 1–64,
  default 1; `compose.yaml` sets `INDEXING_WORKERS: 1`; `src/indexing.rs` uses
  `DEFAULT_INDEXING_WORKERS`). `CORE_INDEXING_WORKERS` does not exist anywhere in the
  repository; the document's use of that name was an error, corrected in §2.7, §2.8.7,
  §2.20, and annotated in the §9 R3-3 historical record.
- Retention index re-validation performed against the concrete §5.2 pruning query: the
  earlier `(job_id, created_at)` recommendation is retracted because the query is
  run-driven (terminal-status + terminal-completion predicates on `indexing_runs`, join
  on `job_id`) and carries no event-age predicate; the existing `UNIQUE (job_id,
  sequence)` index serves the join; `(created_at)` only matches an event-age-driven
  variant that would contradict policy B. No benchmark exists; no optimality is claimed;
  the final index shape is left open as part of the §5.2 decision before E1 (§4.8(4)
  re-lists any index change under ADR-006).
- Retry-classification refinement checked for consistency with the settled contract:
  attempt increments only at claim; re-queue/recovery never increment; `max_attempts`
  bounds claims; backoff via `next_attempt_at`; lease expiry remains exclusively a
  lease/recovery concern. The §2.16 correction (`deadline_at` exhaustion is terminal and
  non-retryable) is consistent with the absolute-deadline semantics of §4.1 and
  architecture §8.4, and with the §5.4 "deadline is never extended" clarification.
- §5.5 correction checked against the fencing design: with strict expiry (§2.8.1),
  `clock_timestamp()` predicates (§2.7), and the fenced chunk-write transaction (§2.20),
  no correctness property depends on the sweeper-interval-to-heartbeat relation; the
  removed check was a validation heuristic, not a contract. The R4-3 historical record is
  annotated (not rewritten) so the revision history stays truthful.
- Cross-section audit performed: §2.7, §2.8, §2.8.7, §2.14, §2.16, §2.20, §4.1, §4.6,
  §4.8, §5.1–§5.13, §6.1, §7, §9 — no recommendation was converted to an approval;
  PD-28 remains a recommendation (outbox disposition unchanged); ADR-006 remains
  operator-authorized with the §4.8 change list; E1's dependency column carries the
  §5.2 retention/index decision; P4f authorization remains a separate act; synchronous
  `POST .../index` compatibility remains mandatory. OD-8 (APPROVED), OD-9 (DEFERRED),
  PD-6, PD-25, MBR-01…MBR-11, and the incremental-indexing §7.6 deletion rule are
  untouched.
- Revision 5 changed **only** this documentation file. **No Rust source, Python source,
  Cargo manifest, proto, OpenAPI document, SQL migration, database, Qdrant, Redis,
  Compose, or Dashboard artifact was created, modified, or executed.** No migration was
  written or run; no re-indexing or operational cleanup was performed; no
  owner-decision status changed; no recommendation was converted to an approval.

**Revision 6 verification (2026-12-28, baseline `6b8f7c8`):**

- Git state re-verified before editing: `HEAD == origin/main == 6b8f7c8`
  (`docs: refine P4e owner-decision recommendations`), clean working tree, no untracked
  files; `git fetch` confirmed the remote had not advanced. `6b8f7c8` is
  documentation-only, so all §1/§8 source facts remain valid at the Revision 6 baseline.
- §5.2 allowlist refinement checked against the event catalog (§2.3) and the pruning
  query: the query predicate changed from `event_type NOT IN (terminal classes)` to
  `event_type IN ('JobProgress')` (the proposed allowlist); eligibility remains anchored
  at terminal completion (`COALESCE(finished_at, updated_at)`); bounded-batch
  structure, the 30-day default, retention of run rows + terminal events, and the index
  analysis (run-driven query; `UNIQUE (job_id, sequence)` suffices; `(job_id,
  created_at)` remains retracted; no new pruning index required) are unchanged. The
  §4.1 `created_at` note ("pruning uses this") was corrected — the query carries no
  `created_at` predicate. §2.13, §4.6, and §4.7 item 4 aligned with allowlist
  semantics; no `NOT IN` pruning predicate remains anywhere in the document.
- §5.4 uncertain-outcome protocol checked against the schema: every evidence field
  named (`status`, `attempt`, `lease_epoch`, `worker_id`, `last_sequence`, `job_events`
  under `UNIQUE (job_id, sequence)`, `code_chunks` per `run_id`) is provided by the
  proposed §4.1 `0002_durable_job_events` design, so no additional column, index, or
  migration is introduced beyond that migration — `indexing_runs.status` and per-`run_id`
  `code_chunks` already exist in `0001_baseline`, while `attempt`, `lease_epoch`,
  `worker_id`, `last_sequence`, and `job_events` are part of the proposed `0002` schema
  (the original Revision 6 wording attributed all of these fields to `0001_baseline`;
  that attribution was factually wrong and is corrected here, in §5.4 item 8, and in
  §9 R6-2 — see the Revision 7 entry below); no operation-specific evidence gap was
  found in the current design. The classification
  is unchanged (`40001`/`40P01` retryable; classes `23`/`22`/`42` and all unlisted
  classes non-retryable; unknown errors fail closed; cancellation and deadline
  exhaustion terminal; attempt increments only at claim; backoff via `next_attempt_at`;
  the absolute deadline is never extended). §2.8.7 and §2.16 cross-referenced; §4.7
  item 9 adds the test; the §6.1 E4 acceptance criteria updated.
- Cross-section consistency verified: §5.2 ↔ §2.13 ↔ §4.1 ↔ §4.6 ↔ §6.1 (E0/E1/E7) ↔
  §7 checklist agree on allowlist semantics; §5.4 ↔ §2.8.7 ↔ §2.16 ↔ §4.7 item 9 ↔
  §6.1 E4 agree that class `08` is retryable only under the uncertain-outcome protocol;
  the revision history (header, §8, §9) describes both clarifications.
- Revision 6 changed **only** this documentation file. **No Rust source, Python source,
  Cargo manifest, proto, OpenAPI document, SQL migration, database, Qdrant, Redis,
  Compose, or Dashboard artifact was created, modified, or executed.** No migration was
  written or run; no owner-decision status changed (PD-6, PD-25, PD-26…PD-29,
  MBR-01…MBR-11, OD-8 APPROVED, OD-9 DEFERRED, and the §7.6 deletion rule untouched);
  no recommendation was converted to an approval; no E-task, migration, infrastructure,
  or P4f work was performed.

**Revision 7 verification (2026-12-28, baseline `2479d4c`):**

- Git state re-verified before editing: `HEAD == origin/main == 2479d4c`
  (`docs: clarify P4e retention and retry outcomes`), clean working tree, no untracked
  files; `git fetch` confirmed the remote had not advanced.
- The `0001_baseline` migration
  (`services/code-memory/alembic/versions/0001_baseline.py`) was inspected directly.
  Confirmed present in `0001_baseline`: `indexing_runs.status` (with
  `ck_indexing_runs_status`, `uq_indexing_runs_active`) and `code_chunks.run_id` (with
  `uq_code_chunks_run_ordinal` and the run-provenance FK). Confirmed **absent** from
  `0001_baseline`: `indexing_runs.attempt`, `lease_epoch`, `worker_id`,
  `last_sequence` (and every other §4.1 extended column), and the `job_events` table —
  all introduced only by the proposed `0002_durable_job_events` migration in §4.1.
- The Revision 6 attribution error was located and corrected in three places: §5.4 item
  8, the §8 Revision 6 verification bullet above, and §9 R6-2. Each now distinguishes
  the fields already present in `0001_baseline` from those in the proposed §4.1 /
  `0002` schema, and states that the uncertain-outcome protocol requires **no
  additional** migration or schema beyond the already proposed `0002` design.
- Technical conclusions preserved: the reconciliation requirements are unchanged
  (fresh connection for unknown transaction outcomes; durable, operation-specific
  evidence; no universal status-field outcome oracle; no blind retry or blind re-queue;
  existing fencing and idempotency guarantees remain mandatory; lease recovery remains
  the safe fallback when the outcome cannot be conclusively determined; class `08`
  remains retryable only under the protocol).
- Consistency review passed: §4.1 contains all fields the protocol names; §4.8 still
  lists the complete ADR-006 migration scope (items 1–4); §6.1 E1 still depends on E0
  (final column list incl. `next_attempt_at`; §5.2 retention policy and pruning-index
  shape; §5.13 deploy strategy) plus separate ADR-006 authorization; E0-4 remains a
  behavior/retry-policy decision, not a schema-shape decision; no recommendation became
  approved; Revision 6's technical conclusions are intact.
- Revision 7 changed **only** this documentation file. **No Rust source, Python source,
  Cargo manifest, proto, OpenAPI document, SQL migration, database, Qdrant, Redis,
  Compose, or Dashboard artifact was created, modified, or executed.** No migration was
  written or run; no E-task, migration, infrastructure, or P4f work was started; no
  owner-decision status changed (PD-6, PD-25, PD-26…PD-29, MBR-01…MBR-11, OD-8
  APPROVED, OD-9 DEFERRED, and the incremental-indexing §7.6 deletion rule untouched).

**Revision 8 verification (2026-12-28, baseline `965c3a9`):**

- Git state re-verified before editing: `HEAD == origin/main == 965c3a9`
  (`docs: correct P4e baseline schema attribution`), clean working tree; `git fetch`
  confirmed the remote had not advanced.
- §5.1 refined: the Option B recommendation is now stated precisely — coalescing scope
  (`JobProgress` only; future types require explicit classification), rate semantics
  (maximum 1 emitted `JobProgress` per job per second; not a minimum frequency; no
  artificial emission; suppressed reports superseded by latest cumulative counters),
  persistence/sequence semantics (producer-side suppression only; emitted events never
  overwritten or deleted; sequences allocated only for emitted events; gapless allocation
  distinct from gapless retained storage), counter semantics (§2.10 same-transaction
  update preserved; brief staleness stated; run row authoritative; no independent
  counter-write path without separate justification and owner decision), terminal
  semantics (no mandatory final flush; terminal events never delayed or suppressed; no
  new payload contract).
- Rate-enforcement analysis added: a process-local throttle is per-process and **cannot
  guarantee** the per-job bound across worker restart, lease-recovery reclaim, or retry
  re-queue (the new attempt may emit immediately); the lock-scoped durable check inside
  the existing sequence-allocation transaction (§2.11 job-row lock) **can** guarantee it
  with no schema change, using the already-proposed §4.1 `job_events.created_at`
  (server-side, no clock skew) and `event_type`, scanned per job under
  `UNIQUE (job_id, sequence)`. The limitation of the weak form is documented rather than
  papered over; no column, index, or migration is added under either form.
- Consistency review: §2.3 catalog row for `JobProgress` now marks coalescibility as
  conditional on the open E0-1 decision with explicit future-type classification; §2.10
  states the brief-staleness consequence and the no-independent-counter-path rule; §2.11,
  §2.14, §2.15, §2.16, §5.2, and §6.1 (E0/E3/E4) required no changes — the refined §5.1
  is consistent with gapless allocation, same-transaction event/counter commits, bounded
  queues, and the E0 gating of E3/E4. The architecture document was **read only**; its
  §6.5 invariants are preserved and its §6.6 questions remain unresolved (not
  reinterpreted as decisions).
- **E0-1 remains OPEN.** The refinement is a recommendation, not an approval; no
  recommendation became approved; E0 is not complete; E1/E3/E4/P4f are not authorized.
  Remaining owner choices (recorded in §5.1): accept the 1/s maximum rate; weak vs strong
  rate enforcement across restarts; accept brief counter staleness.
- Revision 8 changed **only** this documentation file. **No Rust source, Python source,
  Cargo manifest, proto, OpenAPI document, SQL migration, database, Qdrant, Redis,
  Compose, or Dashboard artifact was created, modified, or executed.** No migration was
  written or run; no owner-decision status changed (PD-6, PD-25, PD-26…PD-29,
  MBR-01…MBR-11, OD-8 APPROVED, OD-9 DEFERRED, and the incremental-indexing §7.6
  deletion rule untouched).

**Revision 9 verification (2026-12-28, baseline `be8ff17`):**

- Git state re-verified before editing: `HEAD == origin/main == be8ff17`
  (`docs: refine P4e E0-1 coalescing recommendation (Revision 8, still open)`), clean
  working tree; `git fetch` confirmed the remote had not advanced.
- **Query audit (§5.1, §4.1).** The strong-form rate check
  (`SELECT created_at FROM job_events WHERE job_id=$j AND event_type='JobProgress'
  ORDER BY sequence DESC LIMIT 1`) was audited against the proposed §4.1 schema. The
  only available index is `UNIQUE (job_id, sequence)`: it serves the `job_id` equality
  and the descending `LIMIT 1` as a backward index scan without a sort, but
  `event_type` is not in the index, so each candidate row needs a heap fetch and a
  filter. Revision 8's unqualified "bounded" claim is corrected: cost is linear in the
  event rows between the job's latest sequence and its most recent `JobProgress`; under
  the current catalog that span is lifecycle events only (`JobStarted` per claim,
  `JobAttemptFailed` **or** `JobRecovered` per re-queue, at most one
  `JobCancelRequested`, terminal event once), bounded by `max_attempts` (default 3),
  and suppressed reports are never inserted — a reasoned estimate, **not a benchmark**;
  no performance measurement is claimed. A possible future auxiliary index
  (`(job_id, event_type, sequence)`) if the catalog grows high-frequency non-progress
  types is recorded as a schema-design dependency requiring separate review and
  authorization; **no index or migration is added by this document**. Retention pruning
  (§5.2) cannot interfere: it deletes events only for terminal runs, while the check
  matters only for active jobs. **[Superseded in part in Revision 10 — the "at most one
  `JobCancelRequested`" count and the `max_attempts` (default 3) bound in this bullet
  assume unspecified behavior: repeated cancel-request emission semantics (§5.6/E0-5)
  and the per-job override retry policy (§5.4) remain open, so the span is not proven
  to be a small constant. See §5.1 (Revision 10 qualification) and the Revision 10
  verification entry.]**
- **Timestamp semantics corrected (§5.1, §4.1, §2.10).** `now()`/`transaction_timestamp()`
  is frozen at BEGIN; a progress transaction that waits on the job-row lock would carry
  a stale timestamp, and a concrete interleaving was constructed showing two emitted
  events 0.3s apart passing a ≥1s check evaluated with `now()`. The corrected contract:
  the rate predicate `clock_timestamp() - last_progress.created_at >= interval '1
  second'` is evaluated **after** acquiring the job-row lock, and the INSERT writes
  `created_at` with `clock_timestamp()` — both server-side in the same locked
  transaction on a single PostgreSQL server. No client-clock dependency, no inter-worker
  clock-skew dependency, no process-local authority, and no weakening of fencing
  (§2.8.3) or sequence allocation (§2.11). The `created_at` insertion-time contract is
  noted in §4.1 as a refinement of how the proposed column is populated — not a schema
  change.
- **Terminal counter contract made explicit (§5.1, §2.10, §2.14).** Verified that the
  previously existing terminal-transaction descriptions (§2.14 "Terminal" row, §2.9)
  never mentioned counter updates, so Revision 8's "as it does today" was unsupported.
  The contract is now explicit: the worker-driven fenced terminal transaction commits
  the final cumulative `files_indexed`/`chunks_total` **in the same fenced UPDATE** as
  the terminal state, plus the terminal event, in one transaction under the job-row
  lock — a committed terminal state never exists without its final counters and its
  terminal event; a zero-row predicate match writes nothing, counters included;
  terminal-wins and fencing unchanged. The request-handler cancel path commits
  `cancelled` + `JobCancelled` without counter updates (the handler holds no
  authoritative final values); the last committed progress counters stand. No mandatory
  final `JobProgress` flush; no new terminal-event payload contract.
- **Heartbeat hazard closed (§5.1, §2.14).** Progress coalescing suppression skips the
  event INSERT and the counter UPDATE but **never** the heartbeat columns: a worker
  that stopped heartbeating while suppressing progress reports would have its lease
  expire and trigger recovery churn (§2.8). The §2.14 "Progress" row now says so.
- **Counter-staleness language corrected (§5.1, §2.10).** The Revision 8 claim "at most
  one rate-window of work is not yet reflected" is withdrawn — the 1/s cap does not
  bound staleness. Three distinct causes are now separated: rate-limit suppression
  (magnitude bounded by worker throughput in the interval, not by the cap), reporting
  cadence (batch-boundary reporting is independent of the cap), and idleness (nothing
  to go stale). No strict maximum staleness duration is claimed; the run row remains
  authoritative; staleness resolves at the terminal transaction.
- **Recommended policy preserved (§5.1).** Option B; `JobProgress`-only coalescing;
  maximum one emitted event per job per second; strong enforcement preferred; emitted
  events durable and never overwritten; sequences allocated only for emitted events;
  lifecycle/recovery/cancellation/terminal events never coalesced; no mandatory final
  flush; no independent counter-write path. All three E0-1 owner choices remain
  explicit: accept the 1/s maximum; weak vs strong enforcement across worker lifecycle
  boundaries; accept the documented staleness behavior.
- **Cross-document consistency rechecked:** §2.3 (catalog unchanged), §2.8 (recovery/
  lease semantics consistent — the strong check reads durable DB state, so attempt
  boundaries do not reset the bound), §2.9 (cancel paths consistent with the new
  terminal contract), §2.10, §2.11 (sequence allocation untouched), §2.14 (two rows
  refined), §2.15 (unchanged), §4.1 (`created_at` note only), §5.1, §5.2 (pruning
  unaffected — run-driven, terminal-only), §6.1 (E0/E3/E4 gating unchanged). The
  architecture document was **read only**; its §6.5 invariants (per-job strictly
  increasing sequences, at-least-once with `(job_id, sequence)` dedup, explicit
  retention truncation) are preserved, and its §6.6 questions remain unresolved — not
  reinterpreted as decisions.
- **E0-1 remains OPEN.** The audit is a recommendation refinement, not an approval; E0
  is not complete; E1/E3/E4/P4f are not authorized; no implementation, migration, or
  schema authorization was performed.
- Revision 9 changed **only** this documentation file. **No Rust source, Python source,
  Cargo manifest, proto, OpenAPI document, SQL migration, database, Qdrant, Redis,
  Compose, or Dashboard artifact was created, modified, or executed.** No migration was
  written or run; no owner-decision status changed (PD-6, PD-25, PD-26…PD-29,
  MBR-01…MBR-11, OD-8 APPROVED, OD-9 DEFERRED, and the incremental-indexing §7.6
  deletion rule untouched).

**Revision 10 verification (2026-12-28, baseline `c4ace8f`):**

- Git state re-verified before editing: `HEAD == origin/main == c4ace8f`
  (`docs: audit P4e E0-1 rate enforcement and terminal counters (Revision 9, still open)`), clean
  working tree; `git fetch` confirmed the remote had not advanced.
- **Repeated-cancellation-request audit (§2.9, §2.14, §2.3, §5.6).** Verified that the
  documented contract specifies only the single cancel request: §2.9's table and race
  description, the §2.14 "Cancel request" row, and the §2.3 `JobCancelRequested` catalog
  row all describe one request setting `cancel_requested = true` and emitting one event,
  and none specifies what happens when the flag is already true (another event, an
  idempotent no-event response, or a rejection). Revision 9's "at most one
  `JobCancelRequested`" per rate-check span is therefore unsupported, and idempotency is
  **not** assumed. The dependency is documented explicitly in §2.9, §2.3, §2.14, §5.6,
  and §5.1: if E0-5 (§5.6) establishes that only the false→true transition emits
  `JobCancelRequested`, the span's cancellation contribution is bounded to one event per
  job; if repeated accepted requests each emit an event, their number between emitted
  `JobProgress` events is not bounded by the current catalog. **No repeated-request
  behavior was decided** — resolving it is part of the open §5.6 E0 decision.
- **Attempt-bound correction (§5.1; cross-checked against §2.8.2, §2.8.7, §4.1, §5.4).**
  Revision 9's "number of attempts bounded by `max_attempts` (default 3)" conflated the
  recommended default with a global bound. The corrected language distinguishes: a
  **finite per-job configured** attempt limit; the **recommended default of 3**; the
  explicitly possible **per-job override** (§4.1 column); the **absence of an approved
  global upper bound**; and the resulting effect on the worst-case scan length — it
  scales with the job's configured attempt budget, not with the default. The §5.4 retry
  policy (classification, constants, override policy) remains open; no retry decision was
  made and no new maximum was imposed. §2.8.2/§2.8.7/§4.1/§5.4 were inspected and
  already state the per-job nature correctly; only §5.1's estimate required correction
  (plus the Revision 9 §8 annotation).
- **Index reassessment (§5.1).** The proposed query and the existing
  `UNIQUE (job_id, sequence)` index are preserved for analysis: the index supports the
  `job_id` lookup and descending-sequence traversal without a sort; `event_type` is not
  part of the index, so candidate rows require a heap-fetch filter; scan cost depends on
  the number of non-`JobProgress` events after the last `JobProgress` event, which is
  **not proven to be a small constant** until the cancellation-event and retry-limit
  semantics above are settled. Two future candidate shapes are compared conceptually —
  a partial `(job_id, sequence DESC) WHERE event_type = 'JobProgress'` index (closest
  fit for this query; no per-row filter; serves this query shape only; additional index
  on the hot insert path) and a composite `(job_id, event_type, sequence)` (general;
  also serves future `event_type`-scoped access; larger over all event rows) — with **no
  measured performance claimed and no shape adopted**. Any future index remains a
  separately reviewed schema-design dependency requiring the applicable ADR-006
  authorization (§4.8(4) re-listing); **no index, migration, or schema change was added.**
- **Strong correctness guarantee preserved (§5.1).** Nothing in this correction weakens
  the recommended lock-scoped durable enforcement: the job-row lock is still acquired
  before the rate check; the comparison and `created_at` insertion still use
  server-side `clock_timestamp()`; the bound remains a maximum of one emitted
  `JobProgress` per job per second; there is no client-clock dependency and no
  process-local authority; fencing (§2.8.3) and sequence allocation (§2.11) are
  untouched; heartbeats are still updated even when a progress event is suppressed;
  emitted events remain durable and are never overwritten; and the Revision 9 terminal
  counter/transaction semantics are unchanged. The rate-check correctness argument was
  not altered — only its performance cost is now qualified.
- **Owner-decision boundaries.** The three existing E0-1 owner choices in §5.1 are
  unchanged (accept the 1/s maximum rate; weak vs strong enforcement; accept the
  documented staleness behavior). The dependencies affecting the rate-check performance
  estimate are explicitly identified: (1) E0-5 cancellation-event
  idempotency/duplication semantics (§5.6); (2) the §5.4 retry-limit and per-job
  override policy; (3) any future schema/index decision. No schema/index decision was
  added to the approved architecture.
- **Cross-document consistency rechecked:** §2.3 (catalog row annotated; contract rules
  unchanged), §2.8.2/§2.8.7 (attempt contract unchanged — per-job bound already stated
  correctly), §2.9 (repeated-request gap documented; fencing and terminal-wins
  unchanged), §2.10, §2.11 (sequence allocation untouched), §2.14 ("Cancel request" row
  annotated; other rows unchanged), §4.1 (no change — the `max_attempts` row already
  records the per-job override), §4.8 (unchanged; the future-index dependency references
  its item 4), §5.1, §5.4 (inspected, no change), §5.6 (repeated-request scope recorded
  within the open decision), §6.1 (E0/E3/E4 gating unchanged). The architecture document
  was **read only**; its §6.5 invariants are preserved and its §6.6 questions remain
  unresolved — not reinterpreted as decisions.
- **E0-1 remains OPEN.** This correction is a recommendation refinement, not an approval;
  E0 is not complete; E1/E3/E4/P4f are not authorized; no implementation, migration, or
  schema authorization was performed; no owner decision (E0-5, §5.4, or any future index)
  was made.
- Revision 10 changed **only** this documentation file. **No Rust source, Python source,
  Cargo manifest, proto, OpenAPI document, SQL migration, database, Qdrant, Redis,
  Compose, or Dashboard artifact was created, modified, or executed.** No migration was
  written or run; no owner-decision status changed (PD-6, PD-25, PD-26…PD-29,
  MBR-01…MBR-11, OD-8 APPROVED, OD-9 DEFERRED, and the incremental-indexing §7.6
  deletion rule untouched).

**Revision 11 verification (2026-12-28, baseline `7db1c00`):**

- Git state re-verified before editing: `HEAD == origin/main == 7db1c00`
  (`docs: qualify P4e E0-1 rate-check scan cost (Revision 10, still open)`), clean
  working tree; `git fetch` confirmed the remote had not advanced.
- **Conditional scan-bound correction (§5.1).** Revision 10 qualified the two span
  terms (repeated cancellation events; per-job attempt bound) but left the closing
  "What remains firm" paragraph asserting that "the whole span is finite for any finite
  configured `max_attempts`" — too strong while repeated `JobCancelRequested` emission
  remains unresolved. The paragraph now distinguishes the finite **lifecycle-event
  contribution** (finite for any finite configured `max_attempts`) from the
  **complete-span finiteness claim**, which is explicitly conditional on the two E0-5
  outcomes: **(A)** false→true-only emission → at most one `JobCancelRequested` per job
  → whole span finite under the documented catalog for any finite configured
  `max_attempts`; **(B)** per-request emission → count not bounded by the current
  contract → finite `max_attempts` does **not** establish a finite upper bound for the
  complete event span and the worst-case scan length remains unbounded by the current
  documented contract. Neither outcome is assumed; no idempotency is presumed; the
  per-job `max_attempts` distinction (finite per-job configured limit; recommended
  default 3; possible per-job override; no approved global upper bound; §5.4 open) is
  restated as applying under both outcomes.
- **Consistency audit result.** No other statement unconditionally claims the complete
  scan span is finite or bounded: §2.9 "Repeated cancel requests (unspecified)", §2.3's
  annotated `JobCancelRequested` catalog row, §2.14's annotated "Cancel request" row,
  §5.6's repeated-request scope bullet, and the Revision 10 §8 entry all already
  qualify the behavior as unresolved. The Revision 9 §8 query-audit bullet retains its
  Revision 10 superseded-in-part annotation; Revision 8/9 header records are historical
  and unaltered. The Revision 10 header note's phrase "directly bounds (or fails to
  bound)" already describes the conditional and was left unchanged.
- **Unchanged guarantees.** The recommended Option B policy; `JobProgress`-only
  coalescing; the ≤1 emitted `JobProgress` per job per second bound; strong lock-scoped
  rate enforcement; the `clock_timestamp()` rate-predicate and insertion contract
  (evaluated after acquiring the job-row lock); heartbeat updates under suppression;
  fencing (§2.8.3) and sequence allocation (§2.11); terminal-counter semantics (§2.10,
  §2.14); the existing `UNIQUE (job_id, sequence)` index analysis; and the two
  conceptual candidate-index comparisons are all unchanged.
- **E0-1 remains OPEN.** This correction is a consistency fix to a recommendation's
  reasoning, not an approval; E0 is not complete; E1/E3/E4/P4f are not authorized; E0-5
  (§5.6) and §5.4 remain undecided; no index, schema, or migration decision was made or
  adopted.
- Revision 11 changed **only** this documentation file. **No Rust source, Python source,
  Cargo manifest, proto, OpenAPI document, SQL migration, database, Qdrant, Redis,
  Compose, or Dashboard artifact was created, modified, or executed.** No migration was
  written or run; no owner-decision status changed (PD-6, PD-25, PD-26…PD-29,
  MBR-01…MBR-11, OD-8 APPROVED, OD-9 DEFERRED, and the incremental-indexing §7.6
  deletion rule untouched).

**Revision 12 verification (2026-12-28, baseline `910369e`):**

- **Approval basis.** The repository owner **explicitly approved** the exact §5.1
  recommendation — obtained directly from the owner before any edit was written. No
  approval was inferred from this document, from the Revision 8–11 records, or from any
  prior recommendation.
- Git state re-verified before editing: `HEAD == origin/main == 910369e`
  (`docs: qualify P4e E0-1 conditional scan bound (Revision 11, still open)`), clean
  working tree including untracked files; `git fetch` confirmed the remote had not
  advanced.
- **E0-1 decision recorded (§5.1 decision record).** The three previously open E0-1
  choices are recorded as approved: (1) **Policy B** — producer-side suppression of
  `JobProgress` only, maximum one emitted `JobProgress` per job per second; suppressed
  reports not persisted; emitted events durable and never overwritten/deleted; sequences
  allocated only for emitted events; all other catalogued events never coalesced; future
  types require explicit classification. (2) **Strong lock-scoped durable enforcement** —
  job-row lock acquired before the rate check; rate predicate evaluated and `created_at`
  written with `clock_timestamp()` after lock acquisition; fencing (§2.8.3), sequence
  allocation (§2.11), and heartbeat guarantees preserved; no client clocks or
  process-local throttles as enforcement authority. (3) **Documented counter-staleness
  accepted** — no strict maximum staleness duration; rate-suppression / reporting-cadence /
  idleness remain distinct causes; run row authoritative; worker-driven fenced terminal
  transaction commits final cumulative counters atomically with terminal state and terminal
  event; no mandatory final `JobProgress` flush.
- **Status lines updated consistently.** Header Revision 12 note; §5.1 title and
  recommendation label; §5 intro exception; §2.3 `JobProgress` catalog row; §2.10
  counter-commit wording; §2.14 Progress transaction row; §4.1 `created_at` Revision 9
  contract note; §5.1 postponement-cost bullet (marked superseded); §6.1 E0 row; §7
  decide-list item (checkbox intentionally left unchecked — the other seven E0 decisions
  are still open).
- **Performance qualifications preserved (Revision 11 unchanged).** Strong-enforcement
  correctness is independent of query performance; the existing `UNIQUE (job_id,
  sequence)` scan cost is not benchmarked; Policy B bounds the progress-event emission
  **rate**, not the total event-table size (retention remains the open §5.2 decision);
  E0-5 repeated-cancellation semantics (§5.6) and the §5.4 per-job attempt budget remain
  undecided; no future index is selected — any candidate shape remains a separately
  reviewed schema-design dependency requiring ADR-006 re-listing (§4.8(4)).
- **Historical records preserved verbatim.** Header Revision 8–11 notes and §8 Revision
  8–11 verification entries are unchanged; their "E0-1 remains OPEN / nothing is approved"
  statements were accurate at those revision dates. §9 findings are unchanged.
- **No authorization added.** This is a design decision only: no task (E1–E7), no
  implementation authorization, no migration written or executed, no schema/index change,
  no ADR-006 action, no P4f work. **E0 remains incomplete** until the other seven E0
  decisions (§5.2, §5.3, §5.4, §5.6, §5.7, §5.12, §5.13) are each decided. PD-6, PD-25,
  PD-26…PD-29, MBR-01…MBR-11, OD-8 APPROVED, OD-9 DEFERRED, and the incremental-indexing
  §7.6 deletion rule are untouched.
- Revision 12 changed **only** this documentation file. **No Rust source, Python source,
  Cargo manifest, proto, OpenAPI document, SQL migration, database, Qdrant, Redis,
  Compose, or Dashboard artifact was created, modified, or executed.**

**Revision 13 verification (2026-12-28, baseline `def5bd2`):**

- Git state re-verified before editing: `HEAD == origin/main == def5bd2`
  (`docs: record approved P4e E0-1 owner decision (Revision 12)`), clean working tree;
  `git fetch` confirmed the remote had not advanced.
- **Opening Status paragraph corrected.** The stale blanket wording ("no owner-decision
  status change was performed"; "Every **Recommendation** below is not binding until the
  owner approves it; every **Open** item is undecided") is replaced with a precise
  present-tense status: E0-1 (§5.1) decided and approved (Revision 12 decision record) as
  the only approved item; the other seven E0 decisions open; E0 not complete; every other
  Recommendation non-binding unless explicitly approved by the owner; no implementation,
  migration creation/execution, schema/index change, or ADR-006 action authorized; E1–E7
  and P4f unauthorized unless separately approved; the E0-1 decision authorizes no
  implementation.
- **Present-tense consistency audit result.** No other global present-tense statement
  contradicts Revision 12. Checked: the legend (label definitions — still accurate); §6.3
  "This document does not authorize … any owner-decision status change" (accurate — the
  E0-1 approval was made by the owner, not by this document); §7 authorization-act
  distinction and "Approving the design does not authorize implementation" (accurate);
  the §5 intro exception (Revision 12); every "E0-1 remains OPEN / nothing is approved"
  occurrence is a historical Revision 8–11 header note or §8 verification entry, preserved
  verbatim; §9 findings unchanged. No additional correction was required.
- **Unchanged:** the Revision 12 approval basis; the E0-1 decision record and its three
  approved choices; the seven open E0 decisions (§5.2, §5.3, §5.4, §5.6, §5.7, §5.12,
  §5.13); the Revision 11 performance qualifications; all technical architecture and
  schema proposals; all historical Revision 2–12 records.
- **No authorization added.** No E0-2…E0-8 decision, no P4e implementation, no migration
  creation or execution, no schema/index change, no ADR-006 action, no E1–E7, no P4f
  authorization. PD-6, PD-25, PD-26…PD-29, MBR-01…MBR-11, OD-8 APPROVED, OD-9 DEFERRED,
  and the incremental-indexing §7.6 deletion rule untouched.
- Revision 13 changed **only** this documentation file. **No Rust source, Python source,
  Cargo manifest, proto, OpenAPI document, SQL migration, database, Qdrant, Redis,
  Compose, or Dashboard artifact was created, modified, or executed.**

---

## 9. Design-review findings and resolutions (Revision 2; Revision 3, Revision 4, Revision 5, and Revision 6 subsections below)

This section records the owner-review findings (1–4) and concurrency reviews (A–F) of
Revision 2 — preserved verbatim below — followed by the Revision 3 findings from the
review of `79dac48`, the Revision 4 findings from the review of `bd11dac`, the
Revision 5 findings from the review of `c9da176`, and the Revision 6 findings from the
review of `6b8f7c8`. Nothing here changes an owner-decision status; every resolution below is a **Recommendation**
pending the §7 checklist (the Revision 3 fencing decisions and the Revision 4
linearization semantics are listed there as confirmation items, not open alternatives).

### Revision 2 findings (2026-12-27, review of `ceb74c4`) — preserved verbatim

| # | Finding / review | Resolution (section) | Remaining limitation |
| --- | --- | --- | --- |
| 1 | §2.4 claimed "no state-machine change" while §2.5/E3 required `running → pending`; the claim and the plan contradicted each other. | §2.4 retracted; §2.5 now carries the complete transition table, the single new edge, and five invariants; §4.1 confirms no CHECK-constraint change is needed (values, not transitions); E3 task updated. `src/runs.rs` transition-map change is an ordinary implementation-authorization item (§4.8). | The new edge still requires owner confirmation (§7) and the `src/runs.rs` code change at implementation time. |
| 2 | Attempt counting double-incremented: the claim SQL and the recovery sweep both did `attempt+1`, so one logical execution could consume two attempts and `max_attempts` could be exhausted before the job ran its allowed number of times. | §2.8.2 contract: `attempt` starts at 0; **the claim is the sole increment site**; re-queue and recovery never increment; `max_attempts` bounds *claims*, checked at the re-queue and terminal-failure decision points; events record the claim attempt (sweeper events record the interrupted attempt). Worked examples included. | None identified; the contract is enforced by the single-increment SQL sites in §2.7/§2.8.3. |
| 3 | Retry/recovery behavior was underspecified: it was unclear which of `JobAttemptFailed` vs `JobRecovered` a given failure emits, and whether a stale worker could emit a competing event. | §2.8.3 exhaustive seven-case table (retryable failure, non-retryable failure, attempts exhausted, crash, lease expiry, expiry-with-no-attempts, stale-worker-wakes); §2.8.4 event-ownership rules. Mutual exclusivity is structural: a fenced-out worker emits nothing, so only the sweeper's `JobRecovered` can exist for a reclaimed attempt. | None identified; E4 acceptance criteria now test the exclusivity directly. |
| 4 | §2.11 claimed sequences have "no gaps" unconditionally, which collided with retention pruning (§2.13/§5.2) that deletes old event rows. | §2.11 distinguishes gapless **allocation** (never reused, monotonic, lock-scoped) from storage **truncation** (retention may remove a prefix); read path exposes `earliest_retained_sequence`; §2.13 makes the run row the source of truth for state so pruning can never make state ambiguous; truncation is surfaced explicitly via `events_retention_truncated` (§4.6/§5.8). | Exact retention window and terminal-event retention remain open (§5.2); P4f must project the truncation flag. |
| A | Retry backoff had no dedicated column; reusing `lease_expires_at` conflated lease expiry (recovery signal) with not-yet-eligible (scheduling signal). | §2.8.7 + §4.1: dedicated `next_attempt_at timestamptz NULL` column; claim predicate gates eligibility on it; exponential backoff `30s × 2^(attempt-1)` capped at 10m (recommended, open §5.4). Lease-column reuse explicitly rejected. | Backoff constants are recommendations pending §5.4. |
| B | Worker fencing was asserted for "every worker write" but Qdrant upserts have no database-side fence; the claim was incomplete. | §2.20 enumerates all write surfaces: PostgreSQL state/events/chunks are fully fenced; embedding is stateless; **Qdrant is fenced only by mitigation** — fence-before-each-batch, reclaim cleanup deletes prior rows+points, and residual orphans are §7.6-true and deferred to Stage 1 reconciliation. Stale workers cannot overwrite the current attempt's points (random chunk ids differ). `lease_epoch`/`run_id` in the Qdrant payload rejected (conflicts with scope-level payload/OD-9 and the vector contract; convention, not fence). | **Residual limitation (accepted, recorded):** a stale worker can create bounded orphan Qdrant points in the window between its last successful fence and lease loss; cleanup removes the common case; true orphans wait for Stage 1. Owner acknowledgment requested (§7). |
| C | The synchronous path's interaction with the new claim protocol was unspecified; risk of a run executing on both paths or of attempt counting diverging. | §2.21: the sync path acquires through the **same** claim protocol with a per-request synthetic `worker_id` (single claim point); `uq_indexing_runs_active` + claim predicate prevent dual execution; a crashed sync request is recovered by the sweep; client-visible contract unchanged. E5 acceptance criteria test it. | None identified. |
| D | §4.4 claimed additive-only means old binaries keep working against the new schema — false under exact-equality fail-closed gates in **both** services. | §4.4 corrected: applying `0002` makes current Rust **and** Python binaries fail closed; required deploy sequence is a maintenance window (stop → migrate → deploy updated binaries with bumped pins → start); rolling deploy only possible after a gate change, recorded as open decision §5.13 (recommendation: keep exact gates, accept the window). | Deployment window is a real operational cost; §5.13 decides whether to invest in range-acceptance gates. |
| E | The event contract lacked explicit rules for catalog closure, payload evolution, required/optional fields, unknown-event handling, and size caps. | §2.3 "Event contract rules": closed additive catalog; versioned additive-only payloads; readers skip unknown `event_type`/`schema_version`; required vs optional envelope split; 4 KB cap as producer error; no transport types; attempt attribution. E2 acceptance criteria reference them. | None identified. |
| F | Transaction boundaries were listed but not analyzed for races and crash windows (submit/claim/progress/retry/recovery/cancel/terminal). | §2.14 per-transaction analysis: READ COMMITTED sufficient; concurrency control is row locks + conditional predicates with single-row lock scope; eight race/crash windows tabulated with their safety arguments; state+event commit atomically in one transaction (the property replacing the outbox window). | None identified; §4.3 lock-scope rule and §4.7 gated tests enforce it. |

**Corrections also applied beyond the numbered findings:** §2.16 re-execution-safety
reference fixed (was "UUIDv7 idempotency"); §2.7 claim SQL corrected (backoff predicate,
lease predicate removed, sole-increment note); §4.1 claim-index note updated for
`next_attempt_at`; §6.1 E0–E5 acceptance criteria aligned with the corrected design; §7
checklist extended (state-machine confirmation, §5.13, Qdrant limitation acknowledgment).

### Revision 3 findings (2026-12-27, review of `79dac48`)

| # | Finding | Resolution (section) | Remaining limitation |
| --- | --- | --- | --- |
| R3-1 | The chunk-write fence was ambiguous: §2.20 allowed "the same conditional UPDATE **or a fence-check read** within the same transaction", but an unlocked SELECT is not a fencing operation — under READ COMMITTED its predicate is evaluated once with no lock, the INSERT carries no lease predicate, and a sweeper reclaim can commit in between. | §2.20 pins one normative mechanism: a short fenced transaction — `SELECT … FOR UPDATE` on the job row, lease verified **under the row lock** (`status`, `worker_id`, `lease_epoch`, `lease_expires_at > clock_timestamp()`), `INSERT INTO code_chunks` while holding the lock, prompt commit; rollback/abandon on any failed check. The lock — not the read — is the fence: a reclaim UPDATE blocks until commit. §2.14 gains the chunk-persist transaction row and the reclaim-vs-chunk-write race row; §4.3 confirms the mechanism holds the lock only across a database write; §4.7.7 adds the concurrency test. A guarded-CTE single-statement variant is noted as an equivalent implementation detail. The chunk transaction deliberately does **not** renew the lease. | Bounded residual: a lease expiring *mid-INSERT* (before COMMIT) is handled by reclaim cleanup per §2.8.7, not prevented — recorded, accepted. |
| R3-2 | Lease-expiration semantics were ambiguous: the text read as "a lease is valid until the sweeper reclaims it", which would let a stale worker keep writing between expiry and sweep — correctness would depend on sweeper liveness. | **Strict expiry chosen** (§2.8.1): ownership is void the instant `lease_expires_at` passes, independent of the sweeper. Every worker write (renewal, progress, heartbeat, terminal, re-queue) carries `lease_expires_at > clock_timestamp()` (§2.5 invariant 1, §2.7, §2.8.3); an expired lease cannot be renewed by its former owner; the sweeper's role is recovery *latency*, not safety. Reclaimer-based expiry explicitly rejected. All lease-validity time comparisons use `clock_timestamp()` (real time), not `now()` (transaction-start), so a transaction starting before expiry cannot commit with stale-timestamp validity (§2.7); `next_attempt_at` eligibility and `started_at` deliberately keep `now()` (scheduling/observability, not validity). §2.8.5 distinguishes generation fencing (`lease_epoch`) from expiry fencing (the validity predicate) — both are required. | None on the PostgreSQL side. Lease TTL (120s) / heartbeat (30s) / sweeper interval (30s) remain tunables open in §5.5; the *semantics* are decided and listed in §7 for confirmation. |
| R3-3 | The Qdrant side-effect boundary was underspecified: how many stale upserts can land after reclaim cleanup, in what order persistence/embed/upsert run, and whether a pre-upsert lease re-check is needed. | §2.8.7 + §2.20 specify: fixed per-batch order **fenced chunk-persist transaction → embed (no lock) → Qdrant upsert** (the lease check cannot be transactional with the upsert — different systems); the in-flight window is bounded per worker task by the existing per-batch semaphore (recommended default 1 in flight; generally batch concurrency × `INDEXING_WORKERS` — key name corrected in Revision 5; originally recorded as `CORE_INDEXING_WORKERS`); cleanup resolves point ids from PostgreSQL-recorded `code_chunks.id` rows *before* deleting rows, never by scanning Qdrant; an **optional** pre-upsert lease re-check narrows the late-landing window but does not close it and correctness does not depend on it; residual orphans (stale upsert landing after cleanup, or crash between row-delete and point-delete) satisfy the §7.6 three-condition rule and are deferred to Stage 1 reconciliation. | Acknowledged residual (owner confirmation, §7): P4e claims precise, bounded, identifiable Qdrant effects — **not** complete Qdrant fencing. No `lease_epoch`/`run_id` added to the Qdrant payload (OD-9 and the vector contract untouched); Stage 1 reconciliation not implemented in P4e. |
| R3-4 | The event `schema_version` contract was vague: §2.3 said payload additions "bump the minor interpretation" although no minor version exists, leaving additive-vs-breaking evolution and unknown-value handling implicit. | §2.3 states the precise contract: `schema_version` is a **single integer** starting at 1 with **no minor component, deliberately absent**; **additive optional fields do not change it** and readers MUST ignore unrecognized optional fields; **removal, renaming, or reinterpretation requires a version bump** and readers MUST skip (never fail on) events with a higher-than-implemented version; unknown `event_type` values are skipped, never failed on; the version is transport-independent (no field beyond `schema_version`). §4.7.8 adds the reader-behavior tests; E2 acceptance references the contract. | None identified. |
| R3-5 | Cancellation's fencing authority was implicit: two paths can commit terminal `cancelled` (worker-driven at a batch boundary; request-handler directly), and it was unclear whether both are lease-fenced. | §2.9 clarifies: the worker-driven path is fully lease-fenced (same predicate as all worker writes, §2.8.3); the request-handler path is **not** lease-fenced — it is authorized by the authenticated cancel request — and is safe because terminal-wins plus the conditional status check guarantee at most one terminal outcome per run. Both paths converge on the same §5.6 invariant; the difference is only which authority admits the write. | None identified. |

### Revision 4 findings (2026-12-27, review of `bd11dac`)

| # | Finding | Resolution (section) | Remaining limitation |
| --- | --- | --- | --- |
| R4-1 | The strict-expiry / chunk-transaction boundary was not linearized precisely: the document acknowledged expiry can occur mid-INSERT but did not state *when* the lease-validity decision is made, whether a transaction admitted under a valid lease may commit after expiry, what the sweeper can do in that window, or what happens immediately after such a commit. Any wording implying PostgreSQL re-evaluates the lease at COMMIT would be false — no such mechanism exists. | Linearization semantics specified (§2.8.1 "Linearization semantics of strict expiry", §2.20 "Linearization point of the chunk-write fence"): the decision is made at the **statement-execution instant** — the locked verification point (step 2) for chunk writes. Admission is fenced, completion is not: a transaction admitted while the lease is valid may commit after `lease_expires_at` passes, and that is *not* a strict-expiry violation. The sweeper cannot interleave (its reclaim UPDATE blocks on the row lock until commit). Immediately after such a commit the former worker's **next** write fails the validity predicate, so nothing further is admitted on the expired lease; the late-committed chunk rows are attributable to the interrupted attempt and are deleted by the reclaim cleanup (§2.8.7). The existing cleanup is **sufficient** — no design change required. §2.14 gains the "chunk persist vs lease expiry between verification and COMMIT" race row; §4.7 item 7 gains the four-point expiry-between-verification-and-commit test (admitted-transaction commits; post-expiry admission rejected; sweeper blocks on the lock; cleanup leaves no rows of the interrupted attempt). | None on the PostgreSQL side. The Qdrant residual (in-flight upsert landing after cleanup, §2.8.7 window 1) is unchanged and still deferred to Stage 1. |
| R4-2 | §5.4 still carried the obsolete alternative "requires either a `next_attempt_at` column or reuse of `lease_expires_at` semantics", contradicting §2.7/§2.8.7/§4.1 where `next_attempt_at` is the dedicated, already-selected mechanism and lease-column reuse is explicitly rejected. | §5.4 rewritten: the backoff mechanism is settled (`next_attempt_at`); only the retry classification list and backoff constants remain open. A "policy invariants this decision must not disturb" list restates the settled contract (increment only at claim; re-queue/recovery never increment; `max_attempts` bounds claims; explicit classification; backoff via `next_attempt_at`; lease expiry is exclusively a lease/recovery concern) so the §5.4 decision cannot silently reopen it. No open retry choice was converted into an approval. | The retry classification list and backoff constants remain an open E0/§5.4 owner decision. |
| R4-3 | The §5.5 lease-tunables gate was internally inconsistent: §5.5 said tunables "can be decided at implementation time", §7 listed "§5.5 lease defaults" among decisions needed before implementation, E0 did not list §5.5, and E4 depended on E0(§5.4–§5.6) which spans §5.5. | One policy chosen and documented consistently (§5.5 "Disposition policy", §6.1 E0/E4, §7): the proposed defaults (120s/30s/30s) are **validated implementation defaults, not owner decisions** — every tunable is a named settings key; startup validation rejects invalid relations (heartbeat ≤ lease TTL / 3; sweeper interval ≥ one heartbeat period) and fails closed; §5.5 is excluded from the E0 list and from the §7 pre-implementation decision list; E4 consumes the defaults. No owner approval was invented. §7 also now states explicitly that the five authorization acts (design confirmation; implementation authorization; ADR-006 migration authorization; operational migration execution; P4f authorization) are distinct and none follows from another — including an added separate checklist item for operational migration execution. **[Superseded in part in Revision 5 — the "sweeper interval ≥ one heartbeat period" startup check was removed as a correctness gate; sweeper frequency is now an operational recovery-latency knob with a ≤ lease_ttl warning, not a fencing requirement. See R5-5 in the Revision 5 findings below; the rest of this row stands.]** | None. |
| R4-4 | Full-document consistency audit requested alongside R4-1…R4-3. | Audit performed and recorded in §8 (Revision 4 verification): strict-expiry wording; all lease-validity predicates and `clock_timestamp()` vs `now()` usage; chunk-write lock/transaction boundaries; Qdrant in-flight limitation (not weakened); retry/attempt semantics; event versioning; cancellation authority; outbox disposition; migration/schema-gate deployment order; E0–E7 dependencies; §7 checklist. | None beyond R4-5. |
| R4-5 | The audit found a gating gap: §5.10 (REST route naming) states the OpenAPI/canonical contract must agree before the REST implementation commits because route names become wire contract, yet §5.10 was absent from both the E6 dependency column and the §7 pre-implementation decision list — E6 could in principle start with the route naming undecided. | §5.10 made an explicit gate on E6 (dependency column) and added to the §7 decide-list, with the §5.8–§5.11 deferral parenthetical corrected to carve out §5.10 alongside §5.8. Not an E0 blocker; no owner decision was invented — §5.10 remains **open** with its existing recommendation. | None. |

### Revision 5 findings (2026-12-28, review of `c9da176`)

| # | Finding | Resolution (section) | Remaining limitation |
| --- | --- | --- | --- |
| R5-1 | The document referenced a worker-count settings key `CORE_INDEXING_WORKERS` that does not exist in the repository. The actual, existing key is `INDEXING_WORKERS` (`services/code-memory-rs/src/config.rs` — range-validated 1–64, default 1; `compose.yaml` sets `INDEXING_WORKERS: 1`; `src/indexing.rs` falls back to `DEFAULT_INDEXING_WORKERS`). P4e reuses the existing key and introduces no new worker-count key. | §2.7, §2.8.7, §2.20 corrected to `INDEXING_WORKERS`; the §9 R3-3 historical record is annotated inline (key corrected in Revision 5; originally recorded as `CORE_INDEXING_WORKERS`) rather than rewritten, so the revision history stays truthful. The proposed `CORE_JOB_LEASE_SECONDS` / `CORE_JOB_HEARTBEAT_SECONDS` keys are untouched — they are *proposed new* settings keys for §5.5 tunables, not claims about existing keys. | None; verified against source at the Revision 5 baseline. |
| R5-2 | The §5.2 retention index recommendation ("recommended `(job_id, created_at)`") was made without a defined pruning query and does not match the query the recommended policy actually implies. | §5.2 now specifies the concrete bounded-batch pruning query (eligibility anchored at the run's terminal completion time, non-terminal event classes only) and re-evaluates the index against it: the query is **run-driven** and carries no event-age predicate, so `(job_id, created_at)` is **retracted** (neither column matches the access path); `(created_at)` only matches an event-age-driven variant that would contradict policy B; the existing `UNIQUE (job_id, sequence)` index serves the join; **no new pruning index is required** under the recommended policy. The final index shape is left **open** as part of the §5.2 decision before E1 (any index change is re-listed under ADR-006, §4.8(4)). §4.1, §4.6, and the §6.1 E1 dependency column updated accordingly. No benchmark exists; no optimality is claimed. | The index shape remains open with the §5.2 decision; if the owner picks a different policy/query shape, the matching index must be re-evaluated against real data before the migration is written. |
| R5-3 | The §5.4 retry classification was open but underspecified: it did not state which PostgreSQL error classes are retryable, the exact backoff formula and attempt-number convention, or how BASE/CAP relate to per-job `max_attempts` overrides. | §5.4 refined (still a **recommendation requiring owner approval**): SQLSTATE-aware **whitelist** classification — retryable candidates are embedding/Qdrant transient failures, connection-level PostgreSQL failures (SQLSTATE class `08`), serialization failure (`40001`), deadlock (`40P01`), and other explicitly enumerated transient infrastructure failures; non-retryable candidates are invalid input, missing/invalid identity, deterministic constraint/data errors (classes `23`/`22`/`42`), `schema_incompatible`, authorization failures, cancellation, and deadline exhaustion; unclassified errors are non-retryable by default (fail closed). Backoff stated precisely: `next_attempt_at = now() + min(BASE × 2^(attempt-1), CAP)` with the 1-based post-claim attempt convention; `max_attempts = 3` as the normal per-job default with per-row override; `BASE = 30s`, `CAP = 10m` as configurable validated defaults (`BASE > 0`, `CAP ≥ BASE`); CAP bounds each individual delay and does not scale with `max_attempts`; `deadline_at` is never extended. §2.8.7 cross-reference updated. | The classification list and constants remain an open E0/§5.4 owner decision; nothing here approves them. |
| R5-4 | §2.16 stated that `deadline_at` expiry is "classified as a retryable timeout when attempts remain", contradicting the absolute-deadline semantics of §4.1 and architecture §8.4 — a job that has reached its absolute deadline cannot complete within it, so re-queueing cannot help. | §2.16 corrected: `deadline_at` exhaustion is **terminal and non-retryable**, committed regardless of attempts remaining; retry scheduling never extends `deadline_at`. The correction is consistent with the §5.4 "deadline is never extended" clarification and with the §5.4 non-retryable candidate list; transient *per-attempt* timeouts remain retryable candidates under the §5.4 whitelist. | None; the correction only removes a contradiction. |
| R5-5 | The §5.5 startup validation required "the sweeper interval must be at least one heartbeat period" and failed closed on violation, presenting an operational heuristic as a correctness requirement. Under strict expiry + fencing, no correctness property depends on that relation. | §5.5 corrected: the check is **removed as a correctness gate**. With strict lease expiry (§2.8.1), `clock_timestamp()` predicates (§2.7), and the fenced chunk-write transaction (§2.20), a faster sweeper cannot steal a live lease and a slower sweeper cannot corrupt state — it only delays recovery. The recommended invariant `sweeper_interval ≤ lease_ttl` is retained **only as an operational recovery-latency guard** (a startup warning, not a fail-closed rejection). The 120s/30s/30s defaults, the startup sweep, and `heartbeat ≤ lease TTL / 3` are unchanged. The §9 R4-3 historical record is annotated (superseded in part; see R5-5) rather than rewritten. | None; this narrows a validation rule without touching the contract. |
| R5-6 | Full-document consistency audit requested alongside R5-1…R5-5. | Audit performed and recorded in §8 (Revision 5 verification): §2.7, §2.8, §2.8.7, §2.14, §2.16, §2.20, §4.1, §4.6, §4.8, §5.1–§5.13, §6.1, §7, §9 — no recommendation was converted to an approval; PD-28 remains a recommendation; ADR-006 remains operator-authorized with the §4.8 change list; E1's dependency column carries the §5.2 retention/index decision; P4f authorization remains a separate act; synchronous `POST .../index` compatibility remains mandatory; the §7 checklist now references Revision 5. OD-8 (APPROVED), OD-9 (DEFERRED), PD-6, PD-25, MBR-01…MBR-11, and the incremental-indexing §7.6 deletion rule are untouched. | None. |

### Revision 6 findings (2026-12-28, review of `6b8f7c8`)

| # | Finding | Resolution (section) | Remaining limitation |
| --- | --- | --- | --- |
| R6-1 | §5.2 pruning eligibility was a **denylist**: the recommended query deleted every event type not on a list of terminal classes (`event_type NOT IN ('JobSucceeded', 'JobFailed', 'JobCancelled')`), which made any event type introduced later — and every existing non-terminal class (`JobSubmitted`, `JobStarted`, `JobAttemptFailed`, `JobRecovered`, `JobCancelRequested`) — prunable **by default**. For a catalog that is extended additively (§2.3) this is a fail-open default that silently turns schema evolution into data loss. | §5.2 eligibility changed to an **explicit prunable allowlist**: the example query now selects `event_type IN ('JobProgress')` (the recommended initial allowlist); unknown and future event types are retained by default; making any other type prunable requires an explicit retention-policy decision (part of the §5.2 owner decision, not an implementation detail). §2.13, §4.1 (the `created_at` note corrected — the pruning query is run-driven and carries no `created_at` predicate), §4.6, and §4.7 item 4 aligned with allowlist semantics. The 30-day default, terminal-completion anchoring (`COALESCE(finished_at, updated_at)`), permanent retention of run rows + terminal events, the bounded-batch structure, and the no-new-index analysis (run-driven query; `UNIQUE (job_id, sequence)` suffices; `(job_id, created_at)` remains retracted) are unchanged. | The retention policy itself (window, allowlist membership) remains the **open** §5.2 E0 owner decision — nothing here is approved; whether non-terminal classes are pruned at all is still subject to that decision. |
| R6-2 | §5.4 listed connection-level PostgreSQL failures (SQLSTATE class `08`) as retryable candidates without distinguishing **uncertain transaction outcomes**: a connection failure after COMMIT was sent does not prove rollback, so a bare "retry on `08`" could re-execute an operation that had already committed or mask a committed state change. | §5.4 gains an **uncertain PostgreSQL transaction-outcome protocol** (an implementation requirement attached to the recommendation, not a new decision): confirmed rollback, confirmed commit, and unknown outcome are distinguished; unknown-outcome failures must not trigger a blind retry or blind re-queue; reconciliation uses a fresh connection and durable, operation-specific evidence — every field is provided by the proposed §4.1 `0002_durable_job_events` design (`status` and per-`run_id` `code_chunks` already exist in `0001_baseline`; `attempt`, `lease_epoch`, `worker_id`, `last_sequence`, and `job_events` under `UNIQUE (job_id, sequence)` are part of the proposed `0002` schema), so **no additional column, index, or migration is introduced beyond the already proposed `0002` migration** (attribution to `0001_baseline` corrected in Revision 7 — see §8); no single field is a universal outcome oracle; reconciliation reuses the existing guarantees (conditional transition UPDATEs, `UNIQUE (job_id, sequence)`, lease fencing, the fenced chunk-write transaction, idempotent submit); when the outcome cannot be determined the worker yields to the existing lease-recovery sweep (§2.8.6) instead of inventing a rollback; class `08` is retryable **only under this protocol**. §2.8.7 and §2.16 cross-referenced; §4.7 item 9 adds the test; §6.1 E4 acceptance criteria updated. The classification list, constants, attempt counting (claim-only increment), backoff via `next_attempt_at`, and the never-extended absolute deadline are unchanged. | The classification list and backoff constants remain the open E0/§5.4 owner decision; the protocol narrows *how* class `08` is retried without changing *what* is retryable. |
| R6-3 | Both clarifications touched cross-referenced sections (§2.13, §2.16, §2.8.7, §4.1, §4.6, §4.7, §6.1, §7, header), where an inconsistency would reintroduce the kind of contradiction R5-6 audited. | Cross-section consistency audit performed and recorded in §8 (Revision 6 verification): §5.2 ↔ §2.13 ↔ §4.1 ↔ §4.6 ↔ §6.1 (E0/E1/E7) ↔ §7 agree on allowlist semantics; §5.4 ↔ §2.8.7 ↔ §2.16 ↔ §4.7 item 9 ↔ §6.1 E4 agree that class `08` is retryable only under the uncertain-outcome protocol; no `NOT IN` pruning predicate remains anywhere in the document; the revision history (header, §8, §9) describes both clarifications. | None. |

---

*End of rust-core-p4e-durable-jobs-readiness.md*