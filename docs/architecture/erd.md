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
        string head_commit_sha "40 hex"
        bool is_default "at most one per repo"
        timestamptz created_at
        timestamptz updated_at
    }

    INDEXING_RUNS {
        uuid id PK
        uuid repository_id FK "-> repositories.id RESTRICT"
        uuid branch_id FK "-> repository_branches.id CASCADE"
        string commit_sha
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
        uuid run_id FK "-> indexing_runs.id RESTRICT"
        int ordinal "UNIQUE with run_id"
        string commit_sha "denormalized provenance"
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
        uuid project_id FK "nullable, CHECK-per-scope"
        uuid repository_id FK "nullable, CHECK-per-scope"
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
        uuid project_id FK "nullable, CHECK-per-scope"
        uuid repository_id FK "nullable, CHECK-per-scope"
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
  (`uk_repositories_project_id`, `uk_repository_branches_repo_id`, partial unique
  indexes for active runs and default branch) to keep it readable;
  [data-model.md](data-model.md) is authoritative.
- `agent_memories` and `documentation_sources` carry nullable ownership columns whose
  validity depends on `scope`; the CHECK constraints encode this (not representable in
  Mermaid). See [ownership-and-isolation.md](ownership-and-isolation.md).
- Qdrant columns are intentionally absent: vectors are not stored in PostgreSQL, and the
  point-id linkage is a runtime contract, not a database relationship.