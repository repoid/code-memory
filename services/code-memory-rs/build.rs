//! Build script: compile the versioned `code_memory.v1` Protobuf contract.
//!
//! All three proto files declare `package code_memory.v1`, so they merge into a
//! single generated module addressed by `tonic::include_proto!("code_memory.v1")`
//! in the gRPC transport. Server and client stubs are both generated so the
//! transport can serve the service and tests can drive it in-process.

fn main() -> std::io::Result<()> {
    tonic_prost_build::configure()
        .build_server(true)
        .build_client(true)
        .compile_protos(
            &[
                "proto/code_memory/v1/code_memory.proto",
                "proto/code_memory/v1/messages.proto",
                "proto/code_memory/v1/errors.proto",
            ],
            &["proto"],
        )
}
