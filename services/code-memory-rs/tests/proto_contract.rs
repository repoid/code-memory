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
//! * Wire identity — the compiled descriptor pins every field's name, tag
//!   number, cardinality, and type against the canonical wire table, and the
//!   `.proto` text pins tag numbers even where `protoc` is unavailable.
//!
//! These tests validate the contract the Tonic runtime in src/transport/grpc/
//! serves (P4c); the runtime itself is covered by tests/grpc_transport.rs and
//! tests/grpc_integration_pg.rs.

use std::collections::{BTreeMap, BTreeSet};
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

/// Wire cardinality of a protobuf field, derived from the compiled descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Cardinality {
    /// A plain proto3 scalar or message field.
    Singular,
    /// An `optional` field with explicit presence (`proto3_optional`).
    Optional,
    /// A `repeated` scalar or message field.
    Repeated,
    /// A `map<K, V>` field (repeated message with a `map_entry` option).
    Map,
}

/// One canonical wire field: (name, tag number, cardinality, type).
type WireField = (&'static str, i64, Cardinality, &'static str);

/// The canonical wire field table: (message, [wire field]). This pins the
/// field identity that actually travels on the wire — name, tag number,
/// cardinality, and type — not just the name. `type` is the
/// bare proto type name for scalars and message/enum fields, or `map<K,V>` for
/// map fields. The values mirror `src/application/results.rs`, `commands.rs`,
/// and `queries.rs` field for field, and are validated two ways: the descriptor
/// test below checks the full tuple against the compiled `FileDescriptorSet`
/// (the authoritative wire shape), and `source_field_numbers_match_the_canonical_
/// wire_table` checks the (field, number) pair from the `.proto` text so the tag
/// numbers stay pinned even where `protoc` is unavailable.
const CANONICAL_WIRE_FIELDS: &[(&str, &[WireField])] = &[
    (
        "Project",
        &[
            ("id", 1, Cardinality::Singular, "string"),
            ("slug", 2, Cardinality::Singular, "string"),
            ("display_name", 3, Cardinality::Singular, "string"),
            ("description", 4, Cardinality::Optional, "string"),
            ("created_at", 5, Cardinality::Singular, "string"),
            ("updated_at", 6, Cardinality::Singular, "string"),
        ],
    ),
    (
        "Repository",
        &[
            ("id", 1, Cardinality::Singular, "string"),
            ("project_id", 2, Cardinality::Singular, "string"),
            ("canonical_key", 3, Cardinality::Singular, "string"),
            ("remote_url", 4, Cardinality::Optional, "string"),
            ("name", 5, Cardinality::Singular, "string"),
            ("description", 6, Cardinality::Optional, "string"),
            ("local_path", 7, Cardinality::Optional, "string"),
            ("created_at", 8, Cardinality::Singular, "string"),
            ("updated_at", 9, Cardinality::Singular, "string"),
        ],
    ),
    (
        "IndexFailure",
        &[
            ("scope", 1, Cardinality::Singular, "string"),
            ("reason", 2, Cardinality::Singular, "string"),
            ("path", 3, Cardinality::Optional, "string"),
            ("record_id", 4, Cardinality::Optional, "string"),
            ("stage", 5, Cardinality::Optional, "string"),
        ],
    ),
    (
        "IndexRun",
        &[
            ("project_id", 1, Cardinality::Singular, "string"),
            ("repository_id", 2, Cardinality::Singular, "string"),
            ("repository_name", 3, Cardinality::Singular, "string"),
            ("branch", 4, Cardinality::Singular, "string"),
            ("commit_sha", 5, Cardinality::Singular, "string"),
            ("run_id", 6, Cardinality::Singular, "string"),
            ("run_status", 7, Cardinality::Singular, "string"),
            ("files_discovered", 8, Cardinality::Singular, "uint64"),
            ("files_indexed", 9, Cardinality::Singular, "uint64"),
            ("files_skipped", 10, Cardinality::Singular, "uint64"),
            ("chunks_persisted", 11, Cardinality::Singular, "uint64"),
            ("vectors_synced", 12, Cardinality::Singular, "uint64"),
            ("truncated", 13, Cardinality::Singular, "bool"),
            (
                "skipped_reasons",
                14,
                Cardinality::Map,
                "map<string,uint64>",
            ),
            ("failures", 15, Cardinality::Repeated, "IndexFailure"),
            ("failures_total", 16, Cardinality::Singular, "uint64"),
            ("elapsed_ms", 17, Cardinality::Singular, "uint64"),
        ],
    ),
    (
        "SearchHit",
        &[
            ("chunk_id", 1, Cardinality::Singular, "string"),
            ("repository_id", 2, Cardinality::Singular, "string"),
            ("repository_name", 3, Cardinality::Singular, "string"),
            ("branch", 4, Cardinality::Singular, "string"),
            ("commit_sha", 5, Cardinality::Singular, "string"),
            ("file_path", 6, Cardinality::Singular, "string"),
            ("start_line", 7, Cardinality::Singular, "int32"),
            ("end_line", 8, Cardinality::Singular, "int32"),
            ("language", 9, Cardinality::Optional, "string"),
            ("score", 10, Cardinality::Singular, "double"),
            ("snippet", 11, Cardinality::Singular, "string"),
        ],
    ),
    (
        "SearchResult",
        &[
            ("hits", 1, Cardinality::Repeated, "SearchHit"),
            ("stale_dropped", 2, Cardinality::Singular, "uint64"),
        ],
    ),
    (
        "DependencyCheck",
        &[
            ("name", 1, Cardinality::Singular, "string"),
            ("available", 2, Cardinality::Singular, "bool"),
            ("collections", 3, Cardinality::Map, "map<string,string>"),
            ("kind", 4, Cardinality::Optional, "string"),
            ("message", 5, Cardinality::Optional, "string"),
            ("models_available", 6, Cardinality::Optional, "bool"),
            ("model_count", 7, Cardinality::Optional, "uint64"),
        ],
    ),
    (
        "ReadinessReport",
        &[
            ("ready", 1, Cardinality::Singular, "bool"),
            ("checks", 2, Cardinality::Repeated, "DependencyCheck"),
        ],
    ),
    (
        "CreateProjectRequest",
        &[
            ("slug", 1, Cardinality::Singular, "string"),
            ("display_name", 2, Cardinality::Singular, "string"),
            ("description", 3, Cardinality::Optional, "string"),
        ],
    ),
    ("ListProjectsRequest", &[]),
    (
        "GetProjectRequest",
        &[("project_id", 1, Cardinality::Singular, "string")],
    ),
    (
        "RegisterRepositoryRequest",
        &[
            ("project_id", 1, Cardinality::Singular, "string"),
            ("remote_url", 2, Cardinality::Singular, "string"),
            ("name", 3, Cardinality::Optional, "string"),
            ("description", 4, Cardinality::Optional, "string"),
            ("local_path", 5, Cardinality::Optional, "string"),
        ],
    ),
    (
        "ListRepositoriesRequest",
        &[("project_id", 1, Cardinality::Singular, "string")],
    ),
    (
        "GetRepositoryRequest",
        &[
            ("project_id", 1, Cardinality::Singular, "string"),
            ("repository_id", 2, Cardinality::Singular, "string"),
        ],
    ),
    (
        "IndexRepositoryRequest",
        &[
            ("project_id", 1, Cardinality::Singular, "string"),
            ("repository_id", 2, Cardinality::Singular, "string"),
            ("branch", 3, Cardinality::Optional, "string"),
        ],
    ),
    (
        "SearchCodeRequest",
        &[
            ("project_id", 1, Cardinality::Singular, "string"),
            ("query", 2, Cardinality::Singular, "string"),
            ("repository_id", 3, Cardinality::Optional, "string"),
            ("branch", 4, Cardinality::Optional, "string"),
            ("limit", 5, Cardinality::Optional, "int64"),
        ],
    ),
    ("GetReadinessRequest", &[]),
    (
        "ListProjectsResponse",
        &[("projects", 1, Cardinality::Repeated, "Project")],
    ),
    (
        "ListRepositoriesResponse",
        &[("repositories", 1, Cardinality::Repeated, "Repository")],
    ),
    (
        "ErrorDetail",
        &[
            ("error_code", 1, Cardinality::Singular, "string"),
            ("message", 2, Cardinality::Singular, "string"),
            ("category", 3, Cardinality::Singular, "ErrorCategory"),
        ],
    ),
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

/// Compile the contract into a descriptor set and return its bytes, or `None`
/// when `protoc` is unavailable or fails. `every_proto_file_compiles_with_protoc`
/// remains the authority on compilation failures; the wire tests below only
/// consume the bytes and skip gracefully when `None`.
fn compiled_descriptor_bytes() -> Option<Vec<u8>> {
    if !protoc_available() {
        return None;
    }
    let descriptor = std::env::temp_dir().join(format!(
        "code-memory-proto-wire-{}-{:?}.bin",
        std::process::id(),
        std::thread::current().id()
    ));
    let status = Command::new(std::env::var("PROTOC").unwrap_or_else(|_| "protoc".to_string()))
        .arg("--proto_path")
        .arg(proto_dir())
        .arg("--descriptor_set_out")
        .arg(&descriptor)
        .args(PROTO_FILES)
        .status()
        .ok()?;
    let bytes = status
        .success()
        .then(|| std::fs::read(&descriptor).ok())
        .flatten();
    let _ = std::fs::remove_file(&descriptor);
    bytes
}

// ---------------------------------------------------------------------------
// Dependency-free protobuf descriptor reader.
//
// The compiled `FileDescriptorSet` is the authoritative wire shape, but the
// crate deliberately adds no protobuf-parsing dependency. This module reads
// only the descriptor.proto field numbers the contract needs and skips
// everything else by wire type.
// ---------------------------------------------------------------------------

mod wire {
    /// A decoded `FieldDescriptorProto`.
    pub struct Field {
        pub name: String,
        pub number: i64,
        /// `Label` of the descriptor: 1 = optional, 2 = required, 3 = repeated.
        pub label: u64,
        /// `Type` of the descriptor: 9 = string, 11 = message, 14 = enum, and
        /// so on (scalar types map 1:1 to their proto names).
        pub type_: u64,
        /// Fully-qualified `.package.Type` for message and enum fields.
        pub type_name: String,
        /// `proto3_optional`: explicit presence on an `optional` scalar field.
        pub proto3_optional: bool,
    }

    /// A decoded `DescriptorProto`, recursive over nested types.
    pub struct Message {
        pub name: String,
        pub fields: Vec<Field>,
        pub nested: Vec<Message>,
        /// `MessageOptions.map_entry`: this message is a synthetic map entry.
        pub map_entry: bool,
        /// Reserved field-number ranges as (start, end-exclusive).
        pub reserved_ranges: Vec<(i64, i64)>,
        pub reserved_names: Vec<String>,
    }

    /// A decoded `FileDescriptorProto`.
    pub struct File {
        pub name: String,
        pub messages: Vec<Message>,
    }

    struct Reader<'a> {
        buf: &'a [u8],
        pos: usize,
    }

    impl<'a> Reader<'a> {
        fn new(buf: &'a [u8]) -> Self {
            Self { buf, pos: 0 }
        }

        fn done(&self) -> bool {
            self.pos >= self.buf.len()
        }

        fn varint(&mut self) -> Result<u64, String> {
            let mut result: u64 = 0;
            let mut shift = 0u32;
            loop {
                if shift >= 64 {
                    return Err("varint overflow".to_string());
                }
                let byte = *self
                    .buf
                    .get(self.pos)
                    .ok_or_else(|| "truncated varint".to_string())?;
                self.pos += 1;
                result |= u64::from(byte & 0x7f) << shift;
                if byte & 0x80 == 0 {
                    return Ok(result);
                }
                shift += 7;
            }
        }

        /// Returns (field number, wire type) of the next tag.
        fn tag(&mut self) -> Result<(u64, u64), String> {
            let key = self.varint()?;
            Ok((key >> 3, key & 0x7))
        }

        fn bytes(&mut self) -> Result<&'a [u8], String> {
            let length =
                usize::try_from(self.varint()?).map_err(|_| "length overflow".to_string())?;
            let end = self
                .pos
                .checked_add(length)
                .filter(|end| *end <= self.buf.len())
                .ok_or_else(|| "truncated length-delimited field".to_string())?;
            let slice = &self.buf[self.pos..end];
            self.pos = end;
            Ok(slice)
        }

        fn skip(&mut self, wire_type: u64) -> Result<(), String> {
            match wire_type {
                0 => {
                    self.varint()?;
                }
                1 => {
                    self.pos = self
                        .pos
                        .checked_add(8)
                        .filter(|end| *end <= self.buf.len())
                        .ok_or_else(|| "truncated 64-bit field".to_string())?;
                }
                2 => {
                    self.bytes()?;
                }
                5 => {
                    self.pos = self
                        .pos
                        .checked_add(4)
                        .filter(|end| *end <= self.buf.len())
                        .ok_or_else(|| "truncated 32-bit field".to_string())?;
                }
                other => return Err(format!("unsupported wire type {other}")),
            }
            Ok(())
        }
    }

    fn text(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes).into_owned()
    }

    /// Parse a `FileDescriptorSet` into its files.
    pub fn parse_file_descriptor_set(bytes: &[u8]) -> Result<Vec<File>, String> {
        let mut reader = Reader::new(bytes);
        let mut files = Vec::new();
        while !reader.done() {
            let (number, wire_type) = reader.tag()?;
            match (number, wire_type) {
                (1, 2) => files.push(parse_file(reader.bytes()?)?),
                _ => reader.skip(wire_type)?,
            }
        }
        Ok(files)
    }

    fn parse_file(bytes: &[u8]) -> Result<File, String> {
        let mut file = File {
            name: String::new(),
            messages: Vec::new(),
        };
        let mut reader = Reader::new(bytes);
        while !reader.done() {
            let (number, wire_type) = reader.tag()?;
            match (number, wire_type) {
                (1, 2) => file.name = text(reader.bytes()?),
                (4, 2) => file.messages.push(parse_message(reader.bytes()?)?),
                _ => reader.skip(wire_type)?,
            }
        }
        Ok(file)
    }

    fn parse_message(bytes: &[u8]) -> Result<Message, String> {
        let mut message = Message {
            name: String::new(),
            fields: Vec::new(),
            nested: Vec::new(),
            map_entry: false,
            reserved_ranges: Vec::new(),
            reserved_names: Vec::new(),
        };
        let mut reader = Reader::new(bytes);
        while !reader.done() {
            let (number, wire_type) = reader.tag()?;
            match (number, wire_type) {
                (1, 2) => message.name = text(reader.bytes()?),
                (2, 2) => message.fields.push(parse_field(reader.bytes()?)?),
                (3, 2) => message.nested.push(parse_message(reader.bytes()?)?),
                (7, 2) => message.map_entry = parse_map_entry(reader.bytes()?)?,
                (9, 2) => message
                    .reserved_ranges
                    .push(parse_reserved_range(reader.bytes()?)?),
                (10, 2) => message.reserved_names.push(text(reader.bytes()?)),
                _ => reader.skip(wire_type)?,
            }
        }
        Ok(message)
    }

    /// `MessageOptions.map_entry` (field 7, varint).
    fn parse_map_entry(bytes: &[u8]) -> Result<bool, String> {
        let mut reader = Reader::new(bytes);
        let mut map_entry = false;
        while !reader.done() {
            let (number, wire_type) = reader.tag()?;
            match (number, wire_type) {
                (7, 0) => map_entry = reader.varint()? != 0,
                _ => reader.skip(wire_type)?,
            }
        }
        Ok(map_entry)
    }

    fn parse_field(bytes: &[u8]) -> Result<Field, String> {
        let mut field = Field {
            name: String::new(),
            number: 0,
            label: 0,
            type_: 0,
            type_name: String::new(),
            proto3_optional: false,
        };
        let mut reader = Reader::new(bytes);
        while !reader.done() {
            let (number, wire_type) = reader.tag()?;
            match (number, wire_type) {
                (1, 2) => field.name = text(reader.bytes()?),
                (3, 0) => {
                    field.number = i64::try_from(reader.varint()?)
                        .map_err(|_| "field number overflow".to_string())?
                }
                (4, 0) => field.label = reader.varint()?,
                (5, 0) => field.type_ = reader.varint()?,
                (6, 2) => field.type_name = text(reader.bytes()?),
                (17, 0) => field.proto3_optional = reader.varint()? != 0,
                _ => reader.skip(wire_type)?,
            }
        }
        Ok(field)
    }

    /// `ReservedRange`: start (field 1) and end-exclusive (field 2).
    fn parse_reserved_range(bytes: &[u8]) -> Result<(i64, i64), String> {
        let mut reader = Reader::new(bytes);
        let mut range = (0i64, 0i64);
        while !reader.done() {
            let (number, wire_type) = reader.tag()?;
            match (number, wire_type) {
                (1, 0) => {
                    range.0 = i64::try_from(reader.varint()?)
                        .map_err(|_| "reserved range overflow".to_string())?
                }
                (2, 0) => {
                    range.1 = i64::try_from(reader.varint()?)
                        .map_err(|_| "reserved range overflow".to_string())?
                }
                _ => reader.skip(wire_type)?,
            }
        }
        Ok(range)
    }
}

