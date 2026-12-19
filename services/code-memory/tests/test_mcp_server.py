import uuid
from contextlib import ExitStack
from types import SimpleNamespace
from typing import Any, cast
from unittest.mock import AsyncMock, patch

from fastmcp import Client

import code_memory.mcp_server as mcp_module
from code_memory.application import Application
from code_memory.config import Settings
from code_memory.database import PostgresDatabase, QdrantDatabase, SchemaGate
from code_memory.db_models.registry import Project, Repository
from code_memory.embeddings import UnslothEmbeddingProvider
from code_memory.indexing.chunker import DEFAULT_CHUNK_LINES
from code_memory.indexing.discovery import DEFAULT_MAX_FILE_BYTES
from code_memory.indexing.errors import (
    ActiveRunExistsError,
    LocalPathUnavailableError,
)
from code_memory.mcp_server import create_app
from code_memory.registry.errors import (
    InvalidCanonicalKeyError,
    InvalidLocalPathError,
    InvalidRegistryInputError,
    ProjectNotFoundError,
    ProjectSlugConflictError,
    RepositoryIdentityConflict,
    RepositoryNotFoundError,
)
from code_memory.retrieval.errors import (
    InvalidSearchLimitError,
    InvalidSearchQueryError,
    SearchScopeError,
)
from code_memory.retrieval.search import DEFAULT_SEARCH_LIMIT, MAX_SEARCH_LIMIT

TEST_ENV = {
    "DATABASE_URL": "postgresql+asyncpg://u:secret@host/db",
    "REDIS_URL": "redis://host:6379/0",
    "QDRANT_URL": "http://qdrant:6333",
    "EMBEDDING_BASE_URL": "http://unsloth:8000/v1",
    "EMBEDDING_API_KEY": "super-secret-key",
}

_PROJECT_ID = uuid.UUID("11111111-1111-7111-8111-111111111111")
_OTHER_PROJECT_ID = uuid.UUID("33333333-3333-7333-8333-333333333333")
_REPOSITORY_ID = uuid.UUID("22222222-2222-7222-8222-222222222222")


def _settings() -> Settings:
    with patch.dict("os.environ", TEST_ENV, clear=False):
        return Settings()


class _FakeClient:
    async def check(self) -> dict[str, bool]:
        return {"ok": True}

    async def close(self) -> None:
        return None


def _patched_dependencies(embeddings: object = None) -> ExitStack:
    import code_memory.application as app_module

    stack = ExitStack()
    stack.enter_context(patch.object(app_module, "PostgresDatabase", return_value=_FakeClient()))
    stack.enter_context(patch.object(app_module, "RedisDatabase", return_value=_FakeClient()))
    stack.enter_context(patch.object(app_module, "QdrantDatabase", return_value=_FakeClient()))
    stack.enter_context(
        patch.object(
            app_module,
            "UnslothEmbeddingProvider",
            return_value=embeddings or _FakeClient(),
        )
    )
    return stack


async def test_stack_info_tool() -> None:
    mcp = create_app(_settings())
    with _patched_dependencies():
        async with Client(mcp) as client:
            result = await client.call_tool("stack_info", {})

    data = result.data if hasattr(result, "data") else result.structured_content
    rendered = str(data)
    assert "super-secret-key" not in rendered
    assert "secret@" not in rendered
    assert data["service"] == "Code Memory"
    assert data["embedding_model"] == "unsloth/Qwen3-Embedding-0.6B"
    assert data["embedding_dimensions"] == 1024
    assert set(data["qdrant_collections"]) == {"code", "memory", "docs"}


async def test_embedding_diagnostic_tool() -> None:
    provider = AsyncMock()
    provider.embed.return_value = SimpleNamespace(
        vectors=[[0.1] * 1024],
        model="unsloth/Qwen3-Embedding-0.6B",
        dimensions=1024,
        token_usage=7,
    )
    mcp = create_app(_settings())
    with _patched_dependencies(embeddings=provider):
        async with Client(mcp) as client:
            result = await client.call_tool("embedding_diagnostic", {})

    data = result.data if hasattr(result, "data") else result.structured_content
    assert data["status"] == "ok"
    assert data["dimensions"] == 1024
    assert data["token_usage"] == 7
    rendered = str(data)
    assert "0.1" not in rendered  # no raw vectors


