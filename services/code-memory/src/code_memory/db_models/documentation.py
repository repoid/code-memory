import uuid
from datetime import datetime

import sqlalchemy as sa
from sqlalchemy.orm import Mapped, mapped_column

from code_memory.db_models.base import Base

DOC_SCOPES = "'global', 'project', 'repository'"
DOC_SOURCE_TYPES = "'file', 'url', 'text'"

_NOW = sa.text("now()")


class DocumentationSource(Base):
    __tablename__ = "documentation_sources"

    id: Mapped[uuid.UUID] = mapped_column(primary_key=True)
    scope: Mapped[str] = mapped_column(sa.String(16))
    project_id: Mapped[uuid.UUID | None] = mapped_column(
        sa.ForeignKey(
            "projects.id", name="fk_documentation_sources_project_id", ondelete="RESTRICT"
        )
    )
    repository_id: Mapped[uuid.UUID | None] = mapped_column(
        sa.ForeignKey(
            "repositories.id",
            name="fk_documentation_sources_repository_id",
            ondelete="RESTRICT",
        )
    )
    source_type: Mapped[str] = mapped_column(sa.String(16))
    uri: Mapped[str | None] = mapped_column(sa.String(2048))
    title: Mapped[str] = mapped_column(sa.String(500))
    content_hash: Mapped[str] = mapped_column(sa.String(64))
    created_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)
    updated_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)

    __table_args__ = (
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
            f"source_type IN ({DOC_SOURCE_TYPES})",
            name="ck_documentation_sources_source_type",
        ),
        sa.Index(
            "uq_documentation_sources_global_hash",
            "content_hash",
            unique=True,
            postgresql_where=sa.text("scope = 'global'"),
        ),
        sa.Index(
            "uq_documentation_sources_project_hash",
            "project_id",
            "content_hash",
            unique=True,
            postgresql_where=sa.text("scope = 'project'"),
        ),
        sa.Index(
            "uq_documentation_sources_repo_hash",
            "repository_id",
            "content_hash",
            unique=True,
            postgresql_where=sa.text("scope = 'repository'"),
        ),
    )


class DocumentationChunk(Base):
    __tablename__ = "documentation_chunks"

    id: Mapped[uuid.UUID] = mapped_column(primary_key=True)
    source_id: Mapped[uuid.UUID] = mapped_column(
        sa.ForeignKey(
            "documentation_sources.id",
            name="fk_documentation_chunks_source_id",
            ondelete="CASCADE",
        )
    )
    ordinal: Mapped[int] = mapped_column(sa.Integer)
    content: Mapped[str] = mapped_column(sa.Text)
    content_hash: Mapped[str] = mapped_column(sa.String(64))
    token_count: Mapped[int | None] = mapped_column(sa.Integer)
    start_char: Mapped[int | None] = mapped_column(sa.Integer)
    end_char: Mapped[int | None] = mapped_column(sa.Integer)
    created_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)

    __table_args__ = (
        sa.UniqueConstraint("source_id", "ordinal", name="uq_documentation_chunks_source_ordinal"),
    )
