//! Deterministic file discovery for repository indexing.
//!
//! Mirrors `code_memory.indexing.discovery`. Discovery is a pure read-only walk
//! of one checkout: no git invocation, no registry knowledge, and no parsing
//! beyond a binary probe. Traversal order is fully deterministic (directories
//! and files sorted by name), exclusions are name-based, and every skipped file
//! carries a reason, so an indexed repository never silently loses input.
//!
//! Symlinked directories are listed but never descended into, matching
//! `os.walk(followlinks=False)`; symlinked files are rejected rather than
//! followed. Every accepted file is verified to resolve inside the resolved root
//! before it is read, so a checkout cannot leak into a sibling directory.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Mirrors `DEFAULT_MAX_FILE_BYTES` in `indexing/discovery.py`.
pub const DEFAULT_MAX_FILE_BYTES: u64 = 1_048_576;
/// Mirrors `DEFAULT_MAX_FILES` in `indexing/discovery.py`.
pub const DEFAULT_MAX_FILES: usize = 2000;
/// Mirrors `BINARY_PROBE_BYTES` in `indexing/discovery.py`.
pub const BINARY_PROBE_BYTES: usize = 8192;
/// Mirrors `BINARY_CONTROL_RATIO` in `indexing/discovery.py`.
pub const BINARY_CONTROL_RATIO: f64 = 0.3;

/// Control bytes treated as text even though they are below 32.
const TEXT_CONTROL_BYTES: [u8; 4] = [9, 10, 13, 27];

const EXCLUDED_DIRECTORY_NAMES: &[&str] = &[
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
];

const EXCLUDED_DIRECTORY_SUFFIXES: &[&str] = &[".egg-info", ".xcodeproj", ".app"];

pub const REASON_EXCLUDED_DIRECTORY: &str = "excluded_directory";
pub const REASON_UNSUPPORTED_EXTENSION: &str = "unsupported_extension";
pub const REASON_TOO_LARGE: &str = "too_large";
pub const REASON_BINARY: &str = "binary";
pub const REASON_EMPTY: &str = "empty";
pub const REASON_NOT_A_FILE: &str = "not_a_file";
pub const REASON_SYMLINK: &str = "symlink";
pub const REASON_OUTSIDE_ROOT: &str = "outside_root";

/// One indexable file, identified by its POSIX path relative to the root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredFile {
    pub path: String,
    pub language: String,
    pub size_bytes: u64,
}

/// One file that discovery considered and did not index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedFile {
    pub path: String,
    pub reason: &'static str,
}

/// Deterministic discovery outcome over one directory.
///
/// `truncated` is true when `max_files` stopped the walk, so an incomplete index
/// is distinguishable from an empty repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryResult {
    pub root: String,
    pub files: Vec<DiscoveredFile>,
    pub skipped: Vec<SkippedFile>,
    pub truncated: bool,
}

/// Walk `root`, splitting it into indexable files and accounted skips.
pub fn discover_files(root: &Path, max_file_bytes: u64, max_files: usize) -> DiscoveryResult {
    let mut walk = Walk {
        max_file_bytes,
        max_files,
        ..Walk::default()
    };
    walk.walk_directory(root, root);
    walk.files.sort_by(|a, b| a.path.cmp(&b.path));
    walk.skipped.sort_by(|a, b| a.path.cmp(&b.path));
    DiscoveryResult {
        root: root.to_string_lossy().into_owned(),
        files: walk.files,
        skipped: walk.skipped,
        truncated: walk.truncated,
    }
}

/// Walk `root` with the documented default limits.
pub fn discover_files_with_defaults(root: &Path) -> DiscoveryResult {
    discover_files(root, DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_FILES)
}

