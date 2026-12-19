"""Content hashing shared by documentation sources and chunks (data-model.md §7-§8)."""

import hashlib
import re

CONTENT_HASH_PATTERN = r"^[0-9a-fA-F]{64}$"
HASH_RE = re.compile(CONTENT_HASH_PATTERN)


def content_hash(content: str) -> str:
    """SHA-256 hex digest of the UTF-8 encoded content."""
    return hashlib.sha256(content.encode("utf-8")).hexdigest()


def is_content_hash(value: object) -> bool:
    return isinstance(value, str) and HASH_RE.fullmatch(value) is not None
