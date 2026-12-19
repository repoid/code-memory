"""Deterministic file discovery for repository indexing.

Discovery is a pure read-only walk of one checkout: no git invocation, no
project knowledge, and no parsing beyond a binary probe. Traversal order is
fully deterministic (directories and files sorted by name), exclusions are
name-based, and every excluded file is reported with a reason so an indexed
repository never silently loses input.
"""

import os
from dataclasses import dataclass
from pathlib import Path

LANGUAGE_BY_EXTENSION: dict[str, str] = {
    ".rs": "rust",
    ".py": "python",
    ".java": "java",
    ".js": "javascript",
    ".jsx": "javascript",
    ".ts": "typescript",
    ".tsx": "typescript",
    ".json": "json",
    ".yaml": "yaml",
    ".yml": "yaml",
    ".toml": "toml",
    ".md": "markdown",
    ".sql": "sql",
    ".sh": "shell",
}

EXCLUDED_DIRECTORY_NAMES = frozenset(
    {
        ".git",
        ".hg",
        ".svn",
        ".venv",
        "venv",
        "env",
        "node_modules",
        "vendor",
        "target",
        "build",
        "dist",
        "out",
        "bin",
        "obj",
        "coverage",
        ".next",
        ".nuxt",
        ".tox",
        ".mypy_cache",
        ".ruff_cache",
        ".pytest_cache",
        ".idea",
        ".gradle",
        "site-packages",
        "__pycache__",
    }
)

EXCLUDED_DIRECTORY_SUFFIXES = (".egg-info", ".xcodeproj", ".app")

DEFAULT_MAX_FILE_BYTES = 1_048_576
DEFAULT_MAX_FILES = 2000
BINARY_PROBE_BYTES = 8192
BINARY_CONTROL_RATIO = 0.3

_TEXT_CONTROL_BYTES = frozenset({9, 10, 13, 27})

REASON_EXCLUDED_DIRECTORY = "excluded_directory"
REASON_UNSUPPORTED_EXTENSION = "unsupported_extension"
REASON_TOO_LARGE = "too_large"
REASON_BINARY = "binary"
REASON_EMPTY = "empty"
REASON_NOT_A_FILE = "not_a_file"
REASON_SYMLINK = "symlink"
REASON_OUTSIDE_ROOT = "outside_root"


@dataclass(frozen=True, slots=True)
class DiscoveredFile:
    """One indexable file, identified by its POSIX path relative to the root."""

    path: str
    language: str
    size_bytes: int


@dataclass(frozen=True, slots=True)
class SkippedFile:
    """One file that discovery considered and did not index."""

    path: str
    reason: str


@dataclass(frozen=True, slots=True)
class DiscoveryResult:
    """Deterministic discovery outcome over one directory.

    ``truncated`` is True when ``max_files`` stopped the walk, so an incomplete
    index is distinguishable from an empty repository.
    """

    root: str
    files: tuple[DiscoveredFile, ...]
    skipped: tuple[SkippedFile, ...]
    truncated: bool


def discover_files(
    root: Path,
    *,
    max_file_bytes: int = DEFAULT_MAX_FILE_BYTES,
    max_files: int = DEFAULT_MAX_FILES,
) -> DiscoveryResult:
    """Walk ``root``, splitting it into indexable files and accounted skips.

    Excluded directories are pruned, so their contents are never visited and are
    not individually reported. Every other file is either returned or carries a
    reason; returned files are sorted by relative POSIX path. Symlinked files are
    rejected rather than followed, and every accepted file is verified to resolve
    inside the resolved ``root`` before it is read, so a checkout can never leak
    into a sibling directory through a link or a mid-walk replacement.
    """
    files: list[DiscoveredFile] = []
    skipped: list[SkippedFile] = []
    truncated = False

    for directory, dirnames, filenames in os.walk(root, followlinks=False):
        dirnames.sort()
        dirnames[:] = [name for name in dirnames if not _is_excluded_directory(name)]
        if len(files) >= max_files:
            truncated = True
            del dirnames[:]
            continue
        for name in sorted(filenames):
            if len(files) >= max_files:
                truncated = True
                break
            path = Path(directory) / name
            relative = _relative(root, path)
            if path.is_symlink():
                skipped.append(SkippedFile(relative, REASON_SYMLINK))
                continue
            if not path.is_file():
                skipped.append(SkippedFile(relative, REASON_NOT_A_FILE))
                continue
            if not is_within_root(root, path):
                skipped.append(SkippedFile(relative, REASON_OUTSIDE_ROOT))
                continue
            language = LANGUAGE_BY_EXTENSION.get(path.suffix.lower())
            if language is None:
                skipped.append(SkippedFile(relative, REASON_UNSUPPORTED_EXTENSION))
                continue
            size_bytes = path.stat().st_size
            if size_bytes > max_file_bytes:
                skipped.append(SkippedFile(relative, REASON_TOO_LARGE))
                continue
            if size_bytes == 0:
                skipped.append(SkippedFile(relative, REASON_EMPTY))
                continue
            if _is_binary(path):
                skipped.append(SkippedFile(relative, REASON_BINARY))
                continue
            files.append(DiscoveredFile(relative, language, size_bytes))

    files.sort(key=lambda item: item.path)
    skipped.sort(key=lambda item: item.path)
    return DiscoveryResult(
        root=str(root),
        files=tuple(files),
        skipped=tuple(skipped),
        truncated=truncated,
    )


def read_text(path: Path) -> str | None:
    """Read one discovered file as UTF-8 text, or None when it is not decodable."""
    try:
        return path.read_text(encoding="utf-8")
    except OSError, UnicodeDecodeError:
        return None


def _is_excluded_directory(name: str) -> bool:
    if name in EXCLUDED_DIRECTORY_NAMES:
        return True
    return name.endswith(EXCLUDED_DIRECTORY_SUFFIXES)


def _relative(root: Path, path: Path) -> str:
    return path.relative_to(root).as_posix()


def is_within_root(root: Path, path: Path) -> bool:
    """Return whether ``path`` resolves inside the resolved ``root``.

    Resolving both ends defends against a link or a mid-walk replacement that
    would otherwise carry a read outside the checkout. An unreadable path counts
    as outside, so the worst case is a reported skip, never a leak.
    """
    try:
        resolved_root = root.resolve()
        resolved = path.resolve()
    except OSError:
        return False
    return resolved.is_relative_to(resolved_root)


def _is_binary(path: Path) -> bool:
    with path.open("rb") as handle:
        probe = handle.read(BINARY_PROBE_BYTES)
    if b"\x00" in probe:
        return True
    return _control_ratio(probe) > BINARY_CONTROL_RATIO


def _control_ratio(probe: bytes) -> float:
    if not probe:
        return 0.0
    controls = sum(1 for byte in probe if byte < 32 and byte not in _TEXT_CONTROL_BYTES)
    return controls / len(probe)
