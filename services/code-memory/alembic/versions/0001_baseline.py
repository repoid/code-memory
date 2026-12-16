"""Baseline schema: all eight tables per docs/architecture/data-model.md.

Creates projects, repositories, repository_branches, indexing_runs,
code_chunks, agent_memories, documentation_sources, documentation_chunks
with all named CHECK constraints, unique keys, composite foreign keys,
partial unique indexes, and ON DELETE policies from the CM-02-M1 design.
"""

from collections.abc import Sequence

import sqlalchemy as sa

from alembic import op

revision: str = "0001_baseline"
down_revision: str | None = None
branch_labels: Sequence[str] | None = None
depends_on: Sequence[str] | None = None

SLUG_PATTERN = r"^[a-z0-9][a-z0-9-]{1,62}[a-z0-9]$"
COMMIT_SHA_PATTERN = r"^[0-9a-fA-F]{40}$"

RUN_STATUSES = "'pending', 'running', 'succeeded', 'failed', 'cancelled'"
ACTIVE_RUN_STATUSES = "'pending', 'running'"
CHUNK_KINDS = "'symbol', 'file', 'block'"
MEMORY_TYPES = "'decision', 'preference', 'fact', 'convention', 'fix'"
MEMORY_SCOPES = "'global', 'project', 'repository', 'session'"
DOC_SCOPES = "'global', 'project', 'repository'"
DOC_SOURCE_TYPES = "'file', 'url', 'text'"

TABLES_IN_DROP_ORDER = (
    "documentation_chunks",
    "documentation_sources",
    "agent_memories",
    "code_chunks",
    "indexing_runs",
    "repository_branches",
    "repositories",
    "projects",
)


def _timestamp_columns() -> list[sa.Column]:
    return [
        sa.Column(
            "created_at",
            sa.TIMESTAMP(timezone=True),
            nullable=False,
            server_default=sa.text("now()"),
        ),
        sa.Column(
            "updated_at",
            sa.TIMESTAMP(timezone=True),
            nullable=False,
            server_default=sa.text("now()"),
        ),
    ]


