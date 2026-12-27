//! gRPC error mapping: deterministic status codes and the structured detail.
//!
//! The taxonomy itself is transport independent and lives in the application
//! layer ([`crate::application::errors`]); this module owns the gRPC
//! transport's projection of a category onto a status code, per the canonical
//! mapping pinned in `proto/code_memory/v1/errors.proto` and in the
//! architecture document §7.4:
//!
//! | Category      | gRPC status        |
//! |---------------|--------------------|
//! | NotFound      | NOT_FOUND          |
//! | InvalidInput  | INVALID_ARGUMENT   |
//! | Unavailable   | UNAVAILABLE        |
//! | Internal      | INTERNAL           |
//! | Conflict      | split by code, see below |
//!
//! Conflict is the one category without a single status: uniqueness
//! conflicts map to ALREADY_EXISTS and state conflicts map to
//! FAILED_PRECONDITION, keyed on the stable application error code. Any
//! Conflict code outside the two pinned lists maps to INTERNAL (fail closed).
//!
//! # Status detail carrier
//!
//! Every mapped status carries a serialized
//! [`google.protobuf.Any`](https://protobuf.dev/overview/) wrapping a
//! [`ErrorDetail`](super::pb::ErrorDetail) with `type_url`
//! `type.googleapis.com/code_memory.v1.ErrorDetail`. This follows
//! `errors.proto`, which names `google.protobuf.Any` as the carrier a Tonic
//! runtime binds to status details. It deliberately does not use the common
//! `google.rpc.Status` envelope (which itself nests the `Any`), because that
//! would require importing `google/rpc/status.proto` — forbidden by the
//! contract's "no imports escape the code_memory/v1 package" test — and
//! because the payload is already fully specified in the canonical contract.
//! Clients decode with `Any::decode(status.details())`, verify the `type_url`,
//! then decode the inner `ErrorDetail`; a status without a decodable
//! `ErrorDetail` detail is treated as an opaque transport error.

use bytes::Bytes;
use prost::Message;

use crate::application::errors::{AppError, Category};

use super::pb::{ErrorCategory, ErrorDetail};

/// The `type_url` of the [`ErrorDetail`] carried in status details.
pub const ERROR_DETAIL_TYPE_URL: &str = "type.googleapis.com/code_memory.v1.ErrorDetail";

/// Conflict codes that mean "the thing already exists": ALREADY_EXISTS.
const ALREADY_EXISTS_CODES: &[&str] = &[
    "repository_identity_conflict",
    "project_slug_conflict_error",
    "branch_already_exists_error",
    "active_run_exists",
    "chunk_conflict",
];

/// Conflict codes that mean "the state does not allow it": FAILED_PRECONDITION.
const FAILED_PRECONDITION_CODES: &[&str] = &[
    "branch_default_conflict_error",
    "branch_mismatch",
    "invalid_run_transition_error",
    "run_not_active_error",
];

impl Category {
    /// The base gRPC status a category maps to on the gRPC transport.
    ///
    /// Conflict resolves through [`conflict_code`]; this method exists so the
    /// projection has one home per transport, mirroring REST's `http_status`.
    fn grpc_code(&self) -> tonic::Code {
        match self {
            Self::NotFound => tonic::Code::NotFound,
            Self::Conflict => tonic::Code::Internal,
            Self::InvalidInput => tonic::Code::InvalidArgument,
            Self::Unavailable => tonic::Code::Unavailable,
            Self::Internal => tonic::Code::Internal,
        }
    }
}

/// The gRPC status a Conflict-category error maps to, keyed on its stable
/// application error code. Unknown Conflict codes fail closed to INTERNAL.
fn conflict_code(error_code: &str) -> tonic::Code {
    if ALREADY_EXISTS_CODES.contains(&error_code) {
        tonic::Code::AlreadyExists
    } else if FAILED_PRECONDITION_CODES.contains(&error_code) {
        tonic::Code::FailedPrecondition
    } else {
        tonic::Code::Internal
    }
}

/// The [`ErrorCategory`] a category projects to on the wire.
fn category_to_proto(category: &Category) -> i32 {
    match category {
        Category::NotFound => ErrorCategory::NotFound as i32,
        Category::Conflict => ErrorCategory::Conflict as i32,
        Category::InvalidInput => ErrorCategory::InvalidInput as i32,
        Category::Unavailable => ErrorCategory::Unavailable as i32,
        Category::Internal => ErrorCategory::Internal as i32,
    }
}

impl From<AppError> for tonic::Status {
    fn from(error: AppError) -> Self {
        let code = match error.category {
            Category::Conflict => conflict_code(error.code),
            category => category.grpc_code(),
        };
        let detail = ErrorDetail {
            error_code: error.code.to_string(),
            message: error.message.clone(),
            category: category_to_proto(&error.category),
        };
        let carrier = prost_types::Any {
            type_url: ERROR_DETAIL_TYPE_URL.to_string(),
            value: detail.encode_to_vec(),
        };
        Self::with_details(code, error.message, Bytes::from(carrier.encode_to_vec()))
    }
}

