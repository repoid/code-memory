import posixpath
import re
from typing import NoReturn
from urllib.parse import urlsplit

from code_memory.registry.errors import InvalidCanonicalKeyError, InvalidLocalPathError

LOCAL_KEY_PREFIX = "local:"
MAX_CANONICAL_KEY_LENGTH = 512
MAX_REMOTE_URL_LENGTH = 2048
MAX_LOCAL_PATH_LENGTH = 4096

_ALLOWED_SCHEMES = frozenset({"http", "https", "ssh", "git"})
_SCP_LIKE_RE = re.compile(r"^(?P<user>[^@/:]+)@(?P<host>[^/:]+):(?P<path>.+)$")
_SEGMENT_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
_HOST_RE = re.compile(r"^[a-z0-9][a-z0-9._-]*$")


def _reject(reason: str) -> NoReturn:
    # Error messages describe the failure category only; the raw URL is never
    # echoed because remote URLs may contain credentials (ADR-004).
    raise InvalidCanonicalKeyError(reason)


def _split_host_and_path(url: str) -> tuple[str, str]:
    if "://" in url:
        parts = urlsplit(url)
        if parts.scheme not in _ALLOWED_SCHEMES:
            _reject("remote_url scheme is not supported")
        if parts.password is not None:
            _reject("remote_url must not contain credentials")
        if parts.username is not None and parts.username != "git":
            _reject("remote_url must not contain credentials")
        if parts.query or parts.fragment:
            _reject("remote_url must not contain a query or fragment")
        host = parts.hostname or ""
        if not host:
            _reject("remote_url must include a host")
        return host.lower(), parts.path
    scp_match = _SCP_LIKE_RE.match(url)
    if scp_match is not None:
        return scp_match.group("host").lower(), scp_match.group("path")
    host_part, slash, path = url.partition("/")
    if not slash:
        _reject("remote_url must include a repository path")
    if "@" in host_part or ":" in host_part:
        _reject("remote_url form is not recognized")
    return host_part.lower(), path


def normalize_canonical_key(remote_url: str) -> str:
    """Derive the ADR-004 canonical identity: ``host/org/repo``.

    Accepts https/http/ssh/git URLs, scp-like ``git@host:org/repo`` forms, and
    bare ``host/org/repo`` strings. The result carries no scheme, no
    credentials, no trailing ``.git``, and never begins with the reserved
    ``local:`` prefix used by the unapproved local-only scheme (OQ-9).
    """
    if not isinstance(remote_url, str) or not remote_url.strip():
        _reject("remote_url must be a non-empty string")
    url = remote_url.strip()
    if len(url) > MAX_REMOTE_URL_LENGTH:
        _reject("remote_url exceeds the maximum supported length")
    if any(character.isspace() or ord(character) < 32 for character in url):
        _reject("remote_url must not contain whitespace or control characters")

    host, path = _split_host_and_path(url)
    if not _HOST_RE.match(host):
        _reject("remote_url host is not valid")

    path = path.strip("/")
    if path.lower().endswith(".git"):
        path = path[: -len(".git")]
    segments = path.split("/")
    if len(segments) != 2 or not all(_SEGMENT_RE.match(segment) for segment in segments):
        _reject("remote_url path must be exactly org/repo")
    org, repo = segments

    canonical_key = f"{host}/{org}/{repo}"
    if canonical_key.startswith(LOCAL_KEY_PREFIX):
        _reject("canonical_key must not use the reserved local: prefix")
    if len(canonical_key) > MAX_CANONICAL_KEY_LENGTH:
        _reject("canonical_key exceeds the maximum supported length")
    return canonical_key


def validate_local_path(local_path: str | None, workspace_root: str) -> str | None:
    """Return local_path normalized, or None; reject anything outside the workspace.

    The database stores path text only (data-model.md §2); containment inside
    the configured workspace root is validated here, never in the schema.
    """
    if local_path is None:
        return None
    if not isinstance(local_path, str) or not local_path:
        raise InvalidLocalPathError("local_path must be a non-empty absolute path")
    if not local_path.startswith("/"):
        raise InvalidLocalPathError("local_path must be an absolute path")
    root = workspace_root.rstrip("/") or "/"
    normalized = posixpath.normpath(local_path)
    if normalized != root and not normalized.startswith(root + "/"):
        raise InvalidLocalPathError("local_path must be inside the configured workspace root")
    if len(normalized) > MAX_LOCAL_PATH_LENGTH:
        raise InvalidLocalPathError("local_path exceeds the maximum supported length")
    return normalized
