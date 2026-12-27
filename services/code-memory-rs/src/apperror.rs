//! Compatibility re-export of the application error taxonomy.
//!
//! The error type and its category taxonomy are transport independent and live
//! in [`crate::application::errors`]. This module re-exports them so existing
//! imports keep resolving; the transport-specific status mapping lives in
//! [`crate::transport::rest::errors`].

pub use crate::application::errors::{AppError, Category};
