//! Protobuf contract tests (P4c).
//!
//! These tests pin the versioned gRPC wire contract in `proto/code_memory/v1/`
//! to the canonical application contract:
//!
//! * Compilation — every `.proto` file compiles with the system `protoc` into
//!   a descriptor set. Skipped gracefully when `protoc` is unavailable, so the
//!   suite stays green on toolchain-less machines.
//! * Structure — package and syntax are consistent, no external or
//!   well-known-type imports exist, field numbers are unique within each
//!   message, and the error category mirrors the application taxonomy.
//! * Contract parity — the service declares exactly the canonical unary RPC
//!   set with the expected request/response messages, and every message
//!   carries exactly the fields the application result contracts and request
//!   types define.
//!
//! No Tonic runtime exists; these tests validate the specification only. The
//! platform-evolution plan's P4c acceptance (Tonic server, HTTP/2) remains
//! unimplemented.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;

/// The proto files that form the code_memory.v1 contract, relative to the
/// package's `proto/` directory.
const PROTO_FILES: [&str; 3] = [
    "code_memory/v1/errors.proto",
    "code_memory/v1/messages.proto",
    "code_memory/v1/code_memory.proto",
];

/// The canonical RPC set: (rpc, request, response), one per
/// `ApplicationService` method, unary in both directions.
const CANONICAL_RPCS: &[(&str, &str, &str)] = &[
    ("CreateProject", "CreateProjectRequest", "Project"),
    (
        "ListProjects",
        "ListProjectsRequest",
        "ListProjectsResponse",
    ),
    ("GetProject", "GetProjectRequest", "Project"),
    (
        "RegisterRepository",
        "RegisterRepositoryRequest",
        "Repository",
    ),
    (
        "ListRepositories",
        "ListRepositoriesRequest",
        "ListRepositoriesResponse",
    ),
    ("GetRepository", "GetRepositoryRequest", "Repository"),
    ("IndexRepository", "IndexRepositoryRequest", "IndexRun"),
    ("SearchCode", "SearchCodeRequest", "SearchResult"),
    ("GetReadiness", "GetReadinessRequest", "ReadinessReport"),
];

/// The canonical message field set: (message, fields). These mirror the
/// application contracts in `src/application/results.rs`,
/// `commands.rs`, and `queries.rs` field for field.
const CANONICAL_MESSAGES: &[(&str, &[&str])] = &[
    (
        "Project",
        &[
            "id",
            "slug",
            "display_name",
            "description",
            "created_at",
            "updated_at",
        ],
    ),
    (
        "Repository",
        &[
            "id",
            "project_id",
            "canonical_key",
            "remote_url",
            "name",
            "description",
            "local_path",
            "created_at",
            "updated_at",
        ],
    ),
    (
        "IndexFailure",
        &["scope", "reason", "path", "record_id", "stage"],
    ),
    (
        "IndexRun",
        &[
            "project_id",
            "repository_id",
            "repository_name",
            "branch",
            "commit_sha",
            "run_id",
            "run_status",
            "files_discovered",
            "files_indexed",
            "files_skipped",
            "chunks_persisted",
            "vectors_synced",
            "truncated",
            "skipped_reasons",
            "failures",
            "failures_total",
            "elapsed_ms",
        ],
    ),
    (
        "SearchHit",
        &[
            "chunk_id",
            "repository_id",
            "repository_name",
            "branch",
            "commit_sha",
            "file_path",
            "start_line",
            "end_line",
            "language",
            "score",
            "snippet",
        ],
    ),
    ("SearchResult", &["hits", "stale_dropped"]),
    (
        "DependencyCheck",
        &[
            "name",
            "available",
            "collections",
            "kind",
            "message",
            "models_available",
            "model_count",
        ],
    ),
    ("ReadinessReport", &["ready", "checks"]),
    (
        "CreateProjectRequest",
        &["slug", "display_name", "description"],
    ),
    ("ListProjectsRequest", &[]),
    ("GetProjectRequest", &["project_id"]),
    (
        "RegisterRepositoryRequest",
        &[
            "project_id",
            "remote_url",
            "name",
            "description",
            "local_path",
        ],
    ),
    ("ListRepositoriesRequest", &["project_id"]),
    ("GetRepositoryRequest", &["project_id", "repository_id"]),
    (
        "IndexRepositoryRequest",
        &["project_id", "repository_id", "branch"],
    ),
    (
        "SearchCodeRequest",
        &["project_id", "query", "repository_id", "branch", "limit"],
    ),
    ("GetReadinessRequest", &[]),
    ("ListProjectsResponse", &["projects"]),
    ("ListRepositoriesResponse", &["repositories"]),
    ("ErrorDetail", &["error_code", "message", "category"]),
];

