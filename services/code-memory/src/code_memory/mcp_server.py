import logging
import re
import time
import uuid
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from typing import Any

from fastmcp import FastMCP
from qdrant_client import AsyncQdrantClient
from sqlalchemy.ext.asyncio import AsyncEngine
from starlette.requests import Request
from starlette.responses import JSONResponse, Response

from code_memory.application import Application
from code_memory.config import Settings
from code_memory.database.schema import SchemaIncompatibleError
from code_memory.db_models.registry import Project, Repository
from code_memory.embeddings import EmbeddingError, EmbeddingProvider
from code_memory.indexing import IndexingError, RepositoryIndexer
from code_memory.indexing.chunker import DEFAULT_CHUNK_LINES
from code_memory.indexing.discovery import DEFAULT_MAX_FILE_BYTES
from code_memory.indexing.repository_indexer import IndexResult
from code_memory.registry import (
    ProjectRegistryService,
    RegistryError,
    RepositoryRegistryService,
)
from code_memory.retrieval import SearchError, SemanticSearchService
from code_memory.retrieval.search import DEFAULT_SEARCH_LIMIT
from code_memory.sync import QdrantSyncService

logger = logging.getLogger(__name__)

DIAGNOSTIC_TEXT = "code memory embedding diagnostic"

_UUID_RE = re.compile(
    r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
)

NOT_READY_MESSAGE = "the service has no started dependency clients to serve this request"


class ToolInputError(Exception):
    """A tool argument is malformed before any service call is attempted."""


class ApplicationNotReadyError(Exception):
    """The service has no started dependency clients to serve a request."""

    def __init__(self, message: str = NOT_READY_MESSAGE) -> None:
        super().__init__(message)


# Errors whose message is already sanitized at their own boundary: registry,
# indexing, retrieval, schema and embedding errors never carry credentials,
# connection strings or raw driver exceptions. The two local boundary errors
# carry only static, credential-free text describing the rejected input or the
# missing dependency clients.
_SAFE_ERRORS: tuple[type[BaseException], ...] = (
    RegistryError,
    IndexingError,
    SearchError,
    SchemaIncompatibleError,
    EmbeddingError,
    ToolInputError,
    ApplicationNotReadyError,
)


def _error(exc: BaseException) -> dict[str, Any]:
    """Convert one exception into a structured, secret-free tool response."""
    if isinstance(exc, _SAFE_ERRORS):
        return {"status": "error", "error_code": _error_code(exc), "message": str(exc)}
    logger.warning("Tool failed unexpectedly: %s", type(exc).__name__)
    return {
        "status": "error",
        "error_code": _error_code(exc),
        "message": "operation failed unexpectedly; see service logs",
    }


def _error_code(exc: BaseException) -> str:
    declared = getattr(exc, "code", None)
    if isinstance(declared, str) and declared:
        return declared
    return re.sub(r"(?<!^)(?=[A-Z])", "_", type(exc).__name__).lower()


def _parse_uuid(value: str) -> uuid.UUID:
    """Parse one identifier argument; a malformed id is an input error."""
    if not isinstance(value, str) or not _UUID_RE.fullmatch(value.strip()):
        raise ToolInputError("identifier must be a UUID")
    return uuid.UUID(value.strip())


def _project_dict(project: Project) -> dict[str, Any]:
    return {
        "id": str(project.id),
        "slug": project.slug,
        "display_name": project.display_name,
        "description": project.description,
    }


def _repository_dict(repository: Repository) -> dict[str, Any]:
    return {
        "id": str(repository.id),
        "project_id": str(repository.project_id),
        "name": repository.name,
        "canonical_key": repository.canonical_key,
        "description": repository.description,
        "local_path": repository.local_path,
    }