def upgrade() -> None:
    op.create_table(
        "projects",
        sa.Column("id", sa.Uuid(), nullable=False),
        sa.Column("slug", sa.String(64), nullable=False),
        sa.Column("display_name", sa.String(200), nullable=False),
        sa.Column("description", sa.Text(), nullable=True),
        *_timestamp_columns(),
        sa.PrimaryKeyConstraint("id"),
        sa.UniqueConstraint("slug", name="uq_projects_slug"),
        sa.CheckConstraint(f"slug ~ '{SLUG_PATTERN}'", name="ck_projects_slug"),
    )

    op.create_table(
        "repositories",
        sa.Column("id", sa.Uuid(), nullable=False),
        sa.Column("project_id", sa.Uuid(), nullable=False),
        sa.Column("canonical_key", sa.String(512), nullable=False),
        sa.Column("remote_url", sa.String(2048), nullable=True),
        sa.Column("name", sa.String(200), nullable=False),
        sa.Column("description", sa.Text(), nullable=True),
        sa.Column("local_path", sa.String(4096), nullable=True),
        *_timestamp_columns(),
        sa.PrimaryKeyConstraint("id"),
        sa.ForeignKeyConstraint(
            ["project_id"],
            ["projects.id"],
            name="fk_repositories_project_id",
            ondelete="RESTRICT",
        ),
        sa.UniqueConstraint("canonical_key", name="uq_repositories_canonical_key"),
        sa.UniqueConstraint("project_id", "id", name="uk_repositories_project_id"),
    )
    op.create_index("ix_repositories_project_id", "repositories", ["project_id"])

    op.create_table(
        "repository_branches",
        sa.Column("id", sa.Uuid(), nullable=False),
        sa.Column("repository_id", sa.Uuid(), nullable=False),
        sa.Column("branch_name", sa.String(255), nullable=False),
        sa.Column("head_commit_sha", sa.String(40), nullable=False),
        sa.Column("is_default", sa.Boolean(), nullable=False, server_default=sa.text("false")),
        *_timestamp_columns(),
        sa.PrimaryKeyConstraint("id"),
        sa.ForeignKeyConstraint(
            ["repository_id"],
            ["repositories.id"],
            name="fk_repository_branches_repository_id",
            ondelete="RESTRICT",
        ),
        sa.CheckConstraint(
            f"head_commit_sha ~ '{COMMIT_SHA_PATTERN}'",
            name="ck_repository_branches_head_commit_sha",
        ),
        sa.UniqueConstraint(
            "repository_id", "branch_name", name="uq_repository_branches_repo_branch"
        ),
        sa.UniqueConstraint("repository_id", "id", name="uk_repository_branches_repo_id"),
    )
    op.create_index(
        "uq_repository_branches_default",
        "repository_branches",
        ["repository_id"],
        unique=True,
        postgresql_where=sa.text("is_default"),
    )

    op.create_table(
        "indexing_runs",
        sa.Column("id", sa.Uuid(), nullable=False),
        sa.Column("repository_id", sa.Uuid(), nullable=False),
        sa.Column("branch_id", sa.Uuid(), nullable=False),
        sa.Column("commit_sha", sa.String(40), nullable=False),
        sa.Column("status", sa.String(16), nullable=False),
        sa.Column("files_total", sa.Integer(), nullable=True),
        sa.Column("files_indexed", sa.Integer(), nullable=True),
        sa.Column("chunks_total", sa.Integer(), nullable=True),
        sa.Column("error_message", sa.Text(), nullable=True),
        sa.Column("started_at", sa.TIMESTAMP(timezone=True), nullable=True),
        sa.Column("finished_at", sa.TIMESTAMP(timezone=True), nullable=True),
        *_timestamp_columns(),
        sa.PrimaryKeyConstraint("id"),
        sa.ForeignKeyConstraint(
            ["repository_id"],
            ["repositories.id"],
            name="fk_indexing_runs_repository_id",
            ondelete="RESTRICT",
        ),
        sa.ForeignKeyConstraint(
            ["repository_id", "branch_id"],
            ["repository_branches.repository_id", "repository_branches.id"],
            name="fk_indexing_runs_repository_branch",
            ondelete="RESTRICT",
        ),
        sa.CheckConstraint(
            f"commit_sha ~ '{COMMIT_SHA_PATTERN}'", name="ck_indexing_runs_commit_sha"
        ),
        sa.CheckConstraint(f"status IN ({RUN_STATUSES})", name="ck_indexing_runs_status"),
        sa.UniqueConstraint(
            "repository_id",
            "branch_id",
            "id",
            "commit_sha",
            name="uk_indexing_runs_repo_branch_id_commit",
        ),
    )
    op.create_index(
        "ix_indexing_runs_repo_branch_time",
        "indexing_runs",
        ["repository_id", "branch_id", "created_at"],
        postgresql_ops={"created_at": "DESC"},
    )
    op.create_index(
        "uq_indexing_runs_active",
        "indexing_runs",
        ["repository_id", "branch_id"],
        unique=True,
        postgresql_where=sa.text(f"status IN ({ACTIVE_RUN_STATUSES})"),
    )

    op.create_table(
        "code_chunks",
        sa.Column("id", sa.Uuid(), nullable=False),
        sa.Column("repository_id", sa.Uuid(), nullable=False),
        sa.Column("branch_id", sa.Uuid(), nullable=False),
        sa.Column("run_id", sa.Uuid(), nullable=False),
        sa.Column("ordinal", sa.Integer(), nullable=False),
        sa.Column("commit_sha", sa.String(40), nullable=False),
        sa.Column("file_path", sa.String(4096), nullable=False),
        sa.Column("language", sa.String(64), nullable=True),
        sa.Column("symbol", sa.String(512), nullable=True),
        sa.Column("chunk_kind", sa.String(16), nullable=False),
        sa.Column("start_line", sa.Integer(), nullable=False),
        sa.Column("end_line", sa.Integer(), nullable=False),
        sa.Column("content", sa.Text(), nullable=False),
        sa.Column("content_hash", sa.String(64), nullable=False),
        sa.Column("token_count", sa.Integer(), nullable=True),
        sa.Column(
            "created_at",
            sa.TIMESTAMP(timezone=True),
            nullable=False,
            server_default=sa.text("now()"),
        ),
        sa.PrimaryKeyConstraint("id"),
        sa.ForeignKeyConstraint(
            ["repository_id"],
            ["repositories.id"],
            name="fk_code_chunks_repository_id",
            ondelete="RESTRICT",
        ),
        sa.ForeignKeyConstraint(
            ["repository_id", "branch_id"],
            ["repository_branches.repository_id", "repository_branches.id"],
            name="fk_code_chunks_repository_branch",
            ondelete="RESTRICT",
        ),
        sa.ForeignKeyConstraint(
            ["repository_id", "branch_id", "run_id", "commit_sha"],
            [
                "indexing_runs.repository_id",
                "indexing_runs.branch_id",
                "indexing_runs.id",
                "indexing_runs.commit_sha",
            ],
            name="fk_code_chunks_run_provenance",
            ondelete="RESTRICT",
        ),
        sa.CheckConstraint("ordinal >= 0", name="ck_code_chunks_ordinal"),
        sa.CheckConstraint(
            f"commit_sha ~ '{COMMIT_SHA_PATTERN}'", name="ck_code_chunks_commit_sha"
        ),
        sa.CheckConstraint(f"chunk_kind IN ({CHUNK_KINDS})", name="ck_code_chunks_chunk_kind"),
        sa.CheckConstraint(
            "start_line >= 1 AND end_line >= 1 AND end_line >= start_line",
            name="ck_code_chunks_line_order",
        ),
        sa.CheckConstraint(
            "token_count IS NULL OR token_count >= 0", name="ck_code_chunks_token_count"
        ),
        sa.UniqueConstraint("run_id", "ordinal", name="uq_code_chunks_run_ordinal"),
    )
    op.create_index(
        "ix_code_chunks_repo_branch_commit",
        "code_chunks",
        ["repository_id", "branch_id", "commit_sha"],
    )

    op.create_table(
        "agent_memories",
        sa.Column("id", sa.Uuid(), nullable=False),
        sa.Column("scope", sa.String(16), nullable=False),
        sa.Column("project_id", sa.Uuid(), nullable=True),
        sa.Column("repository_id", sa.Uuid(), nullable=True),
        sa.Column("session_id", sa.String(128), nullable=True),
        sa.Column("memory_type", sa.String(32), nullable=False),
        sa.Column("title", sa.String(500), nullable=False),
        sa.Column("content", sa.Text(), nullable=False),
        sa.Column("importance", sa.SmallInteger(), nullable=False),
        *_timestamp_columns(),
        sa.Column("last_accessed_at", sa.TIMESTAMP(timezone=True), nullable=True),
        sa.Column("expires_at", sa.TIMESTAMP(timezone=True), nullable=True),
        sa.PrimaryKeyConstraint("id"),
        sa.ForeignKeyConstraint(
            ["project_id"],
            ["projects.id"],
            name="fk_agent_memories_project_id",
            ondelete="RESTRICT",
        ),
        sa.ForeignKeyConstraint(
            ["repository_id"],
            ["repositories.id"],
            name="fk_agent_memories_repository_id",
            ondelete="RESTRICT",
        ),
        sa.ForeignKeyConstraint(
            ["project_id", "repository_id"],
            ["repositories.project_id", "repositories.id"],
            name="fk_agent_memories_repository_in_project",
            ondelete="RESTRICT",
        ),
        sa.CheckConstraint(f"scope IN ({MEMORY_SCOPES})", name="ck_agent_memories_scope"),
        sa.CheckConstraint(
            "(scope = 'global' AND project_id IS NULL AND repository_id IS NULL"
            " AND session_id IS NULL)"
            " OR (scope = 'project' AND project_id IS NOT NULL"
            " AND repository_id IS NULL AND session_id IS NULL)"
            " OR (scope = 'repository' AND project_id IS NOT NULL"
            " AND repository_id IS NOT NULL AND session_id IS NULL)"
            " OR (scope = 'session' AND session_id IS NOT NULL)",
            name="ck_agent_memories_scope_ownership",
        ),
        sa.CheckConstraint(
            "repository_id IS NULL OR project_id IS NOT NULL",
            name="ck_agent_memories_repo_implies_project",
        ),
        sa.CheckConstraint(
            f"memory_type IN ({MEMORY_TYPES})", name="ck_agent_memories_memory_type"
        ),
        sa.CheckConstraint("importance BETWEEN 0 AND 100", name="ck_agent_memories_importance"),
    )
    op.create_index("ix_agent_memories_scope_project", "agent_memories", ["scope", "project_id"])
    op.create_index(
        "ix_agent_memories_scope_repository", "agent_memories", ["scope", "repository_id"]
    )
    op.create_index(
        "ix_agent_memories_expires_at",
        "agent_memories",
        ["expires_at"],
        postgresql_where=sa.text("expires_at IS NOT NULL"),
    )

    op.create_table(
        "documentation_sources",
        sa.Column("id", sa.Uuid(), nullable=False),
        sa.Column("scope", sa.String(16), nullable=False),
        sa.Column("project_id", sa.Uuid(), nullable=True),
        sa.Column("repository_id", sa.Uuid(), nullable=True),
        sa.Column("source_type", sa.String(16), nullable=False),
        sa.Column("uri", sa.String(2048), nullable=True),
        sa.Column("title", sa.String(500), nullable=False),
        sa.Column("content_hash", sa.String(64), nullable=False),
        *_timestamp_columns(),
        sa.PrimaryKeyConstraint("id"),
        sa.ForeignKeyConstraint(
            ["project_id"],
            ["projects.id"],
            name="fk_documentation_sources_project_id",
            ondelete="RESTRICT",
        ),
        sa.ForeignKeyConstraint(
            ["repository_id"],
            ["repositories.id"],
            name="fk_documentation_sources_repository_id",
            ondelete="RESTRICT",
        ),
        sa.ForeignKeyConstraint(
            ["project_id", "repository_id"],
            ["repositories.project_id", "repositories.id"],
            name="fk_documentation_sources_repository_in_project",
            ondelete="RESTRICT",
        ),
        sa.CheckConstraint(f"scope IN ({DOC_SCOPES})", name="ck_documentation_sources_scope"),
        sa.CheckConstraint(
            "(scope = 'global' AND project_id IS NULL AND repository_id IS NULL)"
            " OR (scope = 'project' AND project_id IS NOT NULL"
            " AND repository_id IS NULL)"
            " OR (scope = 'repository' AND project_id IS NOT NULL"
            " AND repository_id IS NOT NULL)",
            name="ck_documentation_sources_scope_ownership",
        ),
        sa.CheckConstraint(
            "repository_id IS NULL OR project_id IS NOT NULL",
            name="ck_documentation_sources_repo_implies_project",
        ),
        sa.CheckConstraint(
            f"source_type IN ({DOC_SOURCE_TYPES})", name="ck_documentation_sources_source_type"
        ),
    )
    op.create_index(
        "uq_documentation_sources_global_hash",
        "documentation_sources",
        ["content_hash"],
        unique=True,
        postgresql_where=sa.text("scope = 'global'"),
    )
    op.create_index(
        "uq_documentation_sources_project_hash",
        "documentation_sources",
        ["project_id", "content_hash"],
        unique=True,
        postgresql_where=sa.text("scope = 'project'"),
    )
    op.create_index(
        "uq_documentation_sources_repo_hash",
        "documentation_sources",
        ["repository_id", "content_hash"],
        unique=True,
        postgresql_where=sa.text("scope = 'repository'"),
    )

    op.create_table(
        "documentation_chunks",
        sa.Column("id", sa.Uuid(), nullable=False),
        sa.Column("source_id", sa.Uuid(), nullable=False),
        sa.Column("ordinal", sa.Integer(), nullable=False),
        sa.Column("content", sa.Text(), nullable=False),
        sa.Column("content_hash", sa.String(64), nullable=False),
        sa.Column("token_count", sa.Integer(), nullable=True),
        sa.Column("start_char", sa.Integer(), nullable=True),
        sa.Column("end_char", sa.Integer(), nullable=True),
        sa.Column(
            "created_at",
            sa.TIMESTAMP(timezone=True),
            nullable=False,
            server_default=sa.text("now()"),
        ),
        sa.PrimaryKeyConstraint("id"),
        sa.ForeignKeyConstraint(
            ["source_id"],
            ["documentation_sources.id"],
            name="fk_documentation_chunks_source_id",
            ondelete="CASCADE",
        ),
        sa.UniqueConstraint("source_id", "ordinal", name="uq_documentation_chunks_source_ordinal"),
    )


def downgrade() -> None:
    for table in TABLES_IN_DROP_ORDER:
        op.drop_table(table)
