import asyncio
import os
import uuid
from collections.abc import AsyncIterator, Iterator
from pathlib import Path

import pytest
from alembic.config import Config
from sqlalchemy import text
from sqlalchemy.engine import make_url
from sqlalchemy.ext.asyncio import AsyncEngine, create_async_engine

from alembic import command

SERVICE_ROOT = Path(__file__).resolve().parents[1]
ADMIN_URL_ENV = "CODE_MEMORY_TEST_DATABASE_URL"

MIGRATED_TABLES = (
    "documentation_chunks",
    "documentation_sources",
    "agent_memories",
    "code_chunks",
    "indexing_runs",
    "repository_branches",
    "repositories",
    "projects",
)


@pytest.fixture(scope="session")
def admin_database_url() -> str:
    url = os.environ.get(ADMIN_URL_ENV)
    if not url:
        pytest.skip(f"{ADMIN_URL_ENV} not set; PostgreSQL integration tests skipped")
    return url


@pytest.fixture(scope="session")
def scratch_database_url(admin_database_url: str) -> Iterator[str]:
    admin = make_url(admin_database_url)
    name = f"code_memory_test_{uuid.uuid4().hex[:12]}"
    scratch = admin.set(database=name)
    scratch_url = scratch.render_as_string(hide_password=False)

    async def _create() -> None:
        engine = create_async_engine(admin, isolation_level="AUTOCOMMIT")
        try:
            async with engine.connect() as conn:
                await conn.execute(text(f'CREATE DATABASE "{name}"'))
        finally:
            await engine.dispose()

    async def _drop() -> None:
        engine = create_async_engine(admin.set(database="postgres"), isolation_level="AUTOCOMMIT")
        try:
            async with engine.connect() as conn:
                await conn.execute(text(f'DROP DATABASE IF EXISTS "{name}" WITH (FORCE)'))
        finally:
            await engine.dispose()

    asyncio.run(_create())
    try:
        cfg = Config(str(SERVICE_ROOT / "alembic.ini"))
        cfg.set_main_option("sqlalchemy.url", scratch_url)
        command.upgrade(cfg, "head")
        yield scratch_url
    finally:
        asyncio.run(_drop())


@pytest.fixture
async def db_engine(scratch_database_url: str) -> AsyncIterator[AsyncEngine]:
    engine = create_async_engine(scratch_database_url)
    tables = ", ".join(MIGRATED_TABLES)
    async with engine.begin() as conn:
        await conn.execute(text(f"TRUNCATE TABLE {tables} CASCADE"))
    try:
        yield engine
    finally:
        await engine.dispose()
