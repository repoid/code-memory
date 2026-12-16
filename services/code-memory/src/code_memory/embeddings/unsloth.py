import logging

import openai
from openai import AsyncOpenAI

from code_memory.embeddings.base import EmbeddingProvider, EmbeddingResult

logger = logging.getLogger(__name__)

DEFAULT_REQUEST_TIMEOUT_SECONDS = 60.0


class EmbeddingError(RuntimeError):
    """Raised for embedding failures; message never contains credentials or vectors."""


class UnslothEmbeddingProvider(EmbeddingProvider):
    def __init__(
        self,
        base_url: str,
        model: str,
        api_key: str | None = None,
        dimensions: int = 1024,
        timeout_seconds: float = DEFAULT_REQUEST_TIMEOUT_SECONDS,
    ) -> None:
        self._model = model
        self._dimensions = dimensions
        self._client = AsyncOpenAI(
            base_url=base_url,
            api_key=api_key or "not-needed",
            timeout=timeout_seconds,
            max_retries=0,
        )

    @property
    def model(self) -> str:
        return self._model

    @property
    def dimensions(self) -> int:
        return self._dimensions

    async def embed(self, texts: list[str]) -> EmbeddingResult:
        if not texts:
            raise EmbeddingError("Embedding input must not be empty")
        try:
            response = await self._client.embeddings.create(
                model=self._model,
                input=texts,
            )
        except openai.APITimeoutError:
            raise EmbeddingError("Embedding provider timed out") from None
        except openai.APIConnectionError:
            raise EmbeddingError("Embedding provider is unreachable") from None
        except openai.APIStatusError as exc:
            raise EmbeddingError(
                f"Embedding provider returned HTTP {exc.status_code}"
            ) from None
        except openai.APIError:
            raise EmbeddingError("Embedding provider request failed") from None

        if len(response.data) != len(texts):
            raise EmbeddingError(
                f"Embedding provider returned {len(response.data)} vectors "
                f"for {len(texts)} inputs"
            )

        vectors: list[list[float]] = []
        for index, item in enumerate(response.data):
            vector = item.embedding
            if not vector:
                raise EmbeddingError(f"Embedding provider returned an empty vector at index {index}")
            if len(vector) != self._dimensions:
                raise EmbeddingError(
                    f"Embedding provider returned {len(vector)} dimensions at index "
                    f"{index}; expected {self._dimensions}"
                )
            vectors.append(list(vector))

        usage = getattr(response.usage, "total_tokens", None)
        return EmbeddingResult(
            vectors=vectors,
            model=response.model or self._model,
            dimensions=self._dimensions,
            token_usage=usage,
        )

    async def check(self) -> dict[str, object]:
        """Connectivity check via the authenticated model list endpoint.

        This does not run an embedding and does not load the model.
        """
        try:
            models_page = await self._client.models.list()
        except openai.APITimeoutError:
            raise EmbeddingError("Embedding provider timed out") from None
        except openai.APIConnectionError:
            raise EmbeddingError("Embedding provider is unreachable") from None
        except openai.APIStatusError as exc:
            raise EmbeddingError(
                f"Embedding provider returned HTTP {exc.status_code}"
            ) from None
        except openai.APIError:
            raise EmbeddingError("Embedding provider request failed") from None

        available = [model.id for model in models_page.data]
        return {
            "models_available": self._model in available,
            "model_count": len(available),
        }

    async def close(self) -> None:
        await self._client.close()
        logger.info("Embedding client closed")