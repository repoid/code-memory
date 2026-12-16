# Entity-Relationship Diagram (CM-02-M1)

Mermaid ERD for the PostgreSQL schema. Cardinalities reflect the FK rules in
[data-model.md](data-model.md); `||--o{` = one-to-zero-or-more.

```mermaid
erDiagram
    PROJECTS ||--o{ REPOSITORIES : "owns"
    PROJECTS ||--o{ AGENT_MEMORIES : "project scope"
    PROJECTS ||--o{ DOCUMENTATION_SOURCES : "project scope"
    REPOSITORIES ||--o{ REPOSITORY_BRANCHES : "has"
    REPOSITORIES ||--o{ INDEXING_RUNS : "triggers"
    REPOSITORIES ||--o{ CODE_CHUNKS : "contains"
    REPOSITORIES ||--o{ AGENT_MEMORIES : "repository scope"
    REPOSITORIES ||--o{ DOCUMENTATION_SOURCES : "repository scope"
    REPOSITORY_BRANCHES ||--o{ INDEXING_RUNS : "scoped to"
    REPOSITORY_BRANCHES ||--o{ CODE_CHUNKS : "scoped to"
    INDEXING_RUNS ||--o{ CODE_CHUNKS : "produces"
    DOCUMENTATION_SOURCES ||--o{ DOCUMENTATION_CHUNKS : "splits into"

    PROJECTS {
        uuid id PK
        string slug UK "unique, machine-readable"
        string display_name
        text description
        timestamptz created_at
        timestamptz updated_at
    }

    REPOSITORIES {
        uuid id PK
        uuid project_id FK "-> projects.id RESTRICT"
        string canonical_key UK "path-independent identity"
        string remote_url "secret-free, nullable"
        string name
        text description
        string local_path "mutable metadata, NOT identity"
        timestamptz created_at
        timestamptz updated_at
    }

    REPOSITORY_BRANCHES {
        uuid id PK
        uuid repository_id FK "-> repositories.id RESTRICT"
        string branch_name "UNIQUE with repository_id"
        string head_commit_sha "40 hex CHECK"
        bool is_default "at most one per repo"
        timestamptz created_at
        timestamptz updated_at
    }

    INDEXING_RUNS {
        uuid id PK
        uuid repository_id FK "-> repositories.id RESTRICT"
        uuid branch_id FK "composite -> repository_branches(repository_id,id) RESTRICT"
        string commit_sha "40 hex CHECK ck_indexing_runs_commit_sha"
        string status "pending|running|succeeded|failed|cancelled"
        int files_total
        int files_indexed
        int chunks_total
        text error_message "sanitized"
        timestamptz started_at
        timestamptz finished_at
        timestamptz created_at
        timestamptz updated_at
    }

    CODE_CHUNKS {
        uuid id PK "= Qdrant point UUID (code_chunks)"
        uuid repository_id FK "-> repositories.id RESTRICT"
        uuid branch_id FK "composite -> repository_branches(repository_id,id)"
        uuid run_id FK "composite -> indexing_runs(repository_id,branch_id,id,commit_sha)"
        int ordinal "UNIQUE with run_id"
        string commit_sha "40 hex CHECK; equality with run via composite FK"
        string file_path "repo-relative"
        string language
        string symbol
        string chunk_kind "symbol|file|block"
        int start_line
        int end_line
        text content
        string content_hash "sha256"
        int token_count
        timestamptz created_at
    }

    AGENT_MEMORIES {
        uuid id PK "= Qdrant point UUID (agent_memories)"
        string scope "global|project|repository|session"
        uuid project_id FK "nullable; repo-implies-project CHECK"
        uuid repository_id FK "nullable; composite -> repositories(project_id,id)"
        string session_id "opaque caller string"
        string memory_type
        string title
        text content
        smallint importance "0-100"
        timestamptz created_at
        timestamptz updated_at
        timestamptz last_accessed_at
        timestamptz expires_at
    }

    DOCUMENTATION_SOURCES {
        uuid id PK
        string scope "global|project|repository"
        uuid project_id FK "nullable; repo-implies-project CHECK"
        uuid repository_id FK "nullable; composite -> repositories(project_id,id)"
        string source_type "file|url|text"
        string uri "secret-free locator"
        string title
        string content_hash "sha256 of source text"
        timestamptz created_at
        timestamptz updated_at
    }

    DOCUMENTATION_CHUNKS {
        uuid id PK "= Qdrant point UUID (documentation_chunks)"
        uuid source_id FK "-> documentation_sources.id CASCADE"
        int ordinal "UNIQUE with source_id"
        text content
        string content_hash "sha256"
        int token_count
        int start_char
        int end_char
        timestamptz created_at
    }
```

Notes:

- The diagram omits composite-unique keys shown as annotations
  (`uk_repositories_project_id`, `uk_repository_branches_repo_id`,
  `uk_indexing_runs_repo_branch_id_commit`, partial unique indexes for active runs and
  default branch) to keep it readable; [data-model.md](data-model.md) is authoritative.
- `documentation_sources` duplicate-content rejection uses three per-scope partial
  unique indexes (`uq_documentation_sources_global_hash`,
  `uq_documentation_sources_project_hash`, `uq_documentation_sources_repo_hash`) —
  omitted from the diagram; rationale (PostgreSQL NULL semantics) in data-model.md §7.
- Commit SHAs are format-checked (exactly 40 case-insensitive hex chars) on
  `repository_branches.head_commit_sha`, `indexing_runs.commit_sha`, and
  `code_chunks.commit_sha`; this is distinct from 64-hex SHA-256 `content_hash`
  validation (data-model.md §3–5).
- `code_chunks.run_id` uses a 4-column composite FK into `indexing_runs` that also
  enforces commit provenance; there is no standalone run FK.
- `agent_memories` and `documentation_sources` carry nullable ownership columns whose
  validity depends on `scope`; per-scope CHECK constraints plus the universal
  `repository_id IS NULL OR project_id IS NOT NULL` invariant encode this (not
  representable in Mermaid). See [ownership-and-isolation.md](ownership-and-isolation.md).
- **Deletion lifecycle** (not representable in Mermaid): every ownership/provenance FK
  is ON DELETE RESTRICT; the only CASCADE is `documentation_chunks.source_id`. Branch
  deletion is rejected while runs or chunks exist — history is preserved, and cleanup
  or archival is an explicit prerequisite. See data-model.md
  "Referential integrity and deletion lifecycle".
- Qdrant columns are intentionally absent: vectors are not stored in PostgreSQL, and the
  point-id linkage is a runtime contract, not a database relationship.