async def test_embedding_diagnostic_sanitized_error() -> None:
    from code_memory.embeddings import EmbeddingError

    provider = AsyncMock()
    provider.embed.side_effect = EmbeddingError("embedding request timed out")
    mcp = create_app(_settings())
    with _patched_dependencies(embeddings=provider):
        async with Client(mcp) as client:
            result = await client.call_tool("embedding_diagnostic", {})

    data = result.data if hasattr(result, "data") else result.structured_content
    assert data["status"] == "error"
    assert data["error_type"] == "EmbeddingError"
    assert data["message"] == "embedding request timed out"


async def test_embedding_diagnostic_unexpected_error_is_generic() -> None:
    provider = AsyncMock()
    provider.embed.side_effect = ValueError("internal state leaked-secret-value")
    mcp = create_app(_settings())
    with _patched_dependencies(embeddings=provider):
        async with Client(mcp) as client:
            result = await client.call_tool("embedding_diagnostic", {})

    data = result.data if hasattr(result, "data") else result.structured_content
    assert data["status"] == "error"
    assert data["error_type"] == "ValueError"
    assert "leaked-secret-value" not in str(data)
    assert "internal state" not in str(data)


async def test_health_routes() -> None:
    from starlette.testclient import TestClient

    mcp = create_app(_settings())
    with _patched_dependencies(), TestClient(mcp.http_app()) as http:
        live = http.get("/health/live")
        assert live.status_code == 200
        assert live.json()["status"] == "ok"

        ready = http.get("/health/ready")
        # The patched Postgres double exposes no engine, so the startup schema gate
        # is never evaluated; readiness fails closed rather than reporting ok.
        assert ready.status_code == 503
        body = ready.json()
        assert body["status"] == "degraded"
        assert body["schema"]["status"] == "not_evaluated"
        assert set(body["dependencies"]) == {
            "postgres",
            "redis",
            "qdrant",
            "embeddings",
        }


class _OpenSchemaGate(SchemaGate):
    """Pre-proven-compatible gate so tool tests reach the services, not the guard."""

    def require_compatible(self) -> Any:
        return cast(Any, SimpleNamespace(compatible=True))


def _started_application(settings: Settings | None = None) -> Application:
    application = Application(settings or _settings())
    application._started = True
    application.postgres = cast(PostgresDatabase, SimpleNamespace(engine=object()))
    application.qdrant = cast(QdrantDatabase, SimpleNamespace(client=object()))
    application.embeddings = cast(UnslothEmbeddingProvider, SimpleNamespace())
    application.schema = _OpenSchemaGate()
    # Skip real dependency verification: the fakes above are already "started".
    cast(Any, application).startup = AsyncMock()
    cast(Any, application).shutdown = AsyncMock()
    return application


def _patch_app(application: Application) -> ExitStack:
    stack = ExitStack()
    stack.enter_context(patch.object(mcp_module, "Application", lambda settings: application))
    return stack


async def _call(client: Client, tool: str, arguments: dict[str, Any]) -> dict[str, Any]:
    result = await client.call_tool(tool, arguments)
    data = result.data if hasattr(result, "data") else result.structured_content
    return cast(dict[str, Any], data)


def _project_entity(slug: str = "demo-project") -> Project:
    return Project(
        id=_PROJECT_ID,
        slug=slug,
        display_name="Demo Project",
        description=None,
    )


def _repository_entity(project_id: uuid.UUID) -> Repository:
    return Repository(
        id=_REPOSITORY_ID,
        project_id=project_id,
        canonical_key="github.com/example/demo",
        remote_url="https://github.com/example/demo.git",
        name="demo",
        description=None,
        local_path="/repos/demo",
    )


class _FakeProjectRegistry:
    def __init__(self, engine: object) -> None:
        self.engine = engine
        self.create_calls: list[dict[str, Any]] = []

    async def create_project(
        self, *, slug: str, display_name: str, description: str | None = None
    ) -> Project:
        self.create_calls.append(
            {"slug": slug, "display_name": display_name, "description": description}
        )
        return _project_entity(slug)

    async def list_projects(self) -> list[Project]:
        return [_project_entity()]

    async def get_project(self, project_id: uuid.UUID) -> Project:
        return _project_entity()