/// The application error taxonomy, mirrored by the ErrorCategory enum.
const CANONICAL_ERROR_CATEGORIES: &[(&str, i32)] = &[
    ("ERROR_CATEGORY_UNSPECIFIED", 0),
    ("ERROR_CATEGORY_NOT_FOUND", 1),
    ("ERROR_CATEGORY_CONFLICT", 2),
    ("ERROR_CATEGORY_INVALID_INPUT", 3),
    ("ERROR_CATEGORY_UNAVAILABLE", 4),
    ("ERROR_CATEGORY_INTERNAL", 5),
];

// ---------------------------------------------------------------------------
// Proto source navigation (no protobuf-parsing dependency is added).
// ---------------------------------------------------------------------------

fn proto_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("proto")
}

fn read_proto(relative: &str) -> String {
    std::fs::read_to_string(proto_dir().join(relative))
        .unwrap_or_else(|error| panic!("read {relative}: {error}"))
}

/// Extract the brace-delimited body of `message <name>` or `enum <name>`.
/// Comment-line occurrences of the header are skipped.
fn block(source: &str, kind: &str, name: &str) -> Option<String> {
    let header = format!("{kind} {name} {{");
    let mut search_from = 0usize;
    let start = loop {
        let found = source[search_from..].find(header.as_str())? + search_from;
        let line_start = source[..found].rfind('\n').map_or(0, |n| n + 1);
        if !source[line_start..found].trim_start().starts_with("//") {
            break found + header.len();
        }
        search_from = found + header.len();
    };
    let mut depth = 1usize;
    let mut end = None;
    for (offset, character) in source[start..].char_indices() {
        match character {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(start + offset);
                    break;
                }
            }
            _ => {}
        }
    }
    let end = end.expect("unterminated block");
    Some(source[start..end].to_string())
}

/// Parse `name = number;` field/enum-value declarations from a block body.
fn declarations(body: &str) -> Vec<(String, i64)> {
    body.lines()
        .filter_map(|line| {
            let line = line.trim();
            let assignment = line.find('=')?;
            let name = line[..assignment]
                .rsplit(|character: char| !character.is_alphanumeric() && character != '_')
                .find(|token| !token.is_empty())?
                .to_string();
            let rest = line[assignment + 1..].trim();
            let number = rest
                .split(|character: char| !character.is_ascii_digit() && character != '-')
                .find(|token| !token.is_empty())?
                .parse::<i64>()
                .ok()?;
            Some((name, number))
        })
        .collect()
}

