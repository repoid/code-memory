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
| `session` | Ephemeral working memory of one agent session | `session_id` set; may optionally narrow with `project_id`/`repository_id` | The agent session itself |

Rules that make this a lattice rather than a partition:

1. **Global is not orphaned.** Global rows are not "owned by no one by accident"; they
   are explicitly global. No project, repository, or session column is populated for
   them, and no lookup treats them as belonging to a default project.
2. **Repository scope implies project scope.** A repository-scoped memory or doc source
   also carries `project_id`, enforced by the composite FK
   `(project_id, repository_id) REFERENCES repositories (project_id, id)`. A memory can
   never attach to a repository inside the wrong project.
3. **Session scope may narrow but never widen.** A session memory may record the project
   and/or repository it concerns (helpful for retrieval ranking), but its visibility is
   governed by `session_id`; the ownership FKs still apply when those columns are set.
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
  (`agent_memories`, `documentation_sources` — full CHECK text in data-model.md).
- Foreign keys with `ON DELETE RESTRICT` prevent silent orphaning when a project or
  repository is deleted; teardown requires explicit drain steps.
- Composite FKs make cross-project mismatches impossible:
  - `code_chunks (repository_id, branch_id) REFERENCES repository_branches (repository_id, id)`
  - `agent_memories (project_id, repository_id) REFERENCES repositories (project_id, id)`
    (requires `UNIQUE (project_id, id)` on `repositories`)
- Unique keys (`slug`, `canonical_key`, `(repository_id, branch_name)`) prevent
  duplicate identities that could otherwise split or merge scopes.

### Layer 4 — Tests (M2 requirement)

CM-02-M2 must ship isolation tests proving: cross-project reads return empty, global
rows are invisible to project-scoped queries unless explicitly requested, scope↔ownership
CHECK violations are rejected by the database, and composite-FK mismatches are rejected.

## Identity rules relevant to isolation

- **Repositories are identified by `canonical_key`, not path.** Two checkouts of the
  same repository at different paths are the same entity; relocating a checkout updates
  `local_path` only. This prevents path-collision scope confusion and makes relocation a
  metadata update, not a data migration.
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