class _FakeRepositoryRegistry:
    def __init__(self, engine: object, *, workspace_root: str = "/repos") -> None:
        self.engine = engine
        self.workspace_root = workspace_root
        self.register_calls: list[dict[str, Any]] = []

    async def register_repository(
        self,
        project_id: uuid.UUID,
        remote_url: str | None,
        *,
        name: str | None = None,
        description: str | None = None,
        local_path: str | None = None,
    ) -> Repository:
        self.register_calls.append(
            {
                "project_id": project_id,
                "remote_url": remote_url,
                "name": name,
                "description": description,
                "local_path": local_path,
            }
        )
        return _repository_entity(project_id)

    async def list_repositories(self, project_id: uuid.UUID) -> list[Repository]:
        return [_repository_entity(project_id)]

    async def get_repository(self, project_id: uuid.UUID, repository_id: uuid.UUID) -> Repository:
        if project_id != _PROJECT_ID or repository_id != _REPOSITORY_ID:
            raise RepositoryNotFoundError(repository_id)
        return _repository_entity(project_id)


async def test_demo_tools_are_registered() -> None:
    mcp = create_app(_settings())
    with _patched_dependencies():
        async with Client(mcp) as client:
            tools = {tool.name for tool in await client.list_tools()}

    assert {
        "project_create",
        "project_list",
        "project_get",
        "repository_register",
        "repository_list",
        "repository_get",
        "repository_index",
        "code_search",
    } <= tools


async def test_project_tools_round_trip() -> None:
    settings = _settings()
    application = _started_application(settings)
    registry = _FakeProjectRegistry(object())
    stack = _patch_app(application)
    stack.enter_context(patch.object(mcp_module, "ProjectRegistryService", lambda engine: registry))
    mcp = create_app(settings)
    with stack:
        async with Client(mcp) as client:
            created = await _call(
                client,
                "project_create",
                {"slug": "demo-project", "display_name": "Demo Project"},
            )
            assert created["status"] == "ok"
            assert created["project"]["id"] == str(_PROJECT_ID)
            assert created["project"]["slug"] == "demo-project"
            assert registry.create_calls == [
                {"slug": "demo-project", "display_name": "Demo Project", "description": None}
            ]

            listed = await _call(client, "project_list", {})
            assert listed["status"] == "ok"
            assert len(listed["projects"]) == 1
            assert listed["projects"][0]["id"] == str(_PROJECT_ID)

            fetched = await _call(client, "project_get", {"project_id": str(_PROJECT_ID)})
            assert fetched["status"] == "ok"
            assert fetched["project"]["slug"] == "demo-project"

            rendered = str([created, listed, fetched])
            assert "secret@" not in rendered
            assert "u:secret" not in rendered
            assert "super-secret-key" not in rendered


async def test_repository_tools_flow_and_ownership() -> None:
    settings = _settings()
    application = _started_application(settings)
    registry = _FakeRepositoryRegistry(object())
    seen_workspace_roots: list[str] = []

    def _factory(engine: object, *, workspace_root: str = "/repos") -> _FakeRepositoryRegistry:
        seen_workspace_roots.append(workspace_root)
        return registry

    stack = _patch_app(application)
    stack.enter_context(patch.object(mcp_module, "RepositoryRegistryService", _factory))
    mcp = create_app(settings)
    with stack:
        async with Client(mcp) as client:
            registered = await _call(
                client,
                "repository_register",
                {
                    "project_id": str(_PROJECT_ID),
                    "remote_url": "https://github.com/example/demo.git",
                    "local_path": "/repos/demo",
                },
            )
            assert registered["status"] == "ok"
            assert registered["repository"]["project_id"] == str(_PROJECT_ID)
            assert registered["repository"]["id"] == str(_REPOSITORY_ID)
            assert registered["repository"]["local_path"] == "/repos/demo"
            assert registry.register_calls[0]["project_id"] == _PROJECT_ID
            assert seen_workspace_roots == [settings.workspace_root]

            listed = await _call(client, "repository_list", {"project_id": str(_PROJECT_ID)})
            assert listed["status"] == "ok"
            assert [item["id"] for item in listed["repositories"]] == [str(_REPOSITORY_ID)]

            fetched = await _call(
                client,
                "repository_get",
                {"project_id": str(_PROJECT_ID), "repository_id": str(_REPOSITORY_ID)},
            )
            assert fetched["status"] == "ok"
            assert fetched["repository"]["canonical_key"] == "github.com/example/demo"

            cross_project = await _call(
                client,
                "repository_get",
                {"project_id": str(_OTHER_PROJECT_ID), "repository_id": str(_REPOSITORY_ID)},
            )
            assert cross_project["status"] == "error"
            assert cross_project["error_code"] == "repository_not_found_error"
            assert str(_OTHER_PROJECT_ID) not in str(cross_project)


