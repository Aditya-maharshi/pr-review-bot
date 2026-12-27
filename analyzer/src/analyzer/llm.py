import hashlib
import json
import math
import os
from collections.abc import Sequence
from typing import Protocol

import httpx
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


class OpenAICompatibleLLM:
    """Minimal HTTP LLM client for OpenAI-compatible chat completions endpoints."""

    def __init__(
        self,
        *,
        api_key: str,
        base_url: str = "https://api.openai.com/v1",
        timeout_seconds: float = 60.0,
    ) -> None:
        if not api_key:
            raise ValueError("LLM_API_KEY must be set to use OpenAICompatibleLLM")
        self._api_key = api_key
        self._base_url = base_url.rstrip("/")
        self._timeout = timeout_seconds

    @classmethod
    def from_env(cls) -> "OpenAICompatibleLLM":
        api_key = os.environ.get("LLM_API_KEY", "")
        base_url = os.environ.get("LLM_BASE_URL") or "https://api.openai.com/v1"
        return cls(api_key=api_key, base_url=base_url)

    def complete(self, *, system_prompt: str, user_prompt: str, model: str) -> LLMResponse:
        url = f"{self._base_url}/chat/completions"
        headers = {
            "Authorization": f"Bearer {self._api_key}",
            "Content-Type": "application/json",
        }
        payload = {
            "model": model,
            "temperature": 0,
            "messages": [
                {"role": "system", "content": system_prompt},
                {"role": "user", "content": user_prompt},
            ],
        }
        with httpx.Client(timeout=self._timeout) as client:
            resp = client.post(url, headers=headers, json=payload)
            resp.raise_for_status()
            data = resp.json()

        choices = data.get("choices") or []
        if not choices:
            raise RuntimeError("LLM response contained no choices")
        text = str(choices[0].get("message", {}).get("content", ""))
        usage = data.get("usage") or {}
        return LLMResponse(
            text=text,
            input_tokens=int(usage.get("prompt_tokens", 0)),
            output_tokens=int(usage.get("completion_tokens", 0)),
        )


class OpenAICompatibleEmbedder:
    """Minimal HTTP embedder for OpenAI-compatible /embeddings endpoints."""

    def __init__(
        self,
        *,
        api_key: str,
        base_url: str = "https://api.openai.com/v1",
        timeout_seconds: float = 60.0,
    ) -> None:
        if not api_key:
            raise ValueError("LLM_API_KEY must be set to use OpenAICompatibleEmbedder")
        self._api_key = api_key
        self._base_url = base_url.rstrip("/")
        self._timeout = timeout_seconds

    @classmethod
    def from_env(cls) -> "OpenAICompatibleEmbedder":
        api_key = os.environ.get("LLM_API_KEY", "")
        base_url = os.environ.get("LLM_BASE_URL") or "https://api.openai.com/v1"
        return cls(api_key=api_key, base_url=base_url)

    def embed(self, texts: Sequence[str], *, model: str) -> list[list[float]]:
        if not texts:
            return []
        url = f"{self._base_url}/embeddings"
        headers = {
            "Authorization": f"Bearer {self._api_key}",
            "Content-Type": "application/json",
        }
        payload = {"model": model, "input": list(texts)}
        with httpx.Client(timeout=self._timeout) as client:
            resp = client.post(url, headers=headers, json=payload)
            resp.raise_for_status()
            data = resp.json()

        items = sorted(data.get("data") or [], key=lambda item: int(item.get("index", 0)))
        return [[float(x) for x in item["embedding"]] for item in items]


class FakeLLM:
    """Deterministic in-memory LLM for tests and offline scaffolding."""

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
