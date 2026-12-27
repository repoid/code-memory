//! Transport adapters over the shared application layer (PD-27).
//!
//! Each transport is a thin binding: it parses wire input into application
//! types, calls [`code_memory_rs::application::ApplicationService`], and
//! projects results onto the wire. Business logic lives in the application
//! layer, never here, so adding a transport never touches domain behavior.

pub mod grpc;
pub mod lifecycle;
pub mod rest;
