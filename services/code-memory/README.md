# code-memory service

MCP server that indexes repositories and serves semantic code search.
Stack: PostgreSQL (authoritative store), Qdrant (vector index, shared
`code_chunks` collection), Unsloth embeddings (`unsloth/Qwen3-Embedding-0.6B`).

## Run the demo

From the repository root (requires Docker and a `.env` with
`POSTGRES_PASSWORD`, `QDRANT_API_KEY`, `UNSLOTH_API_KEY`, `EMBEDDING_MODEL`):

```bash
docker compose up -d --build
```

The service binds `127.0.0.1:8000`. Mount repositories read-only under
`/repos` by setting `WORKSPACE_ROOT` (default `/repos`) in `compose.yaml`.

Health checks:

```bash
curl http://localhost:8000/health/live    # liveness
curl http://localhost:8000/health/ready   # dependencies + schema state
```

`/health/ready` reports `schema: compatible` once the Alembic migration
(`0001_baseline`) is applied. The service never migrates or repairs the
database itself (ADR-006): it only verifies the pinned revision at startup
and reports a missing or incompatible revision as not ready. Apply
migrations explicitly (the image ships `alembic.ini` and `alembic/`):

```bash
docker compose exec code-memory uv run --frozen --no-sync alembic upgrade head
docker compose exec code-memory uv run --frozen --no-sync alembic current
```

## Demo prerequisites

`compose.yaml` runs five services:

- `code-memory` — the MCP service, published on `127.0.0.1:8000`; depends on
  healthy `postgres` and `redis`, started `qdrant` and `unsloth`.
- `postgres` — authoritative store; `pg_isready` healthcheck gates the service.
- `qdrant` — vector index, published on `127.0.0.1:6333`; no compose
  healthcheck, so readiness is verified by the service's own check.
- `redis` — `redis-cli ping` healthcheck.
- `unsloth` — embedding server, published on `127.0.0.1:9000`
  (OpenAI-compatible `/v1`) and `127.0.0.1:9999` (JupyterLab); no compose
  healthcheck.

Required `.env` keys (names only): `POSTGRES_USER`, `POSTGRES_PASSWORD`,
`POSTGRES_DB`, `QDRANT_API_KEY`, `UNSLOTH_API_KEY`, `EMBEDDING_MODEL`,
`REDIS_MAX_MEMORY`, `JUPYTER_PASSWORD`, `WORKSPACE_ROOT` (host directory
mounted read-only at `/repos`; `setup.sh` writes it as `${HOME}/.workspace`).
`compose.gpu.yaml` is a two-line override adding `gpus: all` to `unsloth`.

The container starts with `uv run --frozen --no-sync python -m code_memory.main`
(Dockerfile CMD), binding Streamable HTTP MCP on `0.0.0.0:8000` via `MCP_HOST` /
`MCP_PORT`; `docker compose up -d --build` is the normal start command.

`/health/ready` reports `ok` only when postgres, redis, qdrant and the
embedding endpoint all answer and the pinned schema revision matches. The
embedding check only calls the model-list endpoint: it reports
`models_available` and `model_count` without loading or running the model, so
a ready report can show `status: ok` with `models_available: false`. Confirm
the model actually embeds with the `embedding_diagnostic` tool before indexing.

## MCP client connection

Streamable HTTP transport at `http://localhost:8000/mcp`. Example client
configuration:

```json
{
  "mcpServers": {
    "code-memory": {
      "url": "http://localhost:8000/mcp"
    }
  }
}
```

### Kilo Code

Kilo Code (VS Code extension, tested with 7.10.0) connects to remote MCP
servers under the top-level `mcp` key of `~/.config/kilo/kilo.jsonc` (global)
or the project's `.kilo/kilo.jsonc`, trying Streamable HTTP first and falling
back to SSE. The service serves Streamable HTTP at `http://127.0.0.1:8000/mcp`
(verified with an `initialize` handshake: protocol `2025-03-26`, server
`Code Memory`), so the transport is compatible. Exact configuration:

```json
{
  "mcp": {
    "code-memory": {
      "type": "remote",
      "url": "http://127.0.0.1:8000/mcp"
    }
  }
}
```

No Kilo config currently contains this entry (the global
`~/.config/kilo/kilo.jsonc` has no `mcp` key and the project has no Kilo
config), so the end-to-end Kilo-to-service connection is unverified: the
remaining step is to add the entry, reload Kilo, and confirm the server appears
in Settings → Agent Behaviour → MCP Servers with `stack_info` succeeding from a
session.

## Workflow

Tools are project-scoped: every operation takes an explicit `project_id`;
nothing is selected implicitly.

1. `project_create` — `{ "slug": "my-project", "display_name": "My project",
   "description": "<optional>" }` returns
   `{ "status": "ok", "project": { "id": "<uuid>", ... } }`.
2. `project_list` / `project_get` — inspect registered projects.
3. `repository_register` — `{ "project_id": "<uuid>",
    "remote_url": "https://github.com/org/repo.git", "name": "<optional>",
    "local_path": "/repos/org/repo", "description": "<optional>" }`.
    `local_path` must be absolute and inside the service workspace root
    (`/repos` when the stack runs in Docker). The canonical identity key is
    derived from `remote_url` (host + path, without `.git`); registering the
    same remote twice in one project is idempotent, across projects it
    conflicts.