/// `Label.repeated` in `FieldDescriptorProto`.
const LABEL_REPEATED: u64 = 3;
/// `Type.message` in `FieldDescriptorProto`.
const TYPE_MESSAGE: u64 = 11;
/// `Type.enum` in `FieldDescriptorProto`.
const TYPE_ENUM: u64 = 14;

fn scalar_type_name(type_: u64) -> Option<&'static str> {
    match type_ {
        1 => Some("double"),
        2 => Some("float"),
        3 => Some("int64"),
        4 => Some("uint64"),
        5 => Some("int32"),
        6 => Some("fixed64"),
        7 => Some("fixed32"),
        8 => Some("bool"),
        9 => Some("string"),
        10 => Some("group"),
        12 => Some("bytes"),
        13 => Some("uint32"),
        15 => Some("sfixed32"),
        16 => Some("sfixed64"),
        17 => Some("sint32"),
        18 => Some("sint64"),
        _ => None,
    }
}

/// The bare wire type name: the proto type name for scalars, the last segment
/// of `type_name` for message and enum fields.
fn field_type_name(field: &wire::Field) -> String {
    match field.type_ {
        TYPE_MESSAGE | TYPE_ENUM => field
            .type_name
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_string(),
        other => scalar_type_name(other).unwrap_or("unknown").to_string(),
    }
}

