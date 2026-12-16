import logging
import time
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from typing import Any

from fastmcp import FastMCP
from starlette.requests import Request
from starlette.responses import JSONResponse, Response

from code_memory.application import Application
from code_memory.config import Settings
from code_memory.embeddings import EmbeddingError

logger = logging.getLogger(__name__)

DIAGNOSTIC_TEXT = "code memory embedding diagnostic"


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
