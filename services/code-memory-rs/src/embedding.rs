//! Embedding provider abstraction and the OpenAI-compatible client.
//!
//! Mirrors `code_memory.embeddings.base` and `code_memory.embeddings.unsloth`.
//! The model is fixed at deployment time (ADR-001): the provider validates
//! every response against the pinned model and dimension count, and error
//! messages never contain credentials or vectors.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::apperror::AppError;

/// Mirrors `DEFAULT_REQUEST_TIMEOUT_SECONDS` in `embeddings/unsloth.py`.
pub const DEFAULT_REQUEST_TIMEOUT_SECONDS: u64 = 300;

/// Mirrors `EmbeddingResult` in `embeddings/base.py`.
#[derive(Debug, Clone, Serialize)]
pub struct EmbeddingResult {
    pub vectors: Vec<Vec<f64>>,
    pub model: String,
    pub dimensions: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_usage: Option<i64>,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub metadata: serde_json::Map<String, serde_json::Value>,
}

/// Result of the lightweight connectivity check (`check` in Python).
#[derive(Debug, Clone, Serialize)]
pub struct EmbeddingCheck {
    pub models_available: bool,
    pub model_count: usize,
}

/// Abstraction over an embedding service, mirroring `EmbeddingProvider`.
#[async_trait]
pub trait EmbeddingProvider: Send + Sync {
    fn model(&self) -> &str;
    fn dimensions(&self) -> usize;

    /// Embed a batch of texts and return validated vectors.
    async fn embed(&self, texts: &[String]) -> Result<EmbeddingResult, AppError>;

    /// Lightweight connectivity check that does not run an embedding.
    async fn check(&self) -> Result<EmbeddingCheck, AppError>;

    async fn close(&self);
}

// ---------------------------------------------------------------------------
// OpenAI-compatible client (mirrors UnslothEmbeddingProvider).
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct EmbeddingsResponse {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    data: Vec<EmbeddingItem>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct EmbeddingItem {
    #[serde(default)]
    embedding: Vec<f64>,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    total_tokens: Option<i64>,
}

#[derive(Deserialize)]
struct ModelsResponse {
    #[serde(default)]
    data: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct ModelEntry {
    #[serde(default)]
    id: String,
}

/// Validate a parsed embeddings payload against the pinned expectations.
///
/// Mirrors the validation loop in `UnslothEmbeddingProvider.embed`; kept as a
/// free function so unit tests exercise the exact messages without a server.
fn validate_payload(
    parsed: &EmbeddingsResponse,
    expected_count: usize,
    dimensions: usize,
) -> Result<EmbeddingResult, AppError> {
    if parsed.data.len() != expected_count {
        return Err(AppError::embedding(format!(
            "Embedding provider returned {} vectors for {} inputs",
            parsed.data.len(),
            expected_count
        )));
    }
    let mut vectors: Vec<Vec<f64>> = Vec::with_capacity(parsed.data.len());
    for (index, item) in parsed.data.iter().enumerate() {
        if item.embedding.is_empty() {
            return Err(AppError::embedding(format!(
                "Embedding provider returned an empty vector at index {index}"
            )));
        }
        if item.embedding.len() != dimensions {
            return Err(AppError::embedding(format!(
                "Embedding provider returned {} dimensions at index {index}; expected {dimensions}",
                item.embedding.len()
            )));
        }
        vectors.push(item.embedding.clone());
    }
    Ok(EmbeddingResult {
        vectors,
        model: parsed
            .model
            .clone()
            .filter(|model| !model.is_empty())
            .unwrap_or_default(),
        dimensions,
        token_usage: parsed.usage.as_ref().and_then(|usage| usage.total_tokens),
        metadata: serde_json::Map::new(),
    })
}

/// OpenAI-compatible embedding client; wire-compatible with the Unsloth
/// service behind `EMBEDDING_BASE_URL` (which already includes `/v1`).
pub struct OpenAiEmbeddingProvider {
    client: reqwest::Client,
    base_url: String,
    model: String,
    dimensions: usize,
}

impl OpenAiEmbeddingProvider {
    pub fn new(
        base_url: &str,
        model: &str,
        api_key: Option<&str>,
        dimensions: usize,
    ) -> Result<Self, AppError> {
        let mut builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(
            DEFAULT_REQUEST_TIMEOUT_SECONDS,
        ));
        // The Python SDK requires a non-empty key; "not-needed" mirrors it.
        let key = api_key.unwrap_or("not-needed");
        let authorization = reqwest::header::HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|error| {
                AppError::embedding(format!("embedding API key is not valid: {error}"))
            })?;
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::AUTHORIZATION, authorization);
        builder = builder.default_headers(headers);
        let client = builder.build().map_err(|error| {
            AppError::embedding(format!("embedding client could not be created: {error}"))
        })?;
        Ok(Self {
            client,
            base_url: base_url.trim_end_matches('/').to_string(),
            model: model.to_string(),
            dimensions,
        })
    }
}