/// A repeated message field whose `type_name` resolves to a nested message
/// carrying `MessageOptions.map_entry` is a `map<K, V>` field.
fn map_entry_for<'m>(field: &wire::Field, message: &'m wire::Message) -> Option<&'m wire::Message> {
    if field.label != LABEL_REPEATED || field.type_ != TYPE_MESSAGE {
        return None;
    }
    let entry_name = field.type_name.rsplit('.').next()?;
    let entry = message
        .nested
        .iter()
        .find(|nested| nested.name == entry_name)?;
    entry.map_entry.then_some(entry)
}

fn field_cardinality(field: &wire::Field, message: &wire::Message) -> Cardinality {
    if map_entry_for(field, message).is_some() {
        Cardinality::Map
    } else if field.label == LABEL_REPEATED {
        Cardinality::Repeated
    } else if field.proto3_optional {
        Cardinality::Optional
    } else {
        Cardinality::Singular
    }
}

fn field_type(field: &wire::Field, message: &wire::Message) -> String {
    if let Some(entry) = map_entry_for(field, message) {
        let key = entry
            .fields
            .iter()
            .find(|field| field.number == 1)
            .map(field_type_name)
            .unwrap_or_default();
        let value = entry
            .fields
            .iter()
            .find(|field| field.number == 2)
            .map(field_type_name)
            .unwrap_or_default();
        return format!("map<{key},{value}>");
    }
    field_type_name(field)
}

