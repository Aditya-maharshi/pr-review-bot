import pytest
from fastapi.testclient import TestClient

from analyzer.app import create_app
from analyzer.contracts import (
    DiffFile,
    Finding,
    ReviewConfig,
    ReviewInput,
    ReviewOutput,
)
from analyzer.llm import FakeEmbedder, FakeLLM
from analyzer.pipeline import AllReviewersFailedError, review


def _sample_input(reviewers: list[str] | None = None) -> ReviewInput:
    return ReviewInput(
        case_or_job_id="case-1",
        repo="org/repo",
        title="Add retry limit",
        body="Cap retries at 3",
        head_sha="deadbeef",
        files=[
            DiffFile(
                path="src/client.py",
                status="modified",
                patch="@@ -1,2 +1,3 @@\n+retries += 1",
                new_content="retries += 1\n",
            )
        ],
        context=[],
        config=ReviewConfig(
            reviewers=reviewers if reviewers is not None else ["general"],
            threshold=0.5,
            max_comments=8,
        ),
    )


def test_review_function_uses_fake_llm_and_hashes_prompts() -> None:
    fake_llm = FakeLLM()
    output = review(_sample_input(), llm=fake_llm)

    assert isinstance(output, ReviewOutput)
    assert output.findings == []
    assert output.usage.calls == 1
    assert output.usage.input_tokens > 0
    assert output.usage.output_tokens > 0
    assert "general" in output.prompt_hashes
    assert len(output.prompt_hashes["general"]) == 64
    assert len(fake_llm.calls) == 1


def test_review_raises_when_all_reviewers_fail() -> None:
    fake_llm = FakeLLM(responses=[RuntimeError("upstream timeout")])
    with pytest.raises(AllReviewersFailedError):
        review(_sample_input(), llm=fake_llm)


def test_finding_contract_round_trip() -> None:
    finding = Finding(
        reviewer="general",
        category="bug",
        severity="high",
        path="src/client.py",
        anchor_text="retries += 1",
        start_line=1,
        end_line=1,
        title="Unbounded retry",
        explanation="No maximum retry check.",
        failure_scenario="Service outage causes infinite loop.",
        suggestion=None,
        verdict="confirmed",
        score=0.9,
        fingerprint="fp-123",
        outcome="post",
        drop_reason=None,
    )
    decoded = Finding.model_validate_json(finding.model_dump_json())
    assert decoded == finding


def test_api_review_and_auth(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("ANALYZER_SECRET", "top-secret")
    client = TestClient(create_app(llm=FakeLLM(), embedder=FakeEmbedder(dimension=8)))

    unauth = client.post("/v1/review", json=_sample_input().model_dump())
    assert unauth.status_code == 401

    ok = client.post(
        "/v1/review",
        json=_sample_input().model_dump(),
        headers={"X-Analyzer-Secret": "top-secret"},
    )
    assert ok.status_code == 200
    parsed = ReviewOutput.model_validate(ok.json())
    assert parsed.usage.calls == 1


def test_api_review_returns_502_on_total_failure(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("ANALYZER_SECRET", raising=False)
    client = TestClient(create_app(llm=FakeLLM(responses=[RuntimeError("boom")])))

    resp = client.post("/v1/review", json=_sample_input().model_dump())
    assert resp.status_code == 502


def test_api_embed_and_max_limit(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("ANALYZER_SECRET", raising=False)
    embedder = FakeEmbedder(dimension=16)
    client = TestClient(create_app(embedder=embedder))

    resp = client.post("/v1/embed", json={"texts": ["hello", "world"]})
    assert resp.status_code == 200
    body = resp.json()
    assert len(body["vectors"]) == 2
    assert len(body["vectors"][0]) == 16

    # Deterministic output
    resp2 = client.post("/v1/embed", json={"texts": ["hello", "world"]})
    assert resp2.json()["vectors"] == body["vectors"]

    # Rejects > 64 texts
    too_many = client.post("/v1/embed", json={"texts": ["x"] * 65})
    assert too_many.status_code == 422


def test_default_clients_switch_on_llm_api_key(monkeypatch: pytest.MonkeyPatch) -> None:
    from analyzer.app import _default_embedder, _default_llm
    from analyzer.llm import OpenAICompatibleEmbedder, OpenAICompatibleLLM

    monkeypatch.delenv("LLM_API_KEY", raising=False)
    assert isinstance(_default_llm(), FakeLLM)
    assert isinstance(_default_embedder(), FakeEmbedder)

    monkeypatch.setenv("LLM_API_KEY", "sk-test-key")
    assert isinstance(_default_llm(), OpenAICompatibleLLM)
    assert isinstance(_default_embedder(), OpenAICompatibleEmbedder)