async def test_malformed_identifiers_are_input_errors() -> None:
    settings = _settings()
    application = _started_application(settings)
    stack = _patch_app(application)
    stack.enter_context(patch.object(mcp_module, "ProjectRegistryService", _FakeProjectRegistry))
    stack.enter_context(
        patch.object(mcp_module, "RepositoryRegistryService", _FakeRepositoryRegistry)
    )
    mcp = create_app(settings)
    with stack:
        async with Client(mcp) as client:
            bad = await _call(client, "project_get", {"project_id": "not-a-uuid"})
            assert bad["status"] == "error"
            assert bad["error_code"] == "tool_input_error"

            empty = await _call(client, "repository_list", {"project_id": ""})
            assert empty["status"] == "error"
            assert empty["error_code"] == "tool_input_error"

            index_bad = await _call(
                client,
                "repository_index",
                {"project_id": str(_PROJECT_ID), "repository_id": "nope"},
            )
            assert index_bad["status"] == "error"
            assert index_bad["error_code"] == "tool_input_error"


async def test_schema_gate_rejects_database_tools_before_sql() -> None:
    settings = _settings()
    application = _started_application(settings)
    application.schema = SchemaGate()  # never evaluated: fail closed for every DB tool

    stack = _patch_app(application)
    stack.enter_context(patch.object(mcp_module, "ProjectRegistryService", _FakeProjectRegistry))
    stack.enter_context(
        patch.object(mcp_module, "RepositoryRegistryService", _FakeRepositoryRegistry)
    )
    mcp = create_app(settings)
    with stack:
        async with Client(mcp) as client:
            calls = [
                ("project_create", {"slug": "demo", "display_name": "Demo"}),
                ("project_list", {}),
                ("project_get", {"project_id": str(_PROJECT_ID)}),
                (
                    "repository_register",
                    {"project_id": str(_PROJECT_ID), "remote_url": "https://x/y.git"},
                ),
                ("repository_list", {"project_id": str(_PROJECT_ID)}),
                (
                    "repository_get",
                    {"project_id": str(_PROJECT_ID), "repository_id": str(_REPOSITORY_ID)},
                ),
                (
                    "repository_index",
                    {"project_id": str(_PROJECT_ID), "repository_id": str(_REPOSITORY_ID)},
                ),
                ("code_search", {"project_id": str(_PROJECT_ID), "query": "auth"}),
            ]
            for tool, arguments in calls:
                data = await _call(client, tool, arguments)
                assert data["status"] == "error", tool
                assert "schema_incompatible" in str(data["message"]), tool
                assert "not_evaluated" in str(data["message"]), tool
                rendered = str(data)
                assert "secret@" not in rendered
                assert "u:secret" not in rendered


async def test_unexpected_errors_do_not_leak_credentials() -> None:
    settings = _settings()
    application = _started_application(settings)

    class _BrokenProjectRegistry(_FakeProjectRegistry):
        async def create_project(self, **kwargs: Any) -> Project:
            raise RuntimeError("asyncpg refused connection postgresql+asyncpg://u:secret@host/db")

    stack = _patch_app(application)
    stack.enter_context(patch.object(mcp_module, "ProjectRegistryService", _BrokenProjectRegistry))
    mcp = create_app(settings)
    with stack:
        async with Client(mcp) as client:
            data = await _call(
                client,
                "project_create",
                {"slug": "demo", "display_name": "Demo"},
            )

    assert data["status"] == "error"
    assert data["error_code"] == "runtime_error"
    assert data["message"] == "operation failed unexpectedly; see service logs"
    rendered = str(data)
    assert "secret" not in rendered
    assert "postgresql" not in rendered
    assert "asyncpg" not in rendered