/// Collect a message and every nested message beneath it, in order.
fn collect_messages<'a>(message: &'a wire::Message, out: &mut Vec<&'a wire::Message>) {
    out.push(message);
    for nested in &message.nested {
        collect_messages(nested, out);
    }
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

// ---------------------------------------------------------------------------
// Wire identity: the canonical field table pinned from source and descriptor
// ---------------------------------------------------------------------------

/// Pin (field, tag number) from the `.proto` text so the wire numbers stay
/// authoritative even where `protoc` is unavailable. The descriptor test
/// below pins the full tuple where the toolchain exists.
#[test]
fn source_field_numbers_match_the_canonical_wire_table() {
    let mut sources = Vec::new();
    for file in PROTO_FILES {
        sources.push(read_proto(file));
    }
    for (message, expected) in CANONICAL_WIRE_FIELDS {
        let body = sources
            .iter()
            .find_map(|source| block(source, "message", message))
            .unwrap_or_else(|| panic!("message {message} is not defined"));
        let declared = declarations(&body);
        assert_eq!(
            declared.len(),
            expected.len(),
            "message {message} must declare exactly {} fields",
            expected.len()
        );
        for ((name, number), want) in declared.iter().zip(expected.iter()) {
            assert_eq!(
                (name.as_str(), *number),
                (want.0, want.1),
                "message {message} field {name} must keep wire number {}, \
                 the canonical table says {}",
                number,
                want.1
            );
        }
    }
}

