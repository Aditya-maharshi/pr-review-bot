import hmac
import os

from fastapi import FastAPI, Header, HTTPException, status

from analyzer.contracts import EmbedRequest, EmbedResponse, ReviewInput, ReviewOutput
from analyzer.llm import (
    Embedder,
    FakeEmbedder,
    FakeLLM,
    LLMClient,
    OpenAICompatibleEmbedder,
    OpenAICompatibleLLM,
    get_embedding_model,
)
from analyzer.pipeline import AllReviewersFailedError, review


def _verify_secret(provided: str | None) -> None:
    expected = os.environ.get("ANALYZER_SECRET", "")
    if not expected:
        return
    if provided is None or not hmac.compare_digest(provided, expected):
        raise HTTPException(
            status_code=status.HTTP_401_UNAUTHORIZED,
            detail="invalid analyzer secret",
        )


def _default_llm() -> LLMClient:
    if os.environ.get("LLM_API_KEY", "").strip():
        return OpenAICompatibleLLM.from_env()
    return FakeLLM()


def _default_embedder() -> Embedder:
    if os.environ.get("LLM_API_KEY", "").strip():
        return OpenAICompatibleEmbedder.from_env()
    return FakeEmbedder()


def create_app(
    llm: LLMClient | None = None,
    embedder: Embedder | None = None,
) -> FastAPI:
    app = FastAPI(title="PR Review Analyzer", version="0.1.0")
    llm_client: LLMClient = llm if llm is not None else _default_llm()
    embedder_client: Embedder = embedder if embedder is not None else _default_embedder()

    @app.get("/health")
    def health() -> dict[str, str]:
        return {"status": "ok"}

    @app.post("/v1/review", response_model=ReviewOutput)
    def post_review(
        payload: ReviewInput,
        x_analyzer_secret: str | None = Header(default=None, alias="X-Analyzer-Secret"),
    ) -> ReviewOutput:
        _verify_secret(x_analyzer_secret)
        try:
            return review(payload, llm=llm_client)
        except AllReviewersFailedError as exc:
            raise HTTPException(
                status_code=status.HTTP_502_BAD_GATEWAY,
                detail={"error": "all reviewers failed", "failures": exc.failures},
            ) from exc

    @app.post("/v1/embed", response_model=EmbedResponse)
    def post_embed(
        payload: EmbedRequest,
        x_analyzer_secret: str | None = Header(default=None, alias="X-Analyzer-Secret"),
    ) -> EmbedResponse:
        _verify_secret(x_analyzer_secret)
        model = get_embedding_model()
        vectors = embedder_client.embed(payload.texts, model=model)
        return EmbedResponse(vectors=vectors, model=model)

    return app


app = create_app()