/// Read one discovered file as UTF-8 text, or `None` when it is not decodable.
pub fn read_text(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

/// Return whether `path` resolves inside the resolved `root`.
///
/// Resolving both ends defends against a link or a mid-walk replacement that
/// would otherwise carry a read outside the checkout. An unreadable path counts
/// as outside, so the worst case is a reported skip, never a leak.
pub fn is_within_root(root: &Path, path: &Path) -> bool {
    let resolved_root = match fs::canonicalize(root) {
        Ok(path) => path,
        Err(_) => return false,
    };
    let resolved = match fs::canonicalize(path) {
        Ok(path) => path,
        Err(_) => return false,
    };
    resolved.starts_with(&resolved_root)
}

#[derive(Default)]
struct Walk {
    max_file_bytes: u64,
    max_files: usize,
    files: Vec<DiscoveredFile>,
    skipped: Vec<SkippedFile>,
    truncated: bool,
}

impl Walk {
    fn walk_directory(&mut self, root: &Path, directory: &Path) {
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            // An unreadable directory contributes nothing, matching
            // `os.walk(..., onerror=None)`.
            Err(_) => return,
        };
        let mut dirnames: Vec<PathBuf> = Vec::new();
        let mut filenames: Vec<PathBuf> = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => continue,
            };
            let path = entry.path();
            // `os.walk` splits on the link target, so a link to a directory is
            // reported as a directory and never descended into.
            match fs::metadata(&path) {
                Ok(metadata) if metadata.is_dir() => dirnames.push(path),
                _ => filenames.push(path),
            }
        }
        sort_by_name(&mut dirnames);
        sort_by_name(&mut filenames);
        dirnames.retain(|path| !is_excluded_directory(path));

        if self.files.len() >= self.max_files {
            self.truncated = true;
            return;
        }
        for path in filenames {
            if self.files.len() >= self.max_files {
                self.truncated = true;
                break;
            }
            self.classify_file(root, &path);
        }
        for path in dirnames {
            if fs::symlink_metadata(&path)
                .map(|metadata| metadata.is_symlink())
                .unwrap_or(false)
            {
                continue;
            }
            self.walk_directory(root, &path);
        }
    }

    fn classify_file(&mut self, root: &Path, path: &Path) {
        let relative = relative_path(root, path);
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(_) => {
                self.skipped.push(SkippedFile {
                    path: relative,
                    reason: REASON_NOT_A_FILE,
                });
                return;
            }
        };
        if metadata.is_symlink() {
            self.skipped.push(SkippedFile {
                path: relative,
                reason: REASON_SYMLINK,
            });
            return;
        }
        let metadata = match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(_) => {
                self.skipped.push(SkippedFile {
                    path: relative,
                    reason: REASON_NOT_A_FILE,
                });
                return;
            }
        };
        if !metadata.is_file() {
            self.skipped.push(SkippedFile {
                path: relative,
                reason: REASON_NOT_A_FILE,
            });
            return;
        }
        if !is_within_root(root, path) {
            self.skipped.push(SkippedFile {
                path: relative,
                reason: REASON_OUTSIDE_ROOT,
            });
            return;
        }
        let extension = path
            .extension()
            .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let language = match language_for_extension(&extension) {
            Some(language) => language,
            None => {
                self.skipped.push(SkippedFile {
                    path: relative,
                    reason: REASON_UNSUPPORTED_EXTENSION,
                });
                return;
            }
        };
        let size_bytes = metadata.len();
        if size_bytes > self.max_file_bytes {
            self.skipped.push(SkippedFile {
                path: relative,
                reason: REASON_TOO_LARGE,
            });
            return;
        }
        if size_bytes == 0 {
            self.skipped.push(SkippedFile {
                path: relative,
                reason: REASON_EMPTY,
            });
            return;
        }
        if is_binary(path) {
            self.skipped.push(SkippedFile {
                path: relative,
                reason: REASON_BINARY,
            });
            return;
        }
        self.files.push(DiscoveredFile {
            path: relative,
            language: language.to_string(),
            size_bytes,
        });
    }
}

