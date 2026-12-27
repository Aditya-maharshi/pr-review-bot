import hashlib
import json
import math
import os
from collections.abc import Sequence
from typing import Protocol

from pydantic import BaseModel


class LLMResponse(BaseModel):
    text: str
    input_tokens: int
    output_tokens: int


class LLMClient(Protocol):
    def complete(self, *, system_prompt: str, user_prompt: str, model: str) -> LLMResponse: ...


class Embedder(Protocol):
    def embed(self, texts: Sequence[str], *, model: str) -> list[list[float]]: ...


def get_review_model() -> str:
    return os.environ.get("LLM_REVIEW_MODEL") or "fake-review-model"


def get_verify_model() -> str:
    return os.environ.get("LLM_VERIFY_MODEL") or "fake-verify-model"


def get_embedding_model() -> str:
    return os.environ.get("EMBEDDING_MODEL") or "fake-embed-model"


class FakeLLM:
    """Deterministic in-memory LLM for tests and offline M0 scaffolding."""

    def __init__(
        self,
        responses: Sequence[str | Exception] | None = None,
    ) -> None:
        self._responses: list[str | Exception] = list(responses) if responses is not None else []
        self.calls: list[dict[str, str]] = []

    def complete(self, *, system_prompt: str, user_prompt: str, model: str) -> LLMResponse:
        self.calls.append(
            {
                "system_prompt": system_prompt,
                "user_prompt": user_prompt,
                "model": model,
            }
        )
        if self._responses:
            item = self._responses.pop(0)
            if isinstance(item, Exception):
                raise item
            text = item
        else:
            text = json.dumps({"findings": []})

        input_tokens = max(1, (len(system_prompt) + len(user_prompt)) // 4)
        output_tokens = max(1, len(text) // 4)
        return LLMResponse(
            text=text,
            input_tokens=input_tokens,
            output_tokens=output_tokens,
        )


class FakeEmbedder:
    """Deterministic hash-based embedder returning unit-normalized vectors."""

    def __init__(self, dimension: int = 1536) -> None:
        self.dimension = dimension
        self.calls: list[list[str]] = []

    def embed(self, texts: Sequence[str], *, model: str) -> list[list[float]]:
        self.calls.append(list(texts))
        return [self._vector_for(text, model) for text in texts]

    def _vector_for(self, text: str, model: str) -> list[float]:
        values: list[float] = []
        seed = f"{model}:{text}".encode()
        counter = 0
        while len(values) < self.dimension:
            digest = hashlib.sha256(seed + counter.to_bytes(4, "big")).digest()
            for i in range(0, len(digest), 4):
                if len(values) >= self.dimension:
                    break
                raw = int.from_bytes(digest[i : i + 4], "big")
                values.append((raw / 0xFFFFFFFF) * 2.0 - 1.0)
            counter += 1

        norm = math.sqrt(sum(v * v for v in values)) or 1.0
        return [v / norm for v in values]