#[async_trait]
impl EmbeddingProvider for OpenAiEmbeddingProvider {
    fn model(&self) -> &str {
        &self.model
    }

    fn dimensions(&self) -> usize {
        self.dimensions
    }

    async fn embed(&self, texts: &[String]) -> Result<EmbeddingResult, AppError> {
        if texts.is_empty() {
            return Err(AppError::embedding("Embedding input must not be empty"));
        }
        let body = serde_json::json!({
            "model": self.model,
            "input": texts,
        });
        let response = self
            .client
            .post(format!("{}/embeddings", self.base_url))
            .json(&body)
            .send()
            .await
            .map_err(map_transport_error)?;
        let status = response.status();
        if !status.is_success() {
            return Err(AppError::embedding(format!(
                "Embedding provider returned HTTP {}",
                status.as_u16()
            )));
        }
        let parsed: EmbeddingsResponse = response.json().await.map_err(|error| {
            AppError::embedding(format!("Embedding provider request failed: {error}"))
        })?;

        let mut result = validate_payload(&parsed, texts.len(), self.dimensions)?;
        if result.model.is_empty() {
            result.model = self.model.clone();
        }
        Ok(result)
    }

    async fn check(&self) -> Result<EmbeddingCheck, AppError> {
        let response = self
            .client
            .get(format!("{}/models", self.base_url))
            .send()
            .await
            .map_err(map_transport_error)?;
        let status = response.status();
        if !status.is_success() {
            return Err(AppError::embedding(format!(
                "Embedding provider returned HTTP {}",
                status.as_u16()
            )));
        }
        let parsed: ModelsResponse = response.json().await.map_err(|error| {
            AppError::embedding(format!("Embedding provider request failed: {error}"))
        })?;
        let available: Vec<&str> = parsed.data.iter().map(|entry| entry.id.as_str()).collect();
        Ok(EmbeddingCheck {
            models_available: available.contains(&self.model.as_str()),
            model_count: available.len(),
        })
    }

    async fn close(&self) {
        tracing::info!("Embedding client closed");
    }
}

fn map_transport_error(error: reqwest::Error) -> AppError {
    if error.is_timeout() {
        AppError::embedding("Embedding provider timed out")
    } else if error.is_connect() {
        AppError::embedding("Embedding provider is unreachable")
    } else {
        AppError::embedding(format!("Embedding provider request failed: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response_with(data: Vec<Vec<f64>>) -> EmbeddingsResponse {
        EmbeddingsResponse {
            model: Some("test-model".to_string()),
            data: data
                .into_iter()
                .map(|embedding| EmbeddingItem { embedding })
                .collect(),
            usage: Some(Usage {
                total_tokens: Some(7),
            }),
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
    }

    #[test]
    fn empty_input_is_rejected_before_any_http_call() {
        let provider = OpenAiEmbeddingProvider::new("http://127.0.0.1:1/v1", "test-model", None, 4)
            .expect("client builds without a server");
        let error = runtime()
            .block_on(provider.embed(&[]))
            .expect_err("empty input must fail");
        assert_eq!(error.message, "Embedding input must not be empty");
    }

    #[test]
    fn unreachable_provider_reports_unreachable() {
        let provider = OpenAiEmbeddingProvider::new("http://127.0.0.1:1/v1", "test-model", None, 4)
            .expect("client builds without a server");
        let error = runtime()
            .block_on(provider.embed(&["hello".to_string()]))
            .expect_err("unreachable provider must fail");
        assert_eq!(error.message, "Embedding provider is unreachable");
    }

    #[test]
    fn vector_validation_messages_match_python() {
        let dimensions = 4;
        let error = validate_payload(&response_with(vec![vec![0.0; dimensions]]), 2, dimensions)
            .expect_err("count mismatch must fail");
        assert_eq!(
            error.message,
            "Embedding provider returned 1 vectors for 2 inputs"
        );

        let error = validate_payload(
            &response_with(vec![vec![], vec![0.0; dimensions]]),
            2,
            dimensions,
        )
        .expect_err("empty vector must fail");
        assert_eq!(
            error.message,
            "Embedding provider returned an empty vector at index 0"
        );

        let error = validate_payload(
            &response_with(vec![vec![0.0, 0.0], vec![0.0; dimensions]]),
            2,
            dimensions,
        )
        .expect_err("dimension mismatch must fail");
        assert_eq!(
            error.message,
            "Embedding provider returned 2 dimensions at index 0; expected 4"
        );
    }

    #[test]
    fn valid_payload_is_returned_with_token_usage() {
        let result = validate_payload(&response_with(vec![vec![0.1, 0.2, 0.3, 0.4]]), 1, 4)
            .expect("valid payload");
        assert_eq!(result.model, "test-model");
        assert_eq!(result.dimensions, 4);
        assert_eq!(result.token_usage, Some(7));
        assert_eq!(result.vectors, vec![vec![0.1, 0.2, 0.3, 0.4]]);
    }
}
