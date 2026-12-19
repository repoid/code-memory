"""Deterministic line-aware chunking for repository indexing.

Chunking is pure: it never reads git state, never consults the registry, and
never invents symbols. Blocks are consecutive, non-overlapping line windows, so
the stored ``content`` equals the exact source lines and its SHA-256 digest can be
verified against PostgreSQL later (data-model.md §5). Re-indexing the same file at
the same commit reproduces the same chunks, which keeps reconciliation stable.
"""

from dataclasses import dataclass

DEFAULT_CHUNK_LINES = 80
MAX_CHUNKS_PER_FILE = 200

CHUNK_KIND = "file"


@dataclass(frozen=True, slots=True)
class CodeChunkDraft:
    """One candidate chunk, attributed verbatim to its source lines.

    Line numbers are 1-based and inclusive, matching the indexed columns.
    """

    file_path: str
    language: str
    start_line: int
    end_line: int
    content: str


@dataclass(frozen=True, slots=True)
class ChunkingResult:
    """Chunking outcome: the produced drafts plus whether the cap truncated them.

    ``truncated`` is True when ``max_chunks`` stopped the split while non-blank
    lines remained, so a caller can report an incomplete file instead of silently
    losing its tail.
    """

    drafts: list[CodeChunkDraft]
    truncated: bool


def chunk_file(
    content: str,
    *,
    file_path: str,
    language: str,
    chunk_lines: int = DEFAULT_CHUNK_LINES,
    max_chunks: int = MAX_CHUNKS_PER_FILE,
) -> ChunkingResult:
    """Split ``content`` into non-overlapping line windows of at most ``chunk_lines``.

    A window that contains only whitespace produces no chunk, so a file with
    trailing blank lines never yields an empty block. ``max_chunks`` caps the
    result so a pathological file cannot dominate one batch, and the cap is
    reported through ``ChunkingResult.truncated`` rather than dropped silently.
    """
    if chunk_lines < 1:
        raise ValueError("chunk_lines must be positive")
    lines = content.splitlines()
    drafts: list[CodeChunkDraft] = []
    truncated = False
    for start in range(0, len(lines), chunk_lines):
        if len(drafts) >= max_chunks:
            truncated = any(line.strip() for line in lines[start:])
            break
        block = lines[start : start + chunk_lines]
        if not any(line.strip() for line in block):
            continue
        drafts.append(
            CodeChunkDraft(
                file_path=file_path,
                language=language,
                start_line=start + 1,
                end_line=start + len(block),
                content="\n".join(block),
            )
        )
    return ChunkingResult(drafts=drafts, truncated=truncated)


def embed_text(draft: CodeChunkDraft) -> str:
    """Build the embedding text: a location header followed by the exact lines.

    The header gives the embedding model file context without altering the stored
    content, so the persisted ``content`` stays byte-exact for its hash.
    """
    return f"{draft.file_path}:{draft.start_line}-{draft.end_line}\n{draft.content}"