async def test_repository_index_tool_wires_configured_services() -> None:
    settings = _settings()
    application = _started_application(settings)
    captured: dict[str, Any] = {}

    class _FakeIndexer:
        def __init__(
            self,
            engine: object,
            *,
            sync: object,
            collection: str,
            workspace_root: str,
            chunk_lines: int,
            max_file_bytes: int,
            batch_size: int,
        ) -> None:
            captured["init"] = {
                "sync": sync,
                "collection": collection,
                "workspace_root": workspace_root,
                "chunk_lines": chunk_lines,
                "max_file_bytes": max_file_bytes,
                "batch_size": batch_size,
            }

        async def index(
            self, project_id: uuid.UUID, repository_id: uuid.UUID, *, branch: str | None = None
        ) -> Any:
            captured["index"] = {
                "project_id": project_id,
                "repository_id": repository_id,
                "branch": branch,
            }
            return SimpleNamespace(
                as_dict=lambda: {
                    "project_id": str(project_id),
                    "repository_id": str(repository_id),
                    "branch": branch or "HEAD",
                    "status": "completed",
                }
            )

    stack = _patch_app(application)
    stack.enter_context(patch.object(mcp_module, "RepositoryIndexer", _FakeIndexer))
    stack.enter_context(
        patch.object(mcp_module, "QdrantSyncService", lambda client, embeddings: object())
    )
    mcp = create_app(settings)
    with stack:
        async with Client(mcp) as client:
            data = await _call(
                client,
                "repository_index",
                {"project_id": str(_PROJECT_ID), "repository_id": str(_REPOSITORY_ID)},
            )

    assert data["status"] == "ok"
    assert data["index"]["status"] == "completed"
    assert captured["index"] == {
        "project_id": _PROJECT_ID,
        "repository_id": _REPOSITORY_ID,
        "branch": None,
    }
    init = captured["init"]
    assert init["collection"] == settings.qdrant_code_collection
    assert init["workspace_root"] == settings.workspace_root
    assert init["chunk_lines"] == DEFAULT_CHUNK_LINES
    assert init["max_file_bytes"] == DEFAULT_MAX_FILE_BYTES
    assert init["batch_size"] == settings.indexing_batch_size


async def test_code_search_tool_scopes_and_validates() -> None:
    settings = _settings()
    application = _started_application(settings)
    captured: dict[str, Any] = {}

    class _FakeSearchService:
        def __init__(
            self, engine: object, *, client: object, embeddings: object, collection: str
        ) -> None:
            captured["collection"] = collection

        async def search(
            self,
            project_id: uuid.UUID,
            query: str,
            *,
            repository_id: uuid.UUID | None = None,
            branch: str | None = None,
            limit: int = DEFAULT_SEARCH_LIMIT,
        ) -> Any:
            captured["search"] = {
                "project_id": project_id,
                "query": query,
                "repository_id": repository_id,
                "branch": branch,
                "limit": limit,
            }
            if not query.strip():
                raise InvalidSearchQueryError("query must not be empty")
            if limit < 1 or limit > MAX_SEARCH_LIMIT:
                raise InvalidSearchLimitError(f"limit must be between 1 and {MAX_SEARCH_LIMIT}")
            return SimpleNamespace(as_dict=lambda: {"hits": [], "stale_dropped": 0})

    stack = _patch_app(application)
    stack.enter_context(patch.object(mcp_module, "SemanticSearchService", _FakeSearchService))
    mcp = create_app(settings)
    with stack:
        async with Client(mcp) as client:
            scoped = await _call(
                client,
                "code_search",
                {
                    "project_id": str(_PROJECT_ID),
                    "query": "how does authentication work",
                    "repository_id": str(_REPOSITORY_ID),
                    "branch": "main",
                    "limit": 999,
                },
            )
            assert scoped["status"] == "error"
            assert scoped["error_code"] == "invalid_search_limit_error"
            assert captured["collection"] == settings.qdrant_code_collection

            accepted = await _call(
                client,
                "code_search",
                {
                    "project_id": str(_PROJECT_ID),
                    "query": "how does authentication work",
                    "repository_id": str(_REPOSITORY_ID),
                    "branch": "main",
                    "limit": 10,
                },
            )
            assert accepted["status"] == "ok"
            assert captured["search"] == {
                "project_id": _PROJECT_ID,
                "query": "how does authentication work",
                "repository_id": _REPOSITORY_ID,
                "branch": "main",
                "limit": 10,
            }

            empty = await _call(
                client,
                "code_search",
                {"project_id": str(_PROJECT_ID), "query": "   "},
            )
            assert empty["status"] == "error"
            assert empty["error_code"] == "invalid_search_query_error"
            assert "secret" not in str(empty)


