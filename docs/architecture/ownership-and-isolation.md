# Ownership and Isolation Model (CM-02-M1)

One Code Memory instance serves multiple projects. This document defines what "owned by
whom" means for every entity, how isolation is enforced, and how retrieval scoping works
without implicit cross-project fallback.

## Scope model

| Scope | Meaning | Ownership columns | Created by |
| --- | --- | --- | --- |
| `global` | Instance-wide data with no project association | all NULL | Operator or agent explicitly choosing global scope |
| `project` | Belongs to exactly one project | `project_id` set | Any actor acting within that project |
| `repository` | Belongs to one repository (and, necessarily, its parent project) | `project_id` + `repository_id` set | Any actor acting within that repository |
| `session` | Ephemeral working memory of one agent session | `session_id` set; may optionally narrow with `project_id`/`repository_id` (repository narrowing requires project) | The agent session itself |

Rules that make this a lattice rather than a partition:

1. **Global is not orphaned.** Global rows are not "owned by no one by accident"; they
   are explicitly global. No project, repository, or session column is populated for
   them, and no lookup treats them as belonging to a default project.
2. **A repository reference always implies its project — in every scope.** The universal
   invariant `repository_id IS NOT NULL → project_id IS NOT NULL` holds for all scopes
   including session. For `repository` scope and for session narrowing, the pairing is
   additionally enforced by the composite FK
   `(project_id, repository_id) REFERENCES repositories (project_id, id)`, so a memory
   or doc source can never attach to a repository inside the wrong project.
3. **Session scope may narrow but never widen.** A session memory may record the project
   and/or repository it concerns (helpful for retrieval ranking), but its visibility is
   governed by `session_id`. When narrowing, rule 2 applies: a `repository_id` without a
   `project_id` is rejected by the CHECK constraint (the composite FK alone would not
   catch it, because PostgreSQL skips composite FKs when any column is NULL).
4. **Code artifacts are always repository-scoped.** `code_chunks`, `indexing_runs`, and
   `repository_branches` have no global or session form. Their isolation is structural:
   every row hangs off `repositories.project_id`.

## Enforcement layers

Isolation is defense-in-depth; the database is the last line, never the first.

### Layer 1 — Application query layer (primary)

- Every repository operation resolves `(project_id, repository_id)` from an explicit
  caller-supplied project identity **before** touching rows. There is no
  "find the project by path" or "use the last project" behavior.
- Retrieval functions take a mandatory scope argument (`global` | `project:<slug>` |
  `repository:<slug>/<name>`) and translate it into SQL predicates plus Qdrant payload
  filters. A query without a resolvable scope is an error, not an empty result that
  silently degrades into a broader search.
- **No implicit cross-project fallback.** If a scoped search returns nothing, the system
  returns nothing. Widening scope requires a second, explicitly scoped call.

#### Caller-asserted context on single-row operations (implemented in CM-02-M2 Step 7)

Row-level operations do not infer ownership from the row id. Each of
`get_memory`/`update_memory`/`archive_memory`/`delete_memory`,
`get_source`/`update_source`/`delete_source`, and
`insert_chunks`/`list_chunks`/`get_chunk` takes a required keyword-only `scope` plus
optional keyword-only `project_id` / `repository_id` (and `session_id` for memory), and
the operation only succeeds when the row's ownership columns match that asserted
context:

- A context is validated before any query. A context that disagrees with its scope
  (`global` carrying an ownership column, `project` without `project_id`,
  `repository` without project **and** repository, `session` without `session_id`) is a
  structured error, not a database constraint violation.
- Only the columns the caller actually supplied are compared, which is what makes
  optional session narrowing work: a session memory is found by `session_id` and
  additionally narrowed when the caller also asserts a project or repository.
- A row outside the asserted context is reported exactly like an unknown id — no
  disclosure that it exists under another owner — while the row itself is unchanged.
- There is no context object and no ambient state: the caller asserts the same context on
  every operation, and code-artifact services (`CodeChunkService`) already receive
  `(project_id, repository_id, run_id)` positionally.

### Layer 2 — Qdrant payload filters