/// Parse the rpc declarations of the service block as (rpc, request, response).
fn service_rpcs(source: &str) -> Vec<(String, String, String)> {
    let body = block(source, "service", "CodeMemoryService").expect("service");
    body.lines()
        .filter_map(|line| {
            let line = line.trim().trim_end_matches(';');
            let rest = line.strip_prefix("rpc ")?;
            let open = rest.find('(')?;
            let close = rest.find(')')?;
            let returns = rest[close + 1..].trim();
            let returns = returns.strip_prefix("returns ")?;
            let returns = returns.trim_start_matches('(');
            let returns = returns.trim_end_matches(')');
            Some((
                rest[..open].to_string(),
                rest[open + 1..close].to_string(),
                returns.to_string(),
            ))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// protoc compilation
// ---------------------------------------------------------------------------

fn protoc_available() -> bool {
    let binary = std::env::var("PROTOC").unwrap_or_else(|_| "protoc".to_string());
    Command::new(binary)
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// Compile every contract file together into a descriptor set.
fn compile_descriptor_set() -> std::process::Output {
    let descriptor = std::env::temp_dir().join(format!(
        "code-memory-proto-contract-{}.bin",
        std::process::id()
    ));
    let mut command =
        Command::new(std::env::var("PROTOC").unwrap_or_else(|_| "protoc".to_string()));
    let output = command
        .arg("--proto_path")
        .arg(proto_dir())
        .arg("--descriptor_set_out")
        .arg(&descriptor)
        .args(PROTO_FILES)
        .output()
        .expect("run protoc");
    let _ = std::fs::remove_file(&descriptor);
    output
}

#[test]
fn every_proto_file_compiles_with_protoc() {
    if !protoc_available() {
        eprintln!("skipped: protoc is not available");
        return;
    }
    let output = compile_descriptor_set();
    assert!(
        output.status.success(),
        "protoc failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "protoc emitted warnings: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

// ---------------------------------------------------------------------------
// Structural rules
// ---------------------------------------------------------------------------

#[test]
fn every_file_declares_proto3_and_the_v1_package() {
    for file in PROTO_FILES {
        let source = read_proto(file);
        assert!(
            source.contains("syntax = \"proto3\";"),
            "{file} must declare proto3 syntax"
        );
        assert!(
            source.contains("package code_memory.v1;"),
            "{file} must declare the code_memory.v1 package"
        );
    }
}

#[test]
fn no_imports_escape_the_contract_package() {
    for file in PROTO_FILES {
        let source = read_proto(file);
        for line in source.lines() {
            let Some(import) = line.trim().strip_prefix("import ") else {
                continue;
            };
            let import = import.trim().trim_matches('"');
            assert!(
                import.starts_with("code_memory/v1/"),
                "{file} imports {import}, which escapes the contract package"
            );
        }
    }
}

#[test]
fn field_numbers_are_unique_within_every_message_and_enum() {
    let mut sources = Vec::new();
    for file in PROTO_FILES {
        sources.push(read_proto(file));
    }
    let source = sources.concat();
    for kind in ["message", "enum"] {
        for name in all_block_names(&source, kind) {
            let body = block(&source, kind, &name).expect("block");
            let mut seen = BTreeSet::new();
            for (field, number) in declarations(&body) {
                assert!(
                    seen.insert((field.clone(), number)),
                    "{kind} {name} reuses field {field} = {number}"
                );
                if kind == "message" {
                    assert!(
                        number > 0,
                        "{kind} {name} field {field} has non-positive number {number}"
                    );
                }
            }
        }
    }
}

/// Collect every declared message/enum name of one kind from the sources.
fn all_block_names(source: &str, kind: &str) -> Vec<String> {
    let marker = format!("{kind} ");
    let mut names = Vec::new();
    let mut search_from = 0usize;
    while let Some(offset) = source[search_from..].find(marker.as_str()) {
        let start = search_from + offset + marker.len();
        let name: String = source[start..]
            .chars()
            .take_while(|character| character.is_alphanumeric() || *character == '_')
            .collect();
        if !name.is_empty()
            && source[start..]
                .trim_start()
                .starts_with(|c: char| c.is_alphanumeric() || c == '_')
        {
            let after = start + name.len();
            if source[after..].trim_start().starts_with('{') {
                names.push(name);
            }
        }
        search_from = start.max(search_from + marker.len());
    }
    names
}

// ---------------------------------------------------------------------------
// Contract parity with the canonical application contract
// ---------------------------------------------------------------------------

#[test]
fn service_declares_exactly_the_canonical_unary_rpc_set() {
    let source = read_proto("code_memory/v1/code_memory.proto");
    assert!(
        !source.contains("stream "),
        "the contract must stay unary-only; streaming is P4f scope"
    );
    let rpcs = service_rpcs(&source);
    let expected: Vec<(&str, &str, &str)> = CANONICAL_RPCS.to_vec();
    assert_eq!(
        rpcs.len(),
        expected.len(),
        "the service must declare exactly the canonical RPC set"
    );
    for (rpc, request, response) in &rpcs {
        let found = expected
            .iter()
            .find(|(name, _, _)| name == rpc)
            .unwrap_or_else(|| panic!("undeclared rpc {rpc}"));
        assert_eq!(
            (request.as_str(), response.as_str()),
            (found.1, found.2),
            "rpc {rpc} must use the canonical request/response messages"
        );
    }
}

#[test]
fn messages_carry_exactly_the_canonical_contract_fields() {
    let sources: Vec<String> = PROTO_FILES.iter().map(|file| read_proto(file)).collect();
    for (message, fields) in CANONICAL_MESSAGES {
        let found = sources
            .iter()
            .find_map(|source| block(source, "message", message));
        let Some(body) = found else {
            panic!("message {message} is not defined");
        };
        let declared: Vec<String> = declarations(&body).into_iter().map(|(n, _)| n).collect();
        for field in *fields {
            assert!(
                declared.iter().any(|name| name == field),
                "message {message} must declare field {field}"
            );
        }
        for name in &declared {
            assert!(
                fields.contains(&name.as_str()),
                "message {message} declares {name}, which the canonical contract does not"
            );
        }
    }
}

#[test]
fn error_categories_mirror_the_application_taxonomy() {
    let source = read_proto("code_memory/v1/errors.proto");
    let body = block(&source, "enum", "ErrorCategory").expect("ErrorCategory");
    let values = declarations(&body);
    let expected: Vec<(&str, i64)> = CANONICAL_ERROR_CATEGORIES
        .iter()
        .map(|(name, number)| (*name, *number as i64))
        .collect();
    assert_eq!(values.len(), expected.len(), "ErrorCategory value count");
    for (value, want) in values.iter().zip(&expected) {
        assert_eq!(
            (value.0.as_str(), value.1),
            *want,
            "ErrorCategory values must mirror Category"
        );
    }
}