LEAK = (
    "postgresql+asyncpg://u:secret@host/db "
    "key=super-secret-key "
    "http://qdrant:6333 "
    "redis://host:6379/0"
)


def _assert_no_credentials(payload: dict[str, Any]) -> None:
    rendered = str(payload)
    for secret in ("u:secret", "secret@", "super-secret-key", "qdrant:6333", "redis://host"):
        assert secret not in rendered


async def test_project_tools_report_structured_validation_errors() -> None:
    settings = _settings()
    application = _started_application(settings)

    class _StrictProjectRegistry(_FakeProjectRegistry):
        async def create_project(
            self, *, slug: str, display_name: str, description: str | None = None
        ) -> Project:
            if slug == "taken":
                raise ProjectSlugConflictError(slug)
            if not slug.islower():
                raise InvalidRegistryInputError(f"slug {slug!r} must be lowercase")
            return _project_entity(slug)

        async def get_project(self, project_id: uuid.UUID) -> Project:
            raise ProjectNotFoundError(project_id)

    stack = _patch_app(application)
    stack.enter_context(
        patch.object(
            mcp_module, "ProjectRegistryService", lambda engine: _StrictProjectRegistry(engine)
        )
    )
    mcp = create_app(settings)
    with stack:
        async with Client(mcp) as client:
            conflict = await _call(
                client, "project_create", {"slug": "taken", "display_name": "Taken"}
            )
            assert conflict["status"] == "error"
            assert conflict["error_code"] == "project_slug_conflict_error"
            assert "taken" in conflict["message"]

            invalid = await _call(
                client, "project_create", {"slug": "Demo", "display_name": "Demo"}
            )
            assert invalid["status"] == "error"
            assert invalid["error_code"] == "invalid_registry_input_error"

            missing = await _call(client, "project_get", {"project_id": str(_OTHER_PROJECT_ID)})
            assert missing["status"] == "error"
            assert missing["error_code"] == "project_not_found_error"
            assert str(_OTHER_PROJECT_ID) in missing["message"]

            for payload in (conflict, invalid, missing):
                _assert_no_credentials(payload)


async def test_repository_register_reports_structured_conflicts() -> None:
    settings = _settings()
    application = _started_application(settings)

    class _StrictRepositoryRegistry(_FakeRepositoryRegistry):
        async def register_repository(
            self,
            project_id: uuid.UUID,
            remote_url: str | None,
            *,
            name: str | None = None,
            description: str | None = None,
            local_path: str | None = None,
        ) -> Repository:
            if project_id not in (_PROJECT_ID, _OTHER_PROJECT_ID):
                raise ProjectNotFoundError(project_id)
            if project_id == _OTHER_PROJECT_ID:
                raise RepositoryIdentityConflict("github.com/example/demo")
            if local_path == "/elsewhere/demo":
                raise InvalidLocalPathError("local_path is outside the workspace root")
            if remote_url == "not a url":
                raise InvalidCanonicalKeyError("remote_url cannot be canonicalized")
            return _repository_entity(project_id)

    stack = _patch_app(application)
    stack.enter_context(
        patch.object(
            mcp_module,
            "RepositoryRegistryService",
            lambda engine, **kw: _StrictRepositoryRegistry(engine),
        )
    )
    mcp = create_app(settings)
    with stack:
        async with Client(mcp) as client:
            conflict = await _call(
                client,
                "repository_register",
                {
                    "project_id": str(_OTHER_PROJECT_ID),
                    "remote_url": "https://github.com/example/demo.git",
                },
            )
            assert conflict["status"] == "error"
            assert conflict["error_code"] == "repository_identity_conflict"
            assert "github.com/example/demo" in conflict["message"]
            # The conflict discloses only the caller-submitted identity.
            assert str(_PROJECT_ID) not in str(conflict)

            outside = await _call(
                client,
                "repository_register",
                {
                    "project_id": str(_PROJECT_ID),
                    "remote_url": "https://github.com/example/demo.git",
                    "local_path": "/elsewhere/demo",
                },
            )
            assert outside["status"] == "error"
            assert outside["error_code"] == "invalid_local_path_error"

            bad_url = await _call(
                client,
                "repository_register",
                {"project_id": str(_PROJECT_ID), "remote_url": "not a url"},
            )
            assert bad_url["status"] == "error"
            assert bad_url["error_code"] == "invalid_canonical_key_error"

            unknown = await _call(
                client,
                "repository_register",
                {
                    "project_id": str(uuid.uuid4()),
                    "remote_url": "https://github.com/example/demo.git",
                },
            )
            assert unknown["status"] == "error"
            assert unknown["error_code"] == "project_not_found_error"

            for payload in (conflict, outside, bad_url, unknown):
                _assert_no_credentials(payload)


