import uuid
from datetime import datetime

import sqlalchemy as sa
from sqlalchemy.orm import Mapped, mapped_column

from code_memory.db_models.base import Base

MEMORY_SCOPES = "'global', 'project', 'repository', 'session'"
MEMORY_TYPES = "'decision', 'preference', 'fact', 'convention', 'fix'"

_NOW = sa.text("now()")


class AgentMemory(Base):
    __tablename__ = "agent_memories"

    id: Mapped[uuid.UUID] = mapped_column(primary_key=True)
    scope: Mapped[str] = mapped_column(sa.String(16))
    project_id: Mapped[uuid.UUID | None] = mapped_column(
        sa.ForeignKey("projects.id", name="fk_agent_memories_project_id", ondelete="RESTRICT")
    )
    repository_id: Mapped[uuid.UUID | None] = mapped_column(
        sa.ForeignKey(
            "repositories.id", name="fk_agent_memories_repository_id", ondelete="RESTRICT"
        )
    )
    session_id: Mapped[str | None] = mapped_column(sa.String(128))
    memory_type: Mapped[str] = mapped_column(sa.String(32))
    title: Mapped[str] = mapped_column(sa.String(500))
    content: Mapped[str] = mapped_column(sa.Text)
    importance: Mapped[int] = mapped_column(sa.SmallInteger)
    created_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)
    updated_at: Mapped[datetime] = mapped_column(sa.TIMESTAMP(timezone=True), server_default=_NOW)
    last_accessed_at: Mapped[datetime | None] = mapped_column(sa.TIMESTAMP(timezone=True))
    expires_at: Mapped[datetime | None] = mapped_column(sa.TIMESTAMP(timezone=True))

    __table_args__ = (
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
        sa.Index("ix_agent_memories_scope_project", "scope", "project_id"),
        sa.Index("ix_agent_memories_scope_repository", "scope", "repository_id"),
        sa.Index(
            "ix_agent_memories_expires_at",
            "expires_at",
            postgresql_where=sa.text("expires_at IS NOT NULL"),
        ),
    )