4. `repository_index` — `{ "project_id": "<uuid>", "repository_id": "<uuid>",
   "branch": "main" }` (branch optional; defaults to the checkout's branch).
   The recorded branch is the checkout's current branch: an explicit `branch`
   that differs from it fails with `branch_mismatch_error` before any run or
   chunk is created, and a detached HEAD cannot be indexed under a named
   branch. Discovers text files, chunks them (80-line windows), persists
   chunks to PostgreSQL, embeds them, and upserts vectors into Qdrant.
   Returns `{ "status": "ok", "index": { ... } }` carrying `run_status`
   (`succeeded` / `failed`), `files_discovered`, `files_indexed`,
   `files_skipped`, `chunks_persisted`, `vectors_synced`, `truncated`,
   `skipped_reasons`, `failures` and `failures_total`. Chunks are committed
   before their vectors, so a sync failure leaves the run `failed` with the
   committed rows intact for reconciliation; a run is only `succeeded` when
   every chunk was both persisted and vector-synced and nothing was
   truncated — a file exceeding the per-file chunk cap, or discovery hitting
   its max-files limit, also fails the run and sets `truncated`. At most one
   run may be active per repository and branch: calling again while one runs
   fails with `active_run_exists`.
5. `code_search` — `{ "project_id": "<uuid>", "query": "how is auth handled",
   "repository_id": "<optional uuid>", "branch": "<optional>", "limit": 10 }`
   returns ranked snippets with `file_path`, `start_line`, `end_line`,
   `language`, `score`, `commit_sha` and the snippet text. `limit` must be
   between 1 and 50; an out-of-range value is rejected as
   `invalid_search_limit_error` rather than clamped. Results are resolved in
   PostgreSQL by the chunk ids Qdrant ranked, so ownership
   (project/repository/branch) is always rechecked and a point outside the
   requested scope is dropped (`stale_dropped`) instead of served.

## Tool inventory

Inspection: `stack_info` (non-secret configuration and dependency status),
`embedding_diagnostic` (one test string; model, dimensions and token usage
only, never vectors).

Registry and indexing (project-scoped): `project_create`, `project_list`,
`project_get`, `repository_register`, `repository_list`, `repository_get`,
`repository_index`, `code_search`.

## Demo checklist

1. Start the stack: `docker compose up -d --build`; `docker compose ps` shows
   `code-memory`, `code-memory-postgres` and `code-memory-redis` healthy and
   `code-memory-qdrant` / `code-memory-unsloth` up.
2. `curl http://127.0.0.1:8000/health/ready` → `status: ok` with
   `schema: compatible`; call `embedding_diagnostic` through the MCP client to
   prove the embedding model loads (health alone does not).
3. Add the Kilo `mcp` entry above to `~/.config/kilo/kilo.jsonc` (or the
   project `.kilo/kilo.jsonc`) and reload Kilo; confirm the `code-memory`
   server connects and its tools are listed.
4. In a Kilo session: `project_create` (or reuse one from `project_list`),
   `repository_register` with a `local_path` under `/repos`, then
   `repository_index`; verify `run_status: succeeded`, the recorded `branch`
   and `commit_sha`.
5. `code_search` with a natural-language query scoped to the project; confirm
   every hit carries `file_path`, `start_line`/`end_line`, `language`,
   `commit_sha` and a snippet.
6. Ask Kilo a development question about the indexed code and verify the
   answer cites the retrieved paths and line ranges instead of guessing.
7. Isolation: `code_search` the same query under a second project returns no
   chunks from the first project's repository.

## Errors

Every tool returns a structured result. Failures use a flat envelope with a
credential-free message:

```json
{ "status": "error", "error_code": "project_not_found_error", "message": "..." }
```

Boundary errors (registry, indexing, retrieval, schema, embedding, and the
two local input/readiness errors) keep their own sanitized message. Any other
exception is logged with its type and reported as
`error_code: "runtime_error"` with
`"operation failed unexpectedly; see service logs"`, so driver messages,
connection strings and credentials never reach the client.

Declared codes: `repository_identity_conflict`, `active_run_exists`,
`chunk_conflict`, `branch_mismatch`. Codes derived from the error class name
include `tool_input_error`, `application_not_ready_error`,
`schema_incompatible_error`, `project_not_found_error`,
`project_slug_conflict_error`, `invalid_registry_input_error`,
`invalid_canonical_key_error`, `invalid_local_path_error`,
`local_path_unavailable_error`, `git_repository_error`,
`unsupported_branch_error`, `invalid_run_input_error`, `run_not_found_error`,
`invalid_run_transition_error`, `run_not_active_error`,
`invalid_search_query_error`, `invalid_search_limit_error`,
`search_scope_error` and `vector_query_error`.

## Known limitations

- Text-based chunking only (no Tree-sitter/AST parsing); binary and
  oversized files (>1 MiB) are skipped and reported.
- Indexing is synchronous inside the `repository_index` call; large
  repositories can take minutes because embeddings are computed per batch
  on the Unsloth server (300 s request timeout).
- The shared `code_chunks` Qdrant collection is scoped by payload filters
  (`project_id`, `repository_id`, `branch_id`); there is no per-project
  collection.
- No background job framework: a failed run stays terminal and can be
  retried by calling `repository_index` again.
- Re-indexing is additive: a new run creates new chunk rows and new Qdrant
  points for the same branch, while rows and points from earlier runs remain
  as historical snapshots (no automatic archival or pruning). The branch row's
  recorded head commit advances to the newest indexed commit; branch ID, name
  and default flag are preserved and no duplicate branch row is created. Until
  older points are removed, `code_search` can return chunks from a previous run
  of the same branch alongside the current ones; the newest run is not filtered
  in, and old rows are retained for auditability.