class _RaisingIndexer:
    def __init__(self, engine: object, **kwargs: Any) -> None:
        self.engine = engine

    async def index(
        self, project_id: uuid.UUID, repository_id: uuid.UUID, *, branch: str | None = None
    ) -> Any:
        raise LocalPathUnavailableError("local_path is not a directory")


class _ActiveRunIndexer:
    def __init__(self, engine: object, **kwargs: Any) -> None:
        self.engine = engine

    async def index(
        self, project_id: uuid.UUID, repository_id: uuid.UUID, *, branch: str | None = None
    ) -> Any:
        raise ActiveRunExistsError(repository_id, uuid.uuid4())


class _RaisingSearchService:
    def __init__(self, engine: object, **kwargs: Any) -> None:
        self.engine = engine

    async def search(
        self,
        project_id: uuid.UUID,
        query: str,
        *,
        repository_id: uuid.UUID | None = None,
        branch: str | None = None,
        limit: int = DEFAULT_SEARCH_LIMIT,
    ) -> Any:
        raise SearchScopeError("repository belongs to another project")


class _BadLimitSearchService:
    def __init__(self, engine: object, **kwargs: Any) -> None:
        self.engine = engine

    async def search(
        self,
        project_id: uuid.UUID,
        query: str,
        *,
        repository_id: uuid.UUID | None = None,
        branch: str | None = None,
        limit: int = DEFAULT_SEARCH_LIMIT,
    ) -> Any:
        raise InvalidSearchLimitError("limit must be between 1 and 50")


async def _call_with_patched(
    patches: dict[str, object], tool: str, arguments: dict[str, Any]
) -> dict[str, Any]:
    """Call one tool against a started application with module-level doubles."""
    settings = _settings()
    application = _started_application(settings)
    stack = _patch_app(application)
    for name, replacement in patches.items():
        stack.enter_context(patch.object(mcp_module, name, replacement))
    mcp = create_app(settings)
    with stack:
        async with Client(mcp) as client:
            return await _call(client, tool, arguments)


async def test_index_and_search_tools_report_structured_errors() -> None:
    index_arguments = {
        "project_id": str(_PROJECT_ID),
        "repository_id": str(_REPOSITORY_ID),
    }
    sync_double = {"QdrantSyncService": lambda client, embeddings: object()}

    unavailable = await _call_with_patched(
        {"RepositoryIndexer": _RaisingIndexer, **sync_double},
        "repository_index",
        index_arguments,
    )
    assert unavailable["status"] == "error"
    assert unavailable["error_code"] == "local_path_unavailable_error"
    assert "repository local checkout unavailable" in unavailable["message"]
    _assert_no_credentials(unavailable)

    active = await _call_with_patched(
        {"RepositoryIndexer": _ActiveRunIndexer, **sync_double},
        "repository_index",
        index_arguments,
    )
    assert active["status"] == "error"
    assert active["error_code"] == "active_run_exists"
    _assert_no_credentials(active)

    scoped = await _call_with_patched(
        {"SemanticSearchService": _RaisingSearchService},
        "code_search",
        {"project_id": str(_PROJECT_ID), "query": "how does routing work"},
    )
    assert scoped["status"] == "error"
    assert scoped["error_code"] == "search_scope_error"
    _assert_no_credentials(scoped)

    bad_limit = await _call_with_patched(
        {"SemanticSearchService": _BadLimitSearchService},
        "code_search",
        {"project_id": str(_PROJECT_ID), "query": "auth", "limit": 0},
    )
    assert bad_limit["status"] == "error"
    assert bad_limit["error_code"] == "invalid_search_limit_error"
    _assert_no_credentials(bad_limit)