fn sort_by_name(paths: &mut [PathBuf]) {
    paths.sort_by(|a, b| match (a.file_name(), b.file_name()) {
        (Some(left), Some(right)) => left.cmp(right),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
}

fn is_excluded_directory(path: &Path) -> bool {
    let name = match path.file_name().and_then(|name| name.to_str()) {
        Some(name) => name,
        None => return false,
    };
    if EXCLUDED_DIRECTORY_NAMES.contains(&name) {
        return true;
    }
    EXCLUDED_DIRECTORY_SUFFIXES
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

fn relative_path(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(relative) => relative.to_string_lossy().into_owned(),
        // The walk always builds children from `root`, so this is defensive.
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

fn language_for_extension(extension: &str) -> Option<&'static str> {
    match extension {
        "rs" => Some("rust"),
        "py" => Some("python"),
        "java" => Some("java"),
        "js" | "jsx" => Some("javascript"),
        "ts" | "tsx" => Some("typescript"),
        "json" => Some("json"),
        "yaml" | "yml" => Some("yaml"),
        "toml" => Some("toml"),
        "md" => Some("markdown"),
        "sql" => Some("sql"),
        "sh" => Some("shell"),
        _ => None,
    }
}

fn is_binary(path: &Path) -> bool {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(_) => return false,
    };
    let mut probe = Vec::new();
    if std::io::BufReader::new(file)
        .by_ref()
        .take(BINARY_PROBE_BYTES as u64)
        .read_to_end(&mut probe)
        .is_err()
    {
        return false;
    }
    if probe.contains(&0) {
        return true;
    }
    control_ratio(&probe) > BINARY_CONTROL_RATIO
}

fn control_ratio(probe: &[u8]) -> f64 {
    if probe.is_empty() {
        return 0.0;
    }
    let controls = probe
        .iter()
        .filter(|byte| {
            let byte = **byte;
            byte < 32 && !TEXT_CONTROL_BYTES.contains(&byte)
        })
        .count();
    controls as f64 / probe.len() as f64
}
#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "code-memory-rs-discovery-{}-{}-{}",
                std::process::id(),
                label,
                unique
            ));
            fs::create_dir_all(&root).expect("create fixture root");
            Self { root }
        }

        fn path(&self, relative: &str) -> PathBuf {
            self.root.join(relative)
        }

        fn write(&self, relative: &str, content: &[u8]) -> PathBuf {
            let path = self.path(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create parent directory");
            }
            fs::write(&path, content).expect("write fixture file");
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn indexed(result: &DiscoveryResult) -> Vec<(String, String)> {
        result
            .files
            .iter()
            .map(|file| (file.path.clone(), file.language.clone()))
            .collect()
    }

    fn accounted(result: &DiscoveryResult) -> Vec<(String, String)> {
        result
            .skipped
            .iter()
            .map(|skip| (skip.path.clone(), skip.reason.to_string()))
            .collect()
    }

    #[test]
    fn discovers_indexable_files_sorted_by_relative_path() {
        let fixture = Fixture::new("basic");
        fixture.write("src/main.rs", b"fn main() {}\n");
        fixture.write("src/lib.py", b"print('hi')\n");
        fixture.write("notes.txt", b"unsupported extension\n");
        fixture.write("data.json", b"{\"a\":1}\n");

        let result = discover_files_with_defaults(&fixture.root);

        assert!(!result.truncated);
        assert_eq!(result.root, fixture.root.to_string_lossy());
        assert_eq!(
            indexed(&result),
            vec![
                ("data.json".to_string(), "json".to_string()),
                ("src/lib.py".to_string(), "python".to_string()),
                ("src/main.rs".to_string(), "rust".to_string()),
            ]
        );
        assert_eq!(
            accounted(&result),
            vec![("notes.txt".to_string(), "unsupported_extension".to_string())]
        );
    }

    #[test]
    fn records_reported_size_bytes() {
        let fixture = Fixture::new("size");
        fixture.write("src/main.rs", b"fn main() {}\n");

        let result = discover_files_with_defaults(&fixture.root);

        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].size_bytes, 13);
        assert_eq!(result.files[0].language, "rust");
    }

    #[test]
    fn excluded_directories_are_pruned_and_never_reported() {
        let fixture = Fixture::new("excluded");
        fixture.write("src/main.rs", b"fn main() {}\n");
        fixture.write("src/node_modules/pkg/index.js", b"export default 1\n");
        fixture.write("target/debug/main.rs", b"fn main() {}\n");
        fixture.write(".git/config", b"[core]\n");
        fixture.write("vendor/lib.rs", b"pub fn vendor() {}\n");
        fixture.write("pkg/foo.egg-info/PKG-INFO", b"Name: x\n");
        fixture.write("App.app/Contents/main.rs", b"fn main() {}\n");
        fixture.write("kit.xcodeproj/project.pbxproj", b"// x\n");

        let result = discover_files_with_defaults(&fixture.root);

        assert_eq!(
            indexed(&result),
            vec![("src/main.rs".to_string(), "rust".to_string())]
        );
        assert!(result.skipped.is_empty());
    }

    #[test]
    fn language_map_matches_python_reference() {
        let fixture = Fixture::new("languages");
        let expected: BTreeMap<String, String> = [
            ("a.rs", "rust"),
            ("a.py", "python"),
            ("a.java", "java"),
            ("a.js", "javascript"),
            ("a.jsx", "javascript"),
            ("a.ts", "typescript"),
            ("a.tsx", "typescript"),
            ("a.json", "json"),
            ("a.yaml", "yaml"),
            ("a.yml", "yaml"),
            ("a.toml", "toml"),
            ("a.md", "markdown"),
            ("a.sql", "sql"),
            ("a.sh", "shell"),
        ]
        .into_iter()
        .map(|(path, language)| (path.to_string(), language.to_string()))
        .collect();
        for path in expected.keys() {
            fixture.write(path, b"x\n");
        }
        fixture.write("notes.txt", b"unsupported extension\n");

        let result = discover_files_with_defaults(&fixture.root);

        assert_eq!(
            accounted(&result),
            vec![("notes.txt".to_string(), "unsupported_extension".to_string())]
        );
        let observed: BTreeMap<String, String> = result
            .files
            .iter()
            .map(|file| (file.path.clone(), file.language.clone()))
            .collect();
        assert_eq!(observed, expected);
    }

    #[test]
    fn symlinked_files_and_directories_are_not_indexed() {
        let fixture = Fixture::new("symlink");
        fixture.write("src/main.rs", b"fn main() {}\n");
        fixture.write("real/target.rs", b"fn target() {}\n");
        std::os::unix::fs::symlink(fixture.path("real/target.rs"), fixture.path("link.rs"))
            .expect("create file symlink");
        std::os::unix::fs::symlink(fixture.path("real"), fixture.path("linked"))
            .expect("create directory symlink");

        let result = discover_files_with_defaults(&fixture.root);

        assert_eq!(
            indexed(&result),
            vec![
                ("real/target.rs".to_string(), "rust".to_string()),
                ("src/main.rs".to_string(), "rust".to_string()),
            ]
        );
        assert_eq!(
            accounted(&result),
            vec![("link.rs".to_string(), "symlink".to_string())]
        );
    }

    #[test]
    fn every_exclusion_carries_a_stable_reason() {
        let fixture = Fixture::new("reasons");
        fixture.write("empty.rs", b"");
        fixture.write("notes.txt", b"unsupported extension\n");
        fixture.write("huge.rs", &vec![b'a'; 2048]);
        fixture.write("blob.rs", b"a\0b\n");
        fixture.write("controls.rs", b"a\x01\x02\x03\x04\x05\x06\x07\n");
        fixture.write("good.rs", b"fn ok() {}\n");

        let result = discover_files(&fixture.root, 1024, DEFAULT_MAX_FILES);

        assert_eq!(
            indexed(&result),
            vec![("good.rs".to_string(), "rust".to_string())]
        );
        assert_eq!(
            accounted(&result),
            vec![
                ("blob.rs".to_string(), "binary".to_string()),
                ("controls.rs".to_string(), "binary".to_string()),
                ("empty.rs".to_string(), "empty".to_string()),
                ("huge.rs".to_string(), "too_large".to_string()),
                ("notes.txt".to_string(), "unsupported_extension".to_string()),
            ]
        );
    }

    #[test]
    fn max_files_cap_stops_the_walk_and_reports_truncation() {
        let fixture = Fixture::new("cap");
        fixture.write("a.rs", b"a\n");
        fixture.write("b.rs", b"b\n");
        fixture.write("c.rs", b"c\n");
        fixture.write("sub/d.rs", b"d\n");

        // Entering `sub` with the cap already reached truncates without visiting it.
        let result = discover_files(&fixture.root, DEFAULT_MAX_FILE_BYTES, 3);
        assert!(result.truncated);
        assert_eq!(
            indexed(&result),
            vec![
                ("a.rs".to_string(), "rust".to_string()),
                ("b.rs".to_string(), "rust".to_string()),
                ("c.rs".to_string(), "rust".to_string()),
            ]
        );

        // A zero cap truncates immediately.
        let result = discover_files(&fixture.root, DEFAULT_MAX_FILE_BYTES, 0);
        assert!(result.truncated);
        assert!(result.files.is_empty());

        // A cap above the file count completes without truncation.
        let result = discover_files(&fixture.root, DEFAULT_MAX_FILE_BYTES, 4);
        assert!(!result.truncated);
        assert_eq!(result.files.len(), 4);
    }

    #[test]
    fn traversal_order_is_deterministic() {
        let fixture = Fixture::new("order");
        fixture.write("z.rs", b"z\n");
        fixture.write("a.rs", b"a\n");
        fixture.write("sub/z.rs", b"z\n");
        fixture.write("sub/a.rs", b"a\n");
        fixture.write("sub/deep/b.rs", b"b\n");

        let first = discover_files_with_defaults(&fixture.root);
        let second = discover_files_with_defaults(&fixture.root);

        assert_eq!(first, second);
        assert_eq!(
            indexed(&first),
            vec![
                ("a.rs".to_string(), "rust".to_string()),
                ("sub/a.rs".to_string(), "rust".to_string()),
                ("sub/deep/b.rs".to_string(), "rust".to_string()),
                ("sub/z.rs".to_string(), "rust".to_string()),
                ("z.rs".to_string(), "rust".to_string()),
            ]
        );
    }

    #[test]
    fn is_within_root_rejects_sibling_and_missing_paths() {
        let fixture = Fixture::new("within");
        fixture.write("src/main.rs", b"fn main() {}\n");
        let sibling =
            std::env::temp_dir().join(format!("{}-sibling", fixture.root.to_string_lossy()));
        fs::create_dir_all(&sibling).expect("create sibling directory");

        assert!(is_within_root(&fixture.root, &fixture.path("src/main.rs")));
        assert!(!is_within_root(&fixture.root, &sibling));
        assert!(!is_within_root(
            &fixture.root,
            Path::new("/definitely/missing")
        ));
        assert!(!is_within_root(
            Path::new("/definitely/missing"),
            &fixture.path("src/main.rs")
        ));

        let _ = fs::remove_dir_all(&sibling);
    }

    #[test]
    fn read_text_returns_none_for_undecodable_or_missing_content() {
        let fixture = Fixture::new("read");
        fixture.write("ok.rs", b"fn ok() {}\n");
        fixture.write("bad.rs", &[0xff, 0xfe, 0xfd]);

        assert_eq!(
            read_text(&fixture.path("ok.rs")).as_deref(),
            Some("fn ok() {}\n")
        );
        assert_eq!(read_text(&fixture.path("bad.rs")), None);
        assert_eq!(read_text(&fixture.path("missing.rs")), None);
    }

    #[test]
    fn a_missing_root_yields_an_empty_result() {
        let result = discover_files_with_defaults(Path::new("/definitely/missing-root"));

        assert!(result.files.is_empty());
        assert!(result.skipped.is_empty());
        assert!(!result.truncated);
    }
}
