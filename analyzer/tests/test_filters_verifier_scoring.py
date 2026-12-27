import json

from analyzer.contracts import ContextSnippet, DiffFile, Finding, ReviewConfig, ReviewInput, Usage
from analyzer.filters import (
    apply_anchor_and_scope,
    deduplicate_findings,
    triage_files,
)
from analyzer.llm import FakeLLM
from analyzer.pipeline import format_diff_only_prompt, review
from analyzer.scoring import build_calibration_table, confidence_label, score_and_cap
from analyzer.verifier import format_verifier_prompt, verify_findings

SAMPLE_PATCH = """@@ -10,6 +10,7 @@ def fetch(url):
     headers = {}
     session = get_session()
     timeout = 30
-    old_guard = True
+    timeout = 0
     resp = session.get(url, timeout=timeout)
     return resp
"""


def _finding(
    *,
    path: str = "src/http.py",
    anchor_text: str = "timeout = 0",
    start_line: int | None = 999,
    end_line: int | None = 999,
    category: str = "bug",
    severity: str = "high",
    title: str = "Zero timeout",
    explanation: str = "SECRET_REVIEWER_REASONING_SHOULD_NOT_REACH_VERIFIER",
    failure_scenario: str = "Every request times out immediately at runtime.",
    verdict: str | None = None,
    score: float = 0.8,
    fingerprint: str = "fp-1",
) -> Finding:
    return Finding.model_validate(
        {
            "reviewer": "general",
            "category": category,
            "severity": severity,
            "path": path,
            "anchor_text": anchor_text,
            "start_line": start_line,
            "end_line": end_line,
            "title": title,
            "explanation": explanation,
            "failure_scenario": failure_scenario,
            "suggestion": None,
            "verdict": verdict,
            "score": score,
            "fingerprint": fingerprint,
            "outcome": "post",
            "drop_reason": None,
        }
    )


def test_triage_skips_lockfiles_vendored_and_binary() -> None:
    files = [
        DiffFile(path="Cargo.lock", status="modified", patch="@@ -1 +1 @@\n+x"),
        DiffFile(path="vendor/lib.go", status="modified", patch="@@ -1 +1 @@\n+x"),
        DiffFile(path="assets/logo.png", status="added", patch="@@ -0,0 +1 @@\n+x"),
        DiffFile(path="src/app.py", status="modified", patch="@@ -1 +1 @@\n+x"),
    ]
    kept, skipped = triage_files(files)
    assert [f.path for f in kept] == ["src/app.py"]
    assert {(s.path, s.reason) for s in skipped} == {
        ("Cargo.lock", "lockfile"),
        ("vendor/lib.go", "vendored"),
        ("assets/logo.png", "binary"),
    }


def test_anchor_derives_right_side_line_and_rejects_missing_or_out_of_scope() -> None:
    diff_file = DiffFile(path="src/http.py", status="modified", patch=SAMPLE_PATCH)

    # 1. Valid anchor on added line (model gave wrong line 999 -> code derives 13)
    in_scope = _finding(anchor_text="timeout = 0", start_line=999, end_line=999)
    # 2. Text only on deleted '-' line -> not on RIGHT side -> anchor_not_found
    deleted_only = _finding(anchor_text="old_guard = True", fingerprint="fp-2")
    # 3. Unchanged context line far from change (line 10: headers = {}) -> out_of_scope
    untouched = _finding(anchor_text="headers = {}", fingerprint="fp-3")

    res = apply_anchor_and_scope([in_scope, deleted_only, untouched], [diff_file])

    assert res[0].outcome == "post"
    assert res[0].start_line == 13
    assert res[0].end_line == 13

    assert res[1].outcome == "dropped"
    assert res[1].drop_reason == "anchor_not_found"
    assert res[1].start_line is None

    assert res[2].outcome == "dropped"
    assert res[2].drop_reason == "out_of_scope"
    assert res[2].start_line == 10


def test_dedupe_keeps_best_supported_and_drops_overlapping_duplicate() -> None:
    strong = _finding(
        start_line=13,
        end_line=13,
        severity="high",
        title="Zero timeout disables network wait",
        explanation="Setting timeout to zero causes immediate failure.",
        fingerprint="fp-a",
    )
    weak = _finding(
        start_line=14,
        end_line=14,
        severity="medium",
        title="Zero timeout disables network wait",
        explanation="Setting timeout to zero causes failure.",
        fingerprint="fp-b",
    )
    distinct = _finding(
        start_line=50,
        end_line=50,
        severity="medium",
        title="Missing status code check",
        explanation="Response status is not verified.",
        fingerprint="fp-c",
    )

    out = deduplicate_findings([weak, strong, distinct])
    assert out[0].outcome == "dropped"
    assert out[0].drop_reason == "duplicate"
    assert out[1].outcome == "post"
    assert out[2].outcome == "post"