async def test_database_tools_fail_structured_when_not_started() -> None:
    settings = _settings()
    application = Application(settings)
    application._started = False
    application.schema = _OpenSchemaGate()
    cast(Any, application).startup = AsyncMock()
    cast(Any, application).shutdown = AsyncMock()

    stack = _patch_app(application)
    stack.enter_context(patch.object(mcp_module, "ProjectRegistryService", _FakeProjectRegistry))
    stack.enter_context(
        patch.object(mcp_module, "RepositoryRegistryService", _FakeRepositoryRegistry)
    )
    mcp = create_app(settings)
    with stack:
        async with Client(mcp) as client:
            for tool, arguments in (
                ("project_list", {}),
                ("project_get", {"project_id": str(_PROJECT_ID)}),
                (
                    "repository_register",
                    {"project_id": str(_PROJECT_ID), "remote_url": "https://x/y.git"},
                ),
                ("repository_list", {"project_id": str(_PROJECT_ID)}),
                (
                    "repository_get",
                    {"project_id": str(_PROJECT_ID), "repository_id": str(_REPOSITORY_ID)},
                ),
                (
                    "repository_index",
                    {"project_id": str(_PROJECT_ID), "repository_id": str(_REPOSITORY_ID)},
                ),
                ("code_search", {"project_id": str(_PROJECT_ID), "query": "auth"}),
            ):
                data = await _call(client, tool, arguments)
                assert data["status"] == "error", tool
                assert data["error_code"] == "application_not_ready_error", tool
                assert "dependency clients" in data["message"], tool
                _assert_no_credentials(data)


async def test_every_tool_hides_credentials_from_unexpected_failures() -> None:
    settings = _settings()
    application = _started_application(settings)

    class _Leaking:
        def __init__(self, *args: Any, **kwargs: Any) -> None:
            self.args = args

        def __getattr__(self, name: str) -> Any:
            async def _raise(*args: Any, **kwargs: Any) -> Any:
                raise RuntimeError(LEAK)

            return _raise

    stack = _patch_app(application)
    for name in (
        "ProjectRegistryService",
        "RepositoryRegistryService",
        "RepositoryIndexer",
        "SemanticSearchService",
        "QdrantSyncService",
    ):
        stack.enter_context(patch.object(mcp_module, name, _Leaking))
    mcp = create_app(settings)
    with stack:
        async with Client(mcp) as client:
            calls = [
                ("project_create", {"slug": "demo", "display_name": "Demo"}),
                ("project_list", {}),
                ("project_get", {"project_id": str(_PROJECT_ID)}),
                (
                    "repository_register",
                    {"project_id": str(_PROJECT_ID), "remote_url": "https://x/y.git"},
                ),
                ("repository_list", {"project_id": str(_PROJECT_ID)}),
                (
                    "repository_get",
                    {"project_id": str(_PROJECT_ID), "repository_id": str(_REPOSITORY_ID)},
                ),
                (
                    "repository_index",
                    {"project_id": str(_PROJECT_ID), "repository_id": str(_REPOSITORY_ID)},
                ),
                ("code_search", {"project_id": str(_PROJECT_ID), "query": "auth"}),
            ]
            for tool, arguments in calls:
                data = await _call(client, tool, arguments)
                assert data["status"] == "error", tool
                assert data["error_code"] == "runtime_error", tool
                assert data["message"] == "operation failed unexpectedly; see service logs", tool
                _assert_no_credentials(data)


async def test_boundary_errors_keep_their_message() -> None:
    settings = _settings()
    application = _started_application(settings)
    stack = _patch_app(application)
    mcp = create_app(settings)
    with stack:
        async with Client(mcp) as client:
            bad = await _call(client, "project_get", {"project_id": " 1234 "})
            assert bad["status"] == "error"
            assert bad["error_code"] == "tool_input_error"
            assert bad["message"] == "identifier must be a UUID"
            _assert_no_credentials(bad)
