import uuid
from datetime import datetime

import sqlalchemy as sa
from sqlalchemy.orm import Mapped, mapped_column

from code_memory.db_models.base import Base

SLUG_PATTERN = r"^[a-z0-9][a-z0-9-]{1,62}[a-z0-9]$"
COMMIT_SHA_PATTERN = r"^[0-9a-fA-F]{40}$"
RUN_STATUSES = "'pending', 'running', 'succeeded', 'failed', 'cancelled'"
ACTIVE_RUN_STATUSES = "'pending', 'running'"
CHUNK_KINDS = "'symbol', 'file', 'block'"

_NOW = sa.text("now()")


class Project(Base):
    __tablename__ = "projects"

    id: Mapped[uuid.UUID] = mapped_column(primary_key=True)
    slug: Mapped[str] = mapped_column(sa.String(64))
    display_name: Mapped[str] = mapped_column(sa.String(200))
    description: Mapped[str | None] = mapped_column(sa.Text)
    created_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)
    updated_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)

    __table_args__ = (
        sa.UniqueConstraint("slug", name="uq_projects_slug"),
        sa.CheckConstraint(f"slug ~ '{SLUG_PATTERN}'", name="ck_projects_slug"),
    )


class Repository(Base):
    __tablename__ = "repositories"

    id: Mapped[uuid.UUID] = mapped_column(primary_key=True)
    project_id: Mapped[uuid.UUID] = mapped_column(
        sa.ForeignKey("projects.id", name="fk_repositories_project_id", ondelete="RESTRICT")
    )
    canonical_key: Mapped[str] = mapped_column(sa.String(512))
    remote_url: Mapped[str | None] = mapped_column(sa.String(2048))
    name: Mapped[str] = mapped_column(sa.String(200))
    description: Mapped[str | None] = mapped_column(sa.Text)
    local_path: Mapped[str | None] = mapped_column(sa.String(4096))
    created_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)
    updated_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)

    __table_args__ = (
        sa.UniqueConstraint("canonical_key", name="uq_repositories_canonical_key"),
        sa.UniqueConstraint("project_id", "id", name="uk_repositories_project_id"),
        sa.Index("ix_repositories_project_id", "project_id"),
    )


class RepositoryBranch(Base):
    __tablename__ = "repository_branches"

    id: Mapped[uuid.UUID] = mapped_column(primary_key=True)
    repository_id: Mapped[uuid.UUID] = mapped_column(
        sa.ForeignKey(
            "repositories.id",
            name="fk_repository_branches_repository_id",
            ondelete="RESTRICT",
        )
    )
    branch_name: Mapped[str] = mapped_column(sa.String(255))
    head_commit_sha: Mapped[str] = mapped_column(sa.String(40))
    is_default: Mapped[bool] = mapped_column(sa.Boolean, server_default=sa.text("false"))
    created_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)
    updated_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)

    __table_args__ = (
        sa.CheckConstraint(
            f"head_commit_sha ~ '{COMMIT_SHA_PATTERN}'",
            name="ck_repository_branches_head_commit_sha",
        ),
        sa.UniqueConstraint(
            "repository_id", "branch_name", name="uq_repository_branches_repo_branch"
        ),
        sa.UniqueConstraint("repository_id", "id", name="uk_repository_branches_repo_id"),
        sa.Index(
            "uq_repository_branches_default",
            "repository_id",
            unique=True,
            postgresql_where=sa.text("is_default"),
        ),
    )


class IndexingRun(Base):
    __tablename__ = "indexing_runs"

    id: Mapped[uuid.UUID] = mapped_column(primary_key=True)
    repository_id: Mapped[uuid.UUID] = mapped_column(
        sa.ForeignKey("repositories.id", name="fk_indexing_runs_repository_id", ondelete="RESTRICT")
    )
    branch_id: Mapped[uuid.UUID] = mapped_column(sa.Uuid)
    commit_sha: Mapped[str] = mapped_column(sa.String(40))
    status: Mapped[str] = mapped_column(sa.String(16))
    files_total: Mapped[int | None] = mapped_column(sa.Integer)
    files_indexed: Mapped[int | None] = mapped_column(sa.Integer)
    chunks_total: Mapped[int | None] = mapped_column(sa.Integer)
    error_message: Mapped[str | None] = mapped_column(sa.Text)
    started_at: Mapped[datetime | None] = mapped_column(sa.TIMESTAMP(timezone=True))
    finished_at: Mapped[datetime | None] = mapped_column(sa.TIMESTAMP(timezone=True))
    created_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)
    updated_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)

    __table_args__ = (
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
        sa.Index(
            "ix_indexing_runs_repo_branch_time",
            "repository_id",
            "branch_id",
            sa.text("created_at DESC"),
        ),
        sa.Index(
            "uq_indexing_runs_active",
            "repository_id",
            "branch_id",
            unique=True,
            postgresql_where=sa.text(f"status IN ({ACTIVE_RUN_STATUSES})"),
        ),
    )


class CodeChunk(Base):
    __tablename__ = "code_chunks"

    id: Mapped[uuid.UUID] = mapped_column(primary_key=True)
    repository_id: Mapped[uuid.UUID] = mapped_column(
        sa.ForeignKey("repositories.id", name="fk_code_chunks_repository_id", ondelete="RESTRICT")
    )
    branch_id: Mapped[uuid.UUID] = mapped_column(sa.Uuid)
    run_id: Mapped[uuid.UUID] = mapped_column(sa.Uuid)
    ordinal: Mapped[int] = mapped_column(sa.Integer)
    commit_sha: Mapped[str] = mapped_column(sa.String(40))
    file_path: Mapped[str] = mapped_column(sa.String(4096))
    language: Mapped[str | None] = mapped_column(sa.String(64))
    symbol: Mapped[str | None] = mapped_column(sa.String(512))
    chunk_kind: Mapped[str] = mapped_column(sa.String(16))
    start_line: Mapped[int] = mapped_column(sa.Integer)
    end_line: Mapped[int] = mapped_column(sa.Integer)
    content: Mapped[str] = mapped_column(sa.Text)
    content_hash: Mapped[str] = mapped_column(sa.String(64))
    token_count: Mapped[int | None] = mapped_column(sa.Integer)
    created_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)

    __table_args__ = (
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
        sa.Index(
            "ix_code_chunks_repo_branch_commit",
            "repository_id",
            "branch_id",
            "commit_sha",
        ),
    )
