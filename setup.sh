
#!/usr/bin/env bash
set -euo pipefail

# --------------------------------------------------
# .env
# --------------------------------------------------

cat > .env <<EOF
# Workspace
WORKSPACE_ROOT=${HOME}/.workspace

# PostgreSQL
POSTGRES_USER=code_memory
POSTGRES_PASSWORD=$(openssl rand -hex 32)
POSTGRES_DB=code_memory

# Qdrant
QDRANT_API_KEY=$(openssl rand -hex 32)

# Redis
REDIS_MAX_MEMORY=256mb

# Unsloth Studio
UNSLOTH_STUDIO_PASSWORD=$(openssl rand -hex 24)
UNSLOTH_API_KEY=CHANGE_ME_AFTER_CREATING_API_KEY

# Embedding model
EMBEDDING_MODEL=unsloth/Qwen3-Embedding-0.6B
EOF

# --------------------------------------------------
# .gitignore
# --------------------------------------------------

cat > .gitignore <<'EOF'
.env
.env.*
!.env.example

data/
**/__pycache__/
**/*.py[cod]
.pytest_cache/
.mypy_cache/
.ruff_cache/
.venv/
.coverage
dist/
build/
*.egg-info/
EOF

# --------------------------------------------------
# services/code-memory/pyproject.toml
# --------------------------------------------------

cat > services/code-memory/pyproject.toml <<'EOF'
[project]
name = "code-memory"
version = "0.1.0"
description = "Code indexing, semantic retrieval and persistent AI agent memory"
requires-python = ">=3.12"
dependencies = [
    "fastmcp>=2.0,<3.0",
    "openai>=2.0",
    "qdrant-client>=1.15",
    "redis>=6.0",
    "sqlalchemy[asyncio]>=2.0",
    "asyncpg>=0.30",
    "pydantic-settings>=2.0",
    "tree-sitter-language-pack>=0.10",
]

[project.optional-dependencies]
dev = [
    "pytest>=8.0",
    "pytest-asyncio>=1.0",
    "ruff>=0.12",
    "mypy>=1.0",
]

[build-system]
requires = ["hatchling"]
build-backend = "hatchling.build"

[tool.hatch.build.targets.wheel]
packages = ["src/code_memory"]

[tool.ruff]
line-length = 100
target-version = "py312"

[tool.pytest.ini_options]
asyncio_mode = "auto"
testpaths = ["tests"]
EOF

# --------------------------------------------------
# services/code-memory/Dockerfile
# --------------------------------------------------

cat > services/code-memory/Dockerfile <<'EOF'
FROM python:3.12-slim

ENV PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1 \
    PYTHONPATH=/app/src

WORKDIR /app

RUN apt-get update && \
    apt-get install -y --no-install-recommends \
        git \
        build-essential \
    && rm -rf /var/lib/apt/lists/*

COPY pyproject.toml uv.lock ./

RUN pip install --no-cache-dir uv && \
    uv sync --frozen --no-dev

COPY src/ ./src/

RUN useradd --create-home --uid 10001 appuser && \
    mkdir -p /app/logs && \
    chown -R appuser:appuser /app

USER appuser

EXPOSE 8000

CMD ["uv", "run", "--frozen", "--no-sync", \
     "python", "-m", "code_memory.main"]
EOF

# --------------------------------------------------
# compose.yaml
# --------------------------------------------------

cat > compose.yaml <<'EOF'
name: code-memory-stack

services:

  code-memory:
    build:
      context: ./services/code-memory
      dockerfile: Dockerfile

    image: local/code-memory:dev
    container_name: code-memory
    restart: unless-stopped
    init: true

    depends_on:
      postgres:
        condition: service_healthy
      redis:
        condition: service_healthy
      qdrant:
        condition: service_started
      unsloth:
        condition: service_started

    ports:
      - "127.0.0.1:8000:8000"

    environment:
      APP_ENV: production
      MCP_HOST: 0.0.0.0
      MCP_PORT: 8000

      DATABASE_URL: postgresql+asyncpg://${POSTGRES_USER}:${POSTGRES_PASSWORD}@postgres:5432/${POSTGRES_DB}

      REDIS_URL: redis://redis:6379/0

      QDRANT_URL: http://qdrant:6333
      QDRANT_API_KEY: ${QDRANT_API_KEY}

      QDRANT_CODE_COLLECTION: code_chunks
      QDRANT_MEMORY_COLLECTION: agent_memories
      QDRANT_DOCS_COLLECTION: documentation_chunks

      EMBEDDING_BASE_URL: http://unsloth:8888/v1
      EMBEDDING_MODEL: ${EMBEDDING_MODEL}
      EMBEDDING_API_KEY: ${UNSLOTH_API_KEY}

      WORKSPACE_ROOT: /repos

      INDEXING_BATCH_SIZE: 8
      INDEXING_WORKERS: 1

    volumes:
      - ${WORKSPACE_ROOT}:/repos:ro
      - ./data/logs:/app/logs
      - ./config:/app/config:ro

    networks:
      - memory-net

  postgres:
    image: postgres:17-alpine
    container_name: code-memory-postgres
    restart: unless-stopped

    environment:
      POSTGRES_USER: ${POSTGRES_USER}
      POSTGRES_PASSWORD: ${POSTGRES_PASSWORD}
      POSTGRES_DB: ${POSTGRES_DB}

    volumes:
      - ./data/postgres:/var/lib/postgresql/data

    healthcheck:
      test:
        - CMD-SHELL
        - pg_isready -U "$$POSTGRES_USER" -d "$$POSTGRES_DB"
      interval: 10s
      timeout: 5s
      retries: 10

    networks:
      - memory-net

  qdrant:
    image: qdrant/qdrant:latest
    container_name: code-memory-qdrant
    restart: unless-stopped

    environment:
      QDRANT__SERVICE__API_KEY: ${QDRANT_API_KEY}

    volumes:
      - ./data/qdrant:/qdrant/storage
      - ./data/qdrant-snapshots:/qdrant/snapshots

    ports:
      - "127.0.0.1:6333:6333"

    networks:
      - memory-net

  redis:
    image: redis:8-alpine
    container_name: code-memory-redis
    restart: unless-stopped

    command:
      - redis-server
      - --appendonly
      - "yes"
      - --maxmemory
      - ${REDIS_MAX_MEMORY}
      - --maxmemory-policy
      - noeviction

    volumes:
      - ./data/redis:/data

    healthcheck:
      test: ["CMD", "redis-cli", "ping"]
      interval: 10s
      timeout: 5s
      retries: 10

    networks:
      - memory-net

  unsloth:
    image: unsloth/unsloth
    container_name: code-memory-unsloth
    restart: unless-stopped

    ipc: host

    environment:
      UNSLOTH_STUDIO_PASSWORD: ${UNSLOTH_STUDIO_PASSWORD}

    ports:
      - "127.0.0.1:8888:8888"

    volumes:
      - ./data/unsloth/workspace:/workspace
      - ./data/unsloth/host:/workspace/host
      - ./data/unsloth/huggingface:/workspace/.cache/huggingface
      - ./data/unsloth/studio:/opt/unsloth-studio

    networks:
      - memory-net

networks:
  memory-net:
    driver: bridge
EOF

# --------------------------------------------------
# compose.gpu.yaml
# --------------------------------------------------

cat > compose.gpu.yaml <<'EOF'
services:
  unsloth:
    gpus: all
EOF

# --------------------------------------------------
# Python package files
# --------------------------------------------------

for file in \
  services/code-memory/src/code_memory/__init__.py \
  services/code-memory/src/code_memory/indexer/__init__.py \
  services/code-memory/src/code_memory/embeddings/__init__.py \
  services/code-memory/src/code_memory/retrieval/__init__.py \
  services/code-memory/src/code_memory/memory/__init__.py
do
  touch "$file"
done

# --------------------------------------------------
# FastMCP application entry point
# --------------------------------------------------

cat > services/code-memory/src/code_memory/main.py <<'EOF'
import os

from fastmcp import FastMCP

mcp = FastMCP(
    name="Code Memory",
)


@mcp.tool()
def stack_info() -> dict:
    """Return non-secret information about the Code Memory service configuration."""

    return {
        "service": "Code Memory",
        "environment": os.getenv("APP_ENV", "development"),
        "embedding_model": os.getenv("EMBEDDING_MODEL", "not-configured"),
        "qdrant_code_collection": os.getenv(
            "QDRANT_CODE_COLLECTION", "code_chunks"
        ),
        "qdrant_memory_collection": os.getenv(
            "QDRANT_MEMORY_COLLECTION", "agent_memories"
        ),
    }


def main() -> None:
    host = os.getenv("MCP_HOST", "0.0.0.0")
    port = int(os.getenv("MCP_PORT", "8000"))

    mcp.run(
        transport="http",
        host=host,
        port=port,
    )


if __name__ == "__main__":
    main()
EOF

# --------------------------------------------------
# Generate the dependency lockfile
# --------------------------------------------------

cd services/code-memory
uv lock

echo "Initial Code Memory files created successfully."