/// Pin the full wire tuple (name, tag number, cardinality, type) against the
/// compiled `FileDescriptorSet` — the authoritative wire shape — so a renamed
/// field, renumbered tag, changed cardinality, or changed type fails here.
/// Skipped gracefully when `protoc` is unavailable.
#[test]
fn descriptor_wire_fields_match_the_canonical_wire_table() {
    let Some(bytes) = compiled_descriptor_bytes() else {
        eprintln!("skipped: protoc is not available");
        return;
    };
    let files = wire::parse_file_descriptor_set(&bytes)
        .unwrap_or_else(|error| panic!("parse descriptor set: {error}"));
    let file_names: BTreeSet<&str> = files.iter().map(|file| file.name.as_str()).collect();
    assert_eq!(
        file_names,
        BTreeSet::from(PROTO_FILES),
        "the descriptor set must contain exactly the contract files"
    );
    let mut messages: BTreeMap<&str, &wire::Message> = BTreeMap::new();
    for file in &files {
        for message in &file.messages {
            assert!(
                !message.map_entry,
                "synthetic map entry {} leaked to top level of {}",
                message.name, file.name
            );
            assert!(
                messages.insert(message.name.as_str(), message).is_none(),
                "message {} is defined more than once",
                message.name
            );
        }
    }
    assert_eq!(
        messages.len(),
        CANONICAL_WIRE_FIELDS.len(),
        "the descriptor set must define exactly the canonical message set"
    );
    for (message, expected) in CANONICAL_WIRE_FIELDS {
        let found = messages
            .get(message)
            .unwrap_or_else(|| panic!("message {message} is missing from the descriptor set"));
        let mut actual: Vec<(&str, i64, Cardinality, String)> = found
            .fields
            .iter()
            .map(|field| {
                (
                    field.name.as_str(),
                    field.number,
                    field_cardinality(field, found),
                    field_type(field, found),
                )
            })
            .collect();
        let mut want: Vec<(&str, i64, Cardinality, String)> = expected
            .iter()
            .map(|(name, number, cardinality, type_)| {
                (*name, *number, *cardinality, type_.to_string())
            })
            .collect();
        actual.sort();
        want.sort();
        assert_eq!(
            actual, want,
            "message {message} wire fields drifted from the canonical table"
        );
    }
}

