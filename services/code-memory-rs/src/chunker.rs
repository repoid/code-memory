//! Deterministic line-aware chunking for repository indexing.
//!
//! Mirrors `code_memory.indexing.chunker`. Chunking is pure: it never reads git
//! state, never consults the registry, and never invents symbols. Blocks are
//! consecutive, non-overlapping line windows, so the stored `content` equals the
//! exact source lines and its SHA-256 digest can be verified against PostgreSQL
//! later (data-model.md §5). Re-indexing the same file at the same commit
//! reproduces the same chunks, which keeps reconciliation stable.

use crate::apperror::AppError;

/// Mirrors `DEFAULT_CHUNK_LINES` in `indexing/chunker.py`.
pub const DEFAULT_CHUNK_LINES: usize = 80;
/// Mirrors `MAX_CHUNKS_PER_FILE` in `indexing/chunker.py`.
pub const MAX_CHUNKS_PER_FILE: usize = 200;
/// Mirrors `CHUNK_KIND` in `indexing/chunker.py`.
pub const CHUNK_KIND: &str = "file";

/// One candidate chunk, attributed verbatim to its source lines.
///
/// Line numbers are 1-based and inclusive, matching the indexed columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeChunkDraft {
    pub file_path: String,
    pub language: String,
    pub start_line: usize,
    pub end_line: usize,
    pub content: String,
}

/// Chunking outcome: the produced drafts plus whether the cap truncated them.
///
/// `truncated` is true when `max_chunks` stopped the split while non-blank lines
/// remained, so a caller can report an incomplete file instead of silently losing
/// its tail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkingResult {
    pub drafts: Vec<CodeChunkDraft>,
    pub truncated: bool,
}

/// Split `content` into non-overlapping line windows of at most `chunk_lines`.
///
/// A window that contains only whitespace produces no chunk, so a file with
/// trailing blank lines never yields an empty block. `max_chunks` caps the result
/// so a pathological file cannot dominate one batch, and the cap is reported
/// through `ChunkingResult.truncated` rather than dropped silently.
pub fn chunk_file(
    content: &str,
    file_path: &str,
    language: &str,
    chunk_lines: usize,
    max_chunks: usize,
) -> Result<ChunkingResult, AppError> {
    if chunk_lines < 1 {
        return Err(AppError::invalid_chunk_input(
            "chunk_lines must be positive",
        ));
    }
    let lines = splitlines(content);
    let mut drafts: Vec<CodeChunkDraft> = Vec::new();
    let mut truncated = false;
    let mut start = 0usize;
    while start < lines.len() {
        if drafts.len() >= max_chunks {
            truncated = lines[start..].iter().any(|line| !line.trim().is_empty());
            break;
        }
        let end = (start + chunk_lines).min(lines.len());
        let block = &lines[start..end];
        if !block.iter().any(|line| !line.trim().is_empty()) {
            start += chunk_lines;
            continue;
        }
        drafts.push(CodeChunkDraft {
            file_path: file_path.to_string(),
            language: language.to_string(),
            start_line: start + 1,
            end_line: start + block.len(),
            content: block.join("\n"),
        });
        start += chunk_lines;
    }
    Ok(ChunkingResult { drafts, truncated })
}

/// Build the embedding text: a location header followed by the exact lines.
///
/// The header gives the embedding model file context without altering the stored
/// content, so the persisted `content` stays byte-exact for its hash.
pub fn embed_text(draft: &CodeChunkDraft) -> String {
    format!(
        "{}:{}-{}\n{}",
        draft.file_path, draft.start_line, draft.end_line, draft.content
    )
}