def test_verifier_omits_reviewer_reasoning_and_sets_verdict() -> None:
    diff_file = DiffFile(path="src/http.py", status="modified", patch=SAMPLE_PATCH)
    f1 = _finding(start_line=13, end_line=13)
    f2 = _finding(start_line=14, end_line=14, fingerprint="fp-2")

    prompt = format_verifier_prompt(f1, diff_file)
    assert "SECRET_REVIEWER_REASONING_SHOULD_NOT_REACH_VERIFIER" not in prompt
    assert "Zero timeout" in prompt

    fake_verifier = FakeLLM(
        responses=[
            '{"verdict": "confirmed", "reason": "timeout=0 is passed directly"}',
            "not json",
            '{"verdict": "refuted", "reason": "handled elsewhere"}',
        ]
    )
    usage = Usage()
    prompt_hashes: dict[str, str] = {}
    verified = verify_findings(
        [f1, f2],
        [diff_file],
        client=fake_verifier,
        usage=usage,
        prompt_hashes=prompt_hashes,
    )

    assert verified[0].verdict == "confirmed"
    assert verified[1].verdict == "refuted"
    assert usage.calls == 3
    assert "verifier" in prompt_hashes


def test_scoring_drops_refuted_style_below_threshold_and_caps() -> None:
    refuted = _finding(verdict="refuted", fingerprint="fp-1")
    style = _finding(category="quality", severity="low", verdict="confirmed", fingerprint="fp-2")
    low_uncertain = _finding(
        category="bug", severity="low", verdict="uncertain", fingerprint="fp-3"
    )
    high_1 = _finding(severity="critical", verdict="confirmed", fingerprint="fp-4")
    high_2 = _finding(severity="high", verdict="confirmed", fingerprint="fp-5")

    out = score_and_cap(
        [refuted, style, low_uncertain, high_1, high_2],
        threshold=0.5,
        max_comments=1,
    )

    assert out[0].outcome == "dropped" and out[0].drop_reason == "refuted"
    assert out[1].outcome == "dropped" and out[1].drop_reason == "style"
    assert out[2].outcome == "dropped" and out[2].drop_reason == "below_threshold"
    assert out[3].outcome == "post"
    assert out[4].outcome == "dropped" and out[4].drop_reason == "over_cap"

    assert confidence_label(0.85) == "high"
    assert confidence_label(0.60) == "medium"
    assert confidence_label(0.30) == "low"

    table = build_calibration_table([(0.85, True), (0.80, False), (0.50, True)])
    band_75_90 = next(b for b in table if b.low == 0.75)
    assert band_75_90.total == 2
    assert band_75_90.correct == 1
    assert band_75_90.empirical_precision == 0.5


def test_full_e2_pipeline_end_to_end() -> None:
    review_input = ReviewInput(
        case_or_job_id="m2-e2e",
        repo="org/app",
        title="Set timeout",
        body="",
        head_sha="sha1",
        files=[
            DiffFile(path="src/http.py", status="modified", patch=SAMPLE_PATCH),
            DiffFile(path="Cargo.lock", status="modified", patch="@@ -1 +1 @@\n+lock"),
        ],
        context=[],
        config=ReviewConfig(reviewers=["general"], threshold=0.5, max_comments=8),
    )

    reviewer_json = json.dumps(
        {
            "findings": [
                {
                    "category": "bug",
                    "severity": "high",
                    "path": "src/http.py",
                    "anchor_text": "timeout = 0",
                    "start_line": 999,
                    "end_line": 999,
                    "title": "Zero timeout",
                    "explanation": "Immediate timeout on requests.",
                    "failure_scenario": "All outbound HTTP calls fail immediately.",
                    "suggestion": None,
                    "score": 0.9,
                },
                {
                    "category": "bug",
                    "severity": "medium",
                    "path": "src/http.py",
                    "anchor_text": "nonexistent_line()",
                    "start_line": 1,
                    "end_line": 1,
                    "title": "Hallucinated line",
                    "explanation": "Does not exist.",
                    "failure_scenario": "Cannot happen.",
                    "suggestion": None,
                    "score": 0.7,
                },
            ]
        }
    )
    reviewer_llm = FakeLLM(responses=[reviewer_json])
    verifier_llm = FakeLLM(responses=['{"verdict": "confirmed", "reason": "verified"}'])

    out = review(review_input, llm=reviewer_llm, verify_llm=verifier_llm)

    assert len(out.skipped_files) == 1
    assert out.skipped_files[0].path == "Cargo.lock"
    assert "general" in out.prompt_hashes
    assert "verifier" in out.prompt_hashes

    posted = [f for f in out.findings if f.outcome == "post"]
    dropped = [f for f in out.findings if f.outcome == "dropped"]
    assert len(posted) == 1
    assert posted[0].start_line == 13
    assert posted[0].verdict == "confirmed"
    assert len(dropped) == 1
    assert dropped[0].drop_reason == "anchor_not_found"


def test_e3_context_included_only_when_enabled() -> None:
    review_input = ReviewInput(
        case_or_job_id="e3-ctx",
        repo="org/app",
        title="Use helper",
        body="",
        head_sha="sha2",
        files=[DiffFile(path="src/http.py", status="modified", patch=SAMPLE_PATCH)],
        context=[
            ContextSnippet(
                path="src/defaults.py",
                start_line=1,
                end_line=2,
                kind="definition",
                text="DEFAULT_TIMEOUT = 30",
            )
        ],
        config=ReviewConfig(reviewers=["general"]),
    )

    without_ctx = format_diff_only_prompt(review_input, include_context=False)
    with_ctx = format_diff_only_prompt(review_input, include_context=True)
    assert "<repo_context>" not in without_ctx
    assert "<repo_context>" in with_ctx
    assert "DEFAULT_TIMEOUT = 30" in with_ctx