def create_app(settings: Settings) -> FastMCP:
    application = Application(settings)

    @asynccontextmanager
    async def lifespan(server: FastMCP) -> AsyncIterator[dict[str, Any]]:
        await application.startup()
        try:
            yield {"application": application}
        finally:
            await application.shutdown()

    mcp = FastMCP(
        name="Code Memory",
        instructions="Code indexing, semantic retrieval and persistent AI agent memory.",
        lifespan=lifespan,
    )

    @mcp.tool()
    async def stack_info() -> dict[str, Any]:
        """Return non-secret configuration and dependency availability for the service."""
        app = application
        info: dict[str, Any] = app.stack_info()
        checker = app.health_checker()
        info["dependencies"] = checker.liveness()
        if app.started:
            report = await checker.readiness()
            info["dependencies"] = {
                name: entry["status"]
                for name, entry in report["dependencies"].items()  # type: ignore[union-attr]
            }
        else:
            info["dependencies"] = {"status": "not-started"}
        return info

    @mcp.tool()
    async def embedding_diagnostic() -> dict[str, Any]:
        """Verify embedding functionality with a small test string.

        Returns model name, dimensions and token usage only; never returns vectors.
        """
        provider = application.embeddings
        if provider is None or not application.started:
            return {"status": "error", "message": "Application not started"}

        started = time.monotonic()
        try:
            result = await provider.embed([DIAGNOSTIC_TEXT])
        except EmbeddingError as exc:
            # EmbeddingError messages are sanitized at the provider boundary.
            logger.error("Embedding diagnostic failed: %s", exc)
            return {"status": "error", "error_type": type(exc).__name__, "message": str(exc)}
        except Exception as exc:  # noqa: BLE001 - never leak credentials or payloads
            logger.error("Embedding diagnostic failed: %s", type(exc).__name__)
            return {
                "status": "error",
                "error_type": type(exc).__name__,
                "message": "Embedding request failed unexpectedly; see service logs",
            }

        return {
            "status": "ok",
            "model": result.model,
            "dimensions": result.dimensions,
            "token_usage": result.token_usage,
            "vectors_requested": 1,
            "vectors_received": len(result.vectors),
            "latency_ms": round((time.monotonic() - started) * 1000, 2),
        }

    def _require_engine() -> AsyncEngine:
        """Gate every database operation on the verified schema before any SQL."""
        application.require_schema()
        postgres = application.postgres
        if postgres is None or not application.started:
            raise ApplicationNotReadyError()
        return postgres.engine

    def _vector_clients() -> tuple[AsyncQdrantClient, EmbeddingProvider]:
        qdrant = application.qdrant
        embeddings = application.embeddings
        if qdrant is None or embeddings is None or not application.started:
            raise ApplicationNotReadyError()
        return qdrant.client, embeddings

    @mcp.tool()
    async def project_create(
        slug: str,
        display_name: str,
        description: str | None = None,
    ) -> dict[str, Any]:
        """Create a project. Its project_id scopes every later operation."""
        try:
            engine = _require_engine()
            project = await ProjectRegistryService(engine).create_project(
                slug=slug,
                display_name=display_name,
                description=description,
            )
            return {"status": "ok", "project": _project_dict(project)}
        except Exception as exc:  # noqa: BLE001 - structured, secret-free response
            return _error(exc)

    @mcp.tool()
    async def project_list() -> dict[str, Any]:
        """List projects with their slugs and identifiers."""
        try:
            engine = _require_engine()
            projects = await ProjectRegistryService(engine).list_projects()
            return {"status": "ok", "projects": [_project_dict(item) for item in projects]}
        except Exception as exc:  # noqa: BLE001 - structured, secret-free response
            return _error(exc)

    @mcp.tool()
    async def project_get(project_id: str) -> dict[str, Any]:
        """Return one project inside its own identifier."""
        try:
            engine = _require_engine()
            project = await ProjectRegistryService(engine).get_project(_parse_uuid(project_id))
            return {"status": "ok", "project": _project_dict(project)}
        except Exception as exc:  # noqa: BLE001 - structured, secret-free response
            return _error(exc)

    @mcp.tool()
    async def repository_register(
        project_id: str,
        remote_url: str,
        name: str | None = None,
        description: str | None = None,
        local_path: str | None = None,
    ) -> dict[str, Any]:
        """Register a repository in a project, optionally pointing at a local checkout.

        ``local_path`` must be absolute and inside the service workspace root, which
        is the path as seen by the service (``/repos`` when the stack runs in Docker).
        Re-registering the same remote URL in the same project is idempotent.
        """
        try:
            engine = _require_engine()
            repository = await RepositoryRegistryService(
                engine, workspace_root=application.settings.workspace_root
            ).register_repository(
                _parse_uuid(project_id),
                remote_url,
                name=name,
                description=description,
                local_path=local_path,
            )
            return {"status": "ok", "repository": _repository_dict(repository)}
        except Exception as exc:  # noqa: BLE001 - structured, secret-free response
            return _error(exc)

    @mcp.tool()
    async def repository_list(project_id: str) -> dict[str, Any]:
        """List the repositories registered in one project."""
        try:
            engine = _require_engine()
            repositories = await RepositoryRegistryService(engine).list_repositories(
                _parse_uuid(project_id)
            )
            return {"status": "ok", "repositories": [_repository_dict(r) for r in repositories]}
        except Exception as exc:  # noqa: BLE001 - structured, secret-free response
            return _error(exc)

    @mcp.tool()
    async def repository_get(project_id: str, repository_id: str) -> dict[str, Any]:
        """Return one repository inside its project."""
        try:
            engine = _require_engine()
            repository = await RepositoryRegistryService(engine).get_repository(
                _parse_uuid(project_id), _parse_uuid(repository_id)
            )
            return {"status": "ok", "repository": _repository_dict(repository)}
        except Exception as exc:  # noqa: BLE001 - structured, secret-free response
            return _error(exc)

    @mcp.tool()
    async def repository_index(
        project_id: str,
        repository_id: str,
        branch: str | None = None,
    ) -> dict[str, Any]:
        """Index one repository checkout into PostgreSQL and the shared vector index.

        Records the checkout's current HEAD; ``branch`` must be the branch the
        checkout is on, otherwise the run fails with ``branch_mismatch_error``
        before anything is created. A detached HEAD is rejected: indexing
        always records a named branch. Chunks are
        committed before their vectors, so a sync failure leaves the run ``failed``
        with the committed rows intact for reconciliation. Skipped files, sync
        failures and any truncation are reported, never silent.
        """
        try:
            engine = _require_engine()
            client, embeddings = _vector_clients()
            settings = application.settings
            indexer = RepositoryIndexer(
                engine,
                sync=QdrantSyncService(client, embeddings),
                collection=settings.qdrant_code_collection,
                workspace_root=settings.workspace_root,
                chunk_lines=DEFAULT_CHUNK_LINES,
                max_file_bytes=DEFAULT_MAX_FILE_BYTES,
                batch_size=settings.indexing_batch_size,
            )
            result: IndexResult = await indexer.index(
                _parse_uuid(project_id),
                _parse_uuid(repository_id),
                branch=branch,
            )
            return {"status": "ok", "index": result.as_dict()}
        except Exception as exc:  # noqa: BLE001 - structured, secret-free response
            return _error(exc)

    @mcp.tool()
    async def code_search(
        project_id: str,
        query: str,
        repository_id: str | None = None,
        branch: str | None = None,
        limit: int = DEFAULT_SEARCH_LIMIT,
    ) -> dict[str, Any]:
        """Semantic search over indexed code, scoped to one project.

        Results are ranked by Qdrant and resolved through PostgreSQL, so a hit always
        carries its authoritative file path, line range, branch, commit and snippet.
        Optional ``repository_id`` and ``branch`` narrow the scope; PostgreSQL
        rechecks the scope and drops anything outside it. ``limit`` is validated by
        the search service and rejected as ``invalid_search_limit_error`` when out of
        range rather than silently clamped.
        """
        try:
            engine = _require_engine()
            client, embeddings = _vector_clients()
            service = SemanticSearchService(
                engine,
                client=client,
                embeddings=embeddings,
                collection=application.settings.qdrant_code_collection,
            )
            outcome = await service.search(
                _parse_uuid(project_id),
                query,
                repository_id=_parse_uuid(repository_id) if repository_id else None,
                branch=branch,
                limit=limit,
            )
            return {"status": "ok", "search": outcome.as_dict()}
        except Exception as exc:  # noqa: BLE001 - structured, secret-free response
            return _error(exc)

    @mcp.custom_route("/health/live", methods=["GET"])
    async def health_live(request: Request) -> Response:
        return JSONResponse(application.health_checker().liveness())

    @mcp.custom_route("/health/ready", methods=["GET"])
    async def health_ready(request: Request) -> Response:
        if not application.started:
            return JSONResponse(
                {"status": "unavailable", "detail": "application is starting or stopped"},
                status_code=503,
            )
        report = await application.health_checker().readiness()
        status_code = 200 if report["status"] == "ok" else 503
        return JSONResponse(report, status_code=status_code)

    return mcp