/// Python-compatible `str.splitlines`.
///
/// Boundaries: `\n`, `\r`, `\r\n` (consumed as one unit), `\v`, `\f`, `\x1c`,
/// `\x1d`, `\x1e`, `\x85` (NEL), `\u2028` (LS), `\u2029` (PS). A trailing
/// boundary emits no empty segment; an empty string yields no lines.
fn splitlines(content: &str) -> Vec<&str> {
    let bytes = content.as_bytes();
    let mut lines: Vec<&str> = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        let (len, is_boundary) = match b {
            0x0A | 0x0D | 0x0B | 0x0C | 0x1C | 0x1D | 0x1E => (1usize, true),
            // U+0085 NEL (C2 85)
            0xC2 if i + 1 < bytes.len() && bytes[i + 1] == 0x85 => (2usize, true),
            // U+2028 LS / U+2029 PS (E2 80 A8 / E2 80 A9)
            0xE2 if i + 2 < bytes.len()
                && bytes[i + 1] == 0x80
                && matches!(bytes[i + 2], 0xA8 | 0xA9) =>
            {
                (3usize, true)
            }
            _ => (1usize, false),
        };
        if is_boundary {
            // `\r\n` is consumed as a single boundary.
            if b == 0x0D && i + 1 < bytes.len() && bytes[i + 1] == 0x0A {
                lines.push(&content[start..i]);
                start = i + 2;
                i += 2;
                continue;
            }
            lines.push(&content[start..i]);
            start = i + len;
            i += len;
        } else {
            i += 1;
        }
    }
    if start < bytes.len() {
        lines.push(&content[start..]);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitlines_matches_python_boundaries() {
        assert_eq!(splitlines(""), Vec::<&str>::new());
        assert_eq!(splitlines("a"), vec!["a"]);
        assert_eq!(splitlines("a\n"), vec!["a"]);
        assert_eq!(splitlines("\n"), vec![""]);
        assert_eq!(splitlines("a\n\n"), vec!["a", ""]);
        assert_eq!(splitlines("a\r\nb"), vec!["a", "b"]);
        assert_eq!(splitlines("a\r\n"), vec!["a"]);
        assert_eq!(splitlines("a\rb"), vec!["a", "b"]);
        assert_eq!(splitlines("a\x0bb"), vec!["a", "b"]);
        assert_eq!(splitlines("a\x0cb"), vec!["a", "b"]);
        assert_eq!(splitlines("a\x1cb"), vec!["a", "b"]);
        assert_eq!(splitlines("a\x1db"), vec!["a", "b"]);
        assert_eq!(splitlines("a\x1eb"), vec!["a", "b"]);
        assert_eq!(splitlines("a\u{85}b"), vec!["a", "b"]);
        assert_eq!(splitlines("a\u{2028}b"), vec!["a", "b"]);
        assert_eq!(splitlines("a\u{2029}b"), vec!["a", "b"]);
        assert_eq!(splitlines("a\nb\r"), vec!["a", "b"]);
        assert_eq!(splitlines("\r\n"), vec![""]);
        assert_eq!(splitlines("a\r\n\r\nb"), vec!["a", "", "b"]);
        assert_eq!(splitlines("a\n\r\nb"), vec!["a", "", "b"]);
        assert_eq!(splitlines("a\r\r\nb"), vec!["a", "", "b"]);
        assert_eq!(splitlines("a\r\n\r\n"), vec!["a", ""]);
        assert_eq!(splitlines("a\r\n\n"), vec!["a", ""]);
        assert_eq!(splitlines("\r\n\r\n"), vec!["", ""]);
        assert_eq!(
            splitlines("line1\r\nline2\r\nline3"),
            vec!["line1", "line2", "line3"]
        );
        assert_eq!(splitlines("trailing\r\n\r\n"), vec!["trailing", ""]);
        assert_eq!(splitlines("a\u{2028}\r\nb"), vec!["a", "", "b"]);
    }

    #[test]
    fn chunk_file_produces_windows_with_exact_content() {
        let content = "a\nb\nc\nd";
        let result = chunk_file(content, "f.rs", "rust", 2, 200).expect("chunk");
        assert!(!result.truncated);
        assert_eq!(result.drafts.len(), 2);
        assert_eq!(result.drafts[0].start_line, 1);
        assert_eq!(result.drafts[0].end_line, 2);
        assert_eq!(result.drafts[0].content, "a\nb");
        assert_eq!(result.drafts[1].start_line, 3);
        assert_eq!(result.drafts[1].end_line, 4);
        assert_eq!(result.drafts[1].content, "c\nd");
        assert_eq!(result.drafts[0].file_path, "f.rs");
        assert_eq!(result.drafts[0].language, "rust");
    }

    #[test]
    fn whitespace_only_windows_are_skipped() {
        // Lines 2-3 are blank, so only one chunk is produced for lines 1 and 4.
        let content = "a\n\n\nb";
        let result = chunk_file(content, "f.rs", "rust", 2, 200).expect("chunk");
        assert_eq!(result.drafts.len(), 2);
        assert_eq!(result.drafts[0].content, "a\n");
        assert_eq!(result.drafts[0].start_line, 1);
        assert_eq!(result.drafts[0].end_line, 2);
        assert_eq!(result.drafts[1].content, "\nb");
        assert_eq!(result.drafts[1].start_line, 3);
        assert_eq!(result.drafts[1].end_line, 4);
    }

    #[test]
    fn all_whitespace_content_yields_no_chunks() {
        let result = chunk_file("  \n\t\n", "f.rs", "rust", 80, 200).expect("chunk");
        assert!(result.drafts.is_empty());
        assert!(!result.truncated);
    }

    #[test]
    fn max_chunks_cap_reports_truncation() {
        // 5 lines, chunk_lines=2 -> 3 windows; cap at 2 truncates.
        let content = "a\nb\nc\nd\ne";
        let result = chunk_file(content, "f.rs", "rust", 2, 2).expect("chunk");
        assert_eq!(result.drafts.len(), 2);
        assert!(result.truncated);
        // Trailing whitespace-only remainder does not count as truncated.
        let content = "a\nb\nc\nd\n \n";
        let result = chunk_file(content, "f.rs", "rust", 2, 2).expect("chunk");
        assert_eq!(result.drafts.len(), 2);
        assert!(!result.truncated);
    }

    #[test]
    fn non_positive_chunk_lines_is_rejected() {
        let error = chunk_file("a", "f.rs", "rust", 0, 200).expect_err("zero must fail");
        assert_eq!(error.message, "chunk_lines must be positive");
    }

    #[test]
    fn embed_text_prepends_location_header() {
        let draft = CodeChunkDraft {
            file_path: "src/main.rs".to_string(),
            language: "rust".to_string(),
            start_line: 3,
            end_line: 5,
            content: "fn a() {}\nfn b() {}\n".to_string(),
        };
        assert_eq!(
            embed_text(&draft),
            "src/main.rs:3-5\nfn a() {}\nfn b() {}\n"
        );
    }
}