/// Decode the [`ErrorDetail`] a status carries, when it carries one.
///
/// Returns `None` when the details are empty, are not a decodable `Any`, or
/// carry a different `type_url`; callers treat that as an opaque transport
/// error rather than inventing an application error code.
pub fn error_detail_from_status(status: &tonic::Status) -> Option<ErrorDetail> {
    let details = status.details();
    if details.is_empty() {
        return None;
    }
    let carrier = prost_types::Any::decode(details).ok()?;
    if carrier.type_url != ERROR_DETAIL_TYPE_URL {
        return None;
    }
    ErrorDetail::decode(carrier.value.as_slice()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_category_keeps_its_status_and_detail_contract() {
        let cases: [(AppError, tonic::Code, &str); 5] = [
            (
                AppError::project_not_found("p"),
                tonic::Code::NotFound,
                "project_not_found_error",
            ),
            (
                AppError::repository_identity_conflict("k"),
                tonic::Code::AlreadyExists,
                "repository_identity_conflict",
            ),
            (
                AppError::tool_input("bad"),
                tonic::Code::InvalidArgument,
                "tool_input_error",
            ),
            (
                AppError::vector_query("down"),
                tonic::Code::Unavailable,
                "vector_query_error",
            ),
            (
                AppError::registry_error("boom"),
                tonic::Code::Internal,
                "registry_error",
            ),
        ];
        for (error, code, expected_code) in cases {
            let message = error.message.clone();
            let category = error.category;
            let status: tonic::Status = error.into();
            assert_eq!(status.code(), code, "category {:?}", category);
            assert_eq!(status.message(), message);
            let detail = error_detail_from_status(&status).expect("ErrorDetail");
            assert_eq!(detail.error_code, expected_code);
            assert_eq!(detail.message, message);
        }
    }

    #[test]
    fn already_exists_codes_map_to_already_exists() {
        for error in [
            AppError::repository_identity_conflict("k"),
            AppError::project_slug_conflict("demo"),
            AppError::branch_already_exists("main"),
            AppError::active_run_exists("repo", "branch"),
            AppError::chunk_conflict("duplicate"),
        ] {
            let status: tonic::Status = error.into();
            assert_eq!(
                status.code(),
                tonic::Code::AlreadyExists,
                "{}",
                status.message()
            );
        }
    }

    #[test]
    fn failed_precondition_codes_map_to_failed_precondition() {
        for error in [
            AppError::branch_default_conflict(),
            AppError::branch_mismatch("main", "dev"),
            AppError::invalid_run_transition("queued", "done"),
            AppError::run_not_active("run", "queued"),
        ] {
            let status: tonic::Status = error.into();
            assert_eq!(
                status.code(),
                tonic::Code::FailedPrecondition,
                "{}",
                status.message()
            );
        }
    }

    #[test]
    fn unknown_conflict_code_fails_closed_to_internal_but_keeps_the_faithful_detail() {
        let error = AppError {
            code: "some_new_conflict_code",
            message: "unpinned conflict".to_string(),
            category: Category::Conflict,
        };
        let status: tonic::Status = error.into();
        assert_eq!(status.code(), tonic::Code::Internal);
        let detail = error_detail_from_status(&status).expect("ErrorDetail");
        assert_eq!(detail.error_code, "some_new_conflict_code");
        assert_eq!(detail.category, ErrorCategory::Conflict as i32);
    }

    #[test]
    fn detail_carrier_round_trips_through_a_google_protobuf_any() {
        let status: tonic::Status = AppError::project_slug_conflict("demo").into();
        let carrier = prost_types::Any::decode(status.details()).expect("Any");
        assert_eq!(carrier.type_url, ERROR_DETAIL_TYPE_URL);
        let detail = ErrorDetail::decode(carrier.value.as_slice()).expect("ErrorDetail");
        assert_eq!(detail.error_code, "project_slug_conflict_error");
        assert_eq!(detail.category, ErrorCategory::Conflict as i32);
    }

    #[test]
    fn statuses_without_a_decodable_error_detail_stay_opaque() {
        assert!(error_detail_from_status(&tonic::Status::internal("boom")).is_none());

        let foreign = prost_types::Any {
            type_url: "type.googleapis.com/google.rpc.Status".to_string(),
            value: vec![0x08, 0x01],
        };
        let status = tonic::Status::with_details(
            tonic::Code::Internal,
            "boom",
            Bytes::from(foreign.encode_to_vec()),
        );
        assert!(error_detail_from_status(&status).is_none());
    }
}