/// Forward-looking guard: field numbers stay unique and positive, and never
/// reuse a number inside a reserved range or a reserved name. Vacuous while
/// no message reserves anything, but it fails the moment a reserved range is
/// added and a field is silently placed inside it.
#[test]
fn descriptor_field_numbers_never_reuse_reserved_numbers_or_names() {
    let Some(bytes) = compiled_descriptor_bytes() else {
        eprintln!("skipped: protoc is not available");
        return;
    };
    let files = wire::parse_file_descriptor_set(&bytes)
        .unwrap_or_else(|error| panic!("parse descriptor set: {error}"));
    for file in &files {
        for message in &file.messages {
            let mut all = Vec::new();
            collect_messages(message, &mut all);
            for candidate in all {
                let mut seen = BTreeSet::new();
                for field in &candidate.fields {
                    assert!(
                        seen.insert(field.number),
                        "{} reuses field number {}",
                        candidate.name,
                        field.number
                    );
                    assert!(
                        field.number > 0,
                        "{} field {} has non-positive number {}",
                        candidate.name,
                        field.name,
                        field.number
                    );
                    for (start, end) in &candidate.reserved_ranges {
                        assert!(
                            field.number < *start || field.number >= *end,
                            "{} field {} = {} falls inside reserved range [{start}, {end})",
                            candidate.name,
                            field.name,
                            field.number
                        );
                    }
                    assert!(
                        !candidate.reserved_names.contains(&field.name),
                        "{} field {} reuses a reserved name",
                        candidate.name,
                        field.name
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Deterministic gRPC error projection (architecture doc §7.4)
// ---------------------------------------------------------------------------

/// The canonical Conflict-code projection: every `Category::Conflict` error
/// code in `src/application/errors.rs` maps to exactly one gRPC status.
/// `ALREADY_EXISTS` means uniqueness (the entity the operation would create
/// already exists); `FAILED_PRECONDITION` means state (the current state does
/// not permit the operation).
const CANONICAL_CONFLICT_PROJECTION: &[(&str, &str)] = &[
    ("repository_identity_conflict", "ALREADY_EXISTS"),
    ("project_slug_conflict_error", "ALREADY_EXISTS"),
    ("branch_already_exists_error", "ALREADY_EXISTS"),
    ("active_run_exists", "ALREADY_EXISTS"),
    ("chunk_conflict", "ALREADY_EXISTS"),
    ("branch_default_conflict_error", "FAILED_PRECONDITION"),
    ("branch_mismatch", "FAILED_PRECONDITION"),
    ("invalid_run_transition_error", "FAILED_PRECONDITION"),
    ("run_not_active_error", "FAILED_PRECONDITION"),
];

/// Parse the documented Conflict projection from the errors.proto header
/// comment block (everything before the `syntax` line). Returns code -> gRPC
/// status. The parser is deliberately strict: a `- ` item outside a status
/// section, a malformed code, or a duplicated code fails the parse instead of
/// silently producing a partial table.
fn documented_conflict_projection(source: &str) -> BTreeMap<String, String> {
    let mut projection = BTreeMap::new();
    let mut section: Option<&str> = None;
    for line in source.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("syntax") {
            break;
        }
        let comment = match trimmed.strip_prefix("//") {
            Some(comment) => comment.trim(),
            None => continue,
        };
        let rest = comment.strip_prefix("CONFLICT, ").unwrap_or(comment);
        let marker = rest
            .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
            .next()
            .unwrap_or_default();
        if marker == "ALREADY_EXISTS" || marker == "FAILED_PRECONDITION" {
            section = Some(marker);
            continue;
        }
        if let Some(item) = comment.strip_prefix("- ") {
            let section = section.unwrap_or_else(|| {
                panic!("documented projection has a `- {item}` item outside a status section")
            });
            assert!(
                !item.is_empty()
                    && item
                        .chars()
                        .all(|character| character.is_ascii_alphanumeric() || character == '_'),
                "documented projection item {item:?} is not a valid error code"
            );
            let previous = projection.insert(item.to_string(), section.to_string());
            assert!(
                previous.is_none(),
                "documented projection lists {item} twice"
            );
        }
    }
    projection
}

/// Collect the source spans of every `marker(` call, skipping string
/// literals so parentheses inside messages cannot confuse the matcher. The
/// span is the text between the call's parentheses.
fn call_spans(source: &str, marker: &str) -> Vec<String> {
    let mut spans = Vec::new();
    let bytes = source.as_bytes();
    let mut index = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    while index < bytes.len() {
        let character = source[index..].chars().next().expect("valid UTF-8");
        if in_string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
            }
            index += character.len_utf8();
            continue;
        }
        if character == '"' {
            in_string = true;
            index += character.len_utf8();
            continue;
        }
        if source[index..].starts_with(marker) {
            let open = index + marker.len() - 1;
            let mut depth = 0usize;
            let mut end = None;
            let mut cursor = open;
            let mut nested_string = false;
            let mut nested_escaped = false;
            while cursor < bytes.len() {
                let nested = source[cursor..].chars().next().expect("valid UTF-8");
                if nested_string {
                    if nested_escaped {
                        nested_escaped = false;
                    } else if nested == '\\' {
                        nested_escaped = true;
                    } else if nested == '"' {
                        nested_string = false;
                    }
                } else if nested == '"' {
                    nested_string = true;
                } else if nested == '(' {
                    depth += 1;
                } else if nested == ')' {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(cursor);
                        break;
                    }
                }
                cursor += nested.len_utf8();
            }
            let end = end.expect("unterminated call in application error source");
            spans.push(source[open + 1..end].to_string());
            index = end + 1;
            continue;
        }
        index += character.len_utf8();
    }
    spans
}

/// The stable error code: the first string literal in the call span.
fn extract_code(span: &str) -> String {
    let open = span
        .find('"')
        .expect("constructor call without a code literal");
    let rest = &span[open + 1..];
    let close = rest.find('"').expect("unterminated code literal");
    rest[..close].to_string()
}

/// The failure category: the last `Category::` token in the call span (the
/// category is always the final argument of every constructor).
fn extract_category(span: &str) -> String {
    let position = span
        .rfind("Category::")
        .expect("constructor call without a category");
    let rest = &span[position + "Category::".len()..];
    let end = rest
        .find(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .unwrap_or(rest.len());
    rest[..end].to_string()
}

/// Every (code -> category) pair the application error vocabulary constructs,
/// read from `src/application/errors.rs`. Duplicate codes fail the scan.
fn application_error_codes(source: &str) -> BTreeMap<String, String> {
    let mut codes = BTreeMap::new();
    let spans = call_spans(source, "Self::new(")
        .into_iter()
        .chain(call_spans(source, "AppError::new("));
    for span in spans {
        let code = extract_code(&span);
        let category = extract_category(&span);
        let previous = codes.insert(code.clone(), category);
        assert!(previous.is_none(), "error code {code} is constructed twice");
    }
    codes
}

/// The errors.proto header must document the canonical deterministic
/// projection exactly, and must not keep the ambiguous "or" formulation.
#[test]
fn errors_proto_documents_the_deterministic_conflict_projection() {
    let source = read_proto("code_memory/v1/errors.proto");
    let documented = documented_conflict_projection(&source);
    let expected: BTreeMap<String, String> = CANONICAL_CONFLICT_PROJECTION
        .iter()
        .map(|(code, status)| ((*code).to_string(), (*status).to_string()))
        .collect();
    assert_eq!(
        documented, expected,
        "errors.proto header must document exactly the canonical Conflict projection"
    );
    assert!(
        !source.contains("ALREADY_EXISTS or FAILED_PRECONDITION"),
        "the ambiguous 'ALREADY_EXISTS or FAILED_PRECONDITION' formulation must stay removed"
    );
}

/// Every `Category::Conflict` code in the application vocabulary must appear
/// in the projection exactly once, and the projection must not name a code
/// the vocabulary does not construct.
#[test]
fn every_conflict_error_code_has_exactly_one_grpc_status() {
    let source = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/application/errors.rs"),
    )
    .expect("read src/application/errors.rs");
    let codes = application_error_codes(&source);
    let conflicts: BTreeSet<&str> = codes
        .iter()
        .filter(|(_, category)| category.as_str() == "Conflict")
        .map(|(code, _)| code.as_str())
        .collect();
    let projected: BTreeSet<&str> = CANONICAL_CONFLICT_PROJECTION
        .iter()
        .map(|(code, _)| *code)
        .collect();
    assert_eq!(
        conflicts, projected,
        "Conflict codes in application vocabulary and projection table must match exactly"
    );
    assert_eq!(
        conflicts.len(),
        CANONICAL_CONFLICT_PROJECTION.len(),
        "each Conflict code maps to exactly one gRPC status"
    );
    for (code, status) in CANONICAL_CONFLICT_PROJECTION {
        assert!(
            *status == "ALREADY_EXISTS" || *status == "FAILED_PRECONDITION",
            "{code} projects to {status}, which is not a Conflict projection target"
        );
    }
    assert!(
        !codes.is_empty(),
        "application error vocabulary must not be empty"
    );
}
