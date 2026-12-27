//! REST error rendering: the HTTP status mapping and the structured error body.
//!
//! The error taxonomy itself is transport independent and lives in the
//! application layer ([`crate::application::errors`]); this module owns the
//! REST transport's projection of a category onto an HTTP status, and keeps
//! the wire body contract stable: `{"status","error_code","message"}` with
//! category-safe messages that never carry credentials or driver text.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::application::errors::{AppError, Category};

impl Category {
    /// The HTTP status a category maps to on the REST transport.
    pub fn http_status(&self) -> StatusCode {
        match self {
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Conflict => StatusCode::CONFLICT,
            Self::InvalidInput => StatusCode::UNPROCESSABLE_ENTITY,
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.category.http_status();
        let body = json!({
            "status": "error",
            "error_code": self.code,
            "message": self.message,
        });
        (status, axum::Json(body)).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn rendered(error: &AppError) -> (u16, serde_json::Value) {
        let response = error.clone().into_response();
        let status = response.status().as_u16();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let value: serde_json::Value = serde_json::from_slice(&bytes).expect("json body");
        (status, value)
    }

    #[tokio::test]
    async fn every_category_keeps_its_status_and_body_contract() {
        let cases: [(AppError, u16, &str); 5] = [
            (
                AppError::project_not_found("p"),
                404,
                "project_not_found_error",
            ),
            (
                AppError::repository_identity_conflict("k"),
                409,
                "repository_identity_conflict",
            ),
            (AppError::tool_input("bad"), 422, "tool_input_error"),
            (AppError::vector_query("down"), 503, "vector_query_error"),
            (AppError::registry_error("boom"), 500, "registry_error"),
        ];
        for (error, status, code) in cases {
            let message = error.message.clone();
            let (actual_status, body) = rendered(&error).await;
            assert_eq!(actual_status, status, "category {:?}", error.category);
            assert_eq!(body["status"], json!("error"));
            assert_eq!(body["error_code"], json!(code));
            assert_eq!(body["message"], json!(message));
        }
    }
}