Because collections are shared (ADR-002), isolation in the vector layer is payload-based:

- Every point carries `scope`, and where applicable `project_id`, `repository_id`,
  `commit_sha` (see [data-model.md](data-model.md) UUID/Qdrant contract).
- Every search must apply a `must` filter matching the resolved scope
  (`field: project_id = <uuid>` etc.). Global-scope searches add
  `should: [scope = global]` per the caller's requested visibility.
- Search handlers construct filters from the same resolved scope object used for the
  PostgreSQL query; they are never derived from model output or free text.

### Layer 3 — Database constraints

- `NOT NULL` + `CHECK` constraints bind scope values to ownership columns
  (`agent_memories`, `documentation_sources` — full CHECK text in data-model.md), plus
  the universal invariant `CHECK (repository_id IS NULL OR project_id IS NOT NULL)`
  on both tables.
- Foreign keys with `ON DELETE RESTRICT` prevent silent orphaning when a project or
  repository is deleted; teardown requires explicit drain steps. Branch deletion is
  likewise rejected while runs or chunks exist (history preservation — see data-model.md
  "Referential integrity and deletion lifecycle").
- Composite FKs make cross-scope mismatches impossible:
  - `indexing_runs (repository_id, branch_id) REFERENCES repository_branches (repository_id, id)`
  - `code_chunks (repository_id, branch_id) REFERENCES repository_branches (repository_id, id)`
  - `code_chunks (repository_id, branch_id, run_id, commit_sha) REFERENCES indexing_runs
    (repository_id, branch_id, id, commit_sha)` — run existence, repository, branch, and
    commit provenance all enforced in one constraint
  - `agent_memories (project_id, repository_id) REFERENCES repositories (project_id, id)`
    and the equivalent on `documentation_sources`
    (requires `UNIQUE (project_id, id)` on `repositories`)
- Unique keys (`slug`, globally-unique `canonical_key`, `(repository_id, branch_name)`)
  prevent duplicate identities that could otherwise split or merge scopes.

### Layer 4 — Tests (M2 requirement)

CM-02-M2 must ship isolation tests proving: cross-project reads return empty, global
rows are invisible to project-scoped queries unless explicitly requested, scope↔ownership
CHECK violations (including session scope with repository-but-no-project) are rejected
by the database, every composite-FK mismatch (cross-repository branch, cross-branch or
cross-commit run) is rejected, and the deletion lifecycle (branch with runs/chunks,
repository with children) is rejected until explicit cleanup.

## Identity rules relevant to isolation

- **Repositories are identified by `canonical_key`, not path.** Two checkouts of the
  same repository at different paths are the same entity; relocating a checkout updates
  `local_path` only. This prevents path-collision scope confusion and makes relocation a
  metadata update, not a data migration. Because `canonical_key` is globally unique, one
  remote repository is registered under exactly one project (owner-approved invariant;
  OQ-11 resolved 2026-12-16 — see data-model.md §2 and ADR-004).
- **Local-only identity is path-independent too.** Remote-less repositories get a
  `local:<random-token>` key generated once at registration — never derived from the
  path — so relocation cannot fragment identity (proposed scheme and marker-file
  duplicate-prevention in data-model.md §2; owner approval pending, OQ-9).
- **Branch identity is `(repository_id, branch_name)`.** The same branch name in two
  repositories never merges; `commit_sha` pins provenance per indexing run.
- **Session ids are opaque caller strings**, namespaced within the instance. They are
  not authenticated identities (open question OQ-1); scope narrowing by session is a
  convenience, and security between sessions is not yet defined.

## What is deliberately NOT in this model

- No per-project PostgreSQL schemas or databases: one schema, row-level scoping.
  Rationale and alternatives: ADR-005 and open question OQ-4.
- No per-project Qdrant collections: ADR-002.
- No implicit "current project" state anywhere in the service; MCP tool calls must carry
  project identity explicitly.
- No authentication/authorization layer yet (CM-03+ territory). Until then, isolation is
  enforced against caller-asserted scope, which is only as trustworthy as the MCP client.