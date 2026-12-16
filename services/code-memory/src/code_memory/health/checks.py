import re
import time
from typing import Any, Protocol

_CREDENTIAL_IN_URL = re.compile(r"://[^/@\s]*:[^/@\s]*@")


def sanitize_message(text: str) -> str:
    return _CREDENTIAL_IN_URL.sub("://***:***@", text)


class Checkable(Protocol):
    async def check(self) -> Any: ...


class HealthChecker:
    """Runs connectivity checks against managed dependency clients."""

    def __init__(
        self,
        postgres: Checkable | None = None,
        redis: Checkable | None = None,
        qdrant: Checkable | None = None,
        embeddings: Checkable | None = None,
    ) -> None:
        self._dependencies: dict[str, Checkable] = {}
        for name, client in (
            ("postgres", postgres),
            ("redis", redis),
            ("qdrant", qdrant),
            ("embeddings", embeddings),
        ):
            if client is not None:
                self._dependencies[name] = client

    def liveness(self) -> dict[str, Any]:
        return {"status": "ok", "service": "code-memory"}

    async def readiness(self) -> dict[str, Any]:
        started = time.monotonic()
        dependencies: dict[str, Any] = {}
        healthy = True

        for name, client in self._dependencies.items():
            entry: dict[str, Any] = {"status": "ok"}
            try:
                result = await client.check()
                if isinstance(result, dict):
                    entry["details"] = result
            except Exception as exc:  # noqa: BLE001 - report, never leak credentials
                entry["status"] = "error"
                entry["error"] = {
                    "type": type(exc).__name__,
                    "message": sanitize_message(str(exc))[:300],
                }
                healthy = False
            dependencies[name] = entry

        return {
            "status": "ok" if healthy else "degraded",
            "dependencies": dependencies,
            "duration_ms": round((time.monotonic() - started) * 1000, 2),
        }
