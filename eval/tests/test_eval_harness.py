import json
from pathlib import Path

from analyzer.contracts import DiffFile, Finding, ReviewConfig, ReviewInput
from analyzer.llm import FakeLLM

from eval.harness.judge import FakeJudge, LLMJudge
from eval.harness.matcher import line_ranges_within, match_findings
from eval.harness.metrics import aggregate_runs, compute_run_metrics
from eval.harness.models import CaseMeta, EvalCase, ExpectedIssue, load_cases
from eval.harness.runner import (
    format_ablation_table,
    format_report_summary,
    run_evaluation,
)
from eval.tools.fetch_case import build_case_bundle, write_case_dir


def _make_finding(
    *,
    path: str = "src/app.py",
    start_line: int | None = 10,
    end_line: int | None = 10,
    category: str = "bug",
    outcome: str = "post",
    drop_reason: str | None = None,
) -> Finding:
    return Finding.model_validate(
        {
            "reviewer": "general",
            "category": category,
            "severity": "high",
            "path": path,
            "anchor_text": "x = 1 / 0",
            "start_line": start_line,
            "end_line": end_line,
            "title": "Division by zero",
            "explanation": "Denominator can be zero.",
            "failure_scenario": "Raises ZeroDivisionError.",
            "suggestion": None,
            "verdict": None,
            "score": 0.8,
            "fingerprint": "fp-1",
            "outcome": outcome,
            "drop_reason": drop_reason,
        }
    )


def test_line_ranges_within_tolerance() -> None:
    assert line_ranges_within(10, 10, 13, 15, tolerance=3) is True
    assert line_ranges_within(10, 10, 14, 15, tolerance=3) is False
    assert line_ranges_within(None, None, 10, 12, tolerance=3) is False
    assert line_ranges_within(15, 18, 12, 12, tolerance=3) is True


def test_one_to_one_matching_and_dropped_accounting() -> None:
    findings = [
        _make_finding(start_line=10, end_line=10, category="bug"),
        _make_finding(start_line=11, end_line=11, category="bug"),
        _make_finding(start_line=50, end_line=50, category="bug", outcome="dropped", drop_reason="style"),
    ]
    expected = [
        ExpectedIssue(
            path="src/app.py",
            start_line=11,
            end_line=11,
            category="bug",
            severity="high",
            description="Division by zero on empty input",
        )
    ]

    result = match_findings(
        case_id="synthetic-1",
        clean=False,
        findings=findings,
        expected=expected,
        judge=FakeJudge(),
    )
    # Closest finding (line 11) matches expected (line 11); second finding is unmatched FP.
    assert len(result.matches) == 1
    assert result.matches[0].finding_index == 1
    assert result.matches[0].expected_index == 0
    assert result.unmatched_finding_indices == [0]
    assert result.unmatched_expected_indices == []
    assert result.dropped_reasons == {"style": 1}
    assert result.posted_count == 2


def test_llm_judge_parses_json_response() -> None:
    fake_llm = FakeLLM(responses=['{"same_issue": true, "reason": "same null deref"}'])
    judge = LLMJudge(llm=fake_llm, model="fake-judge")
    decision = judge.is_same_issue(
        _make_finding(),
        ExpectedIssue(
            path="src/app.py",
            start_line=10,
            end_line=10,
            category="bug",
            severity="high",
            description="Division by zero",
        ),
    )
    assert decision.same_issue is True
    assert "null deref" in decision.reason


def test_metrics_f05_and_clean_pr_noise() -> None:
    buggy_res = match_findings(
        case_id="buggy-1",
        clean=False,
        findings=[_make_finding(start_line=10, end_line=10)],
        expected=[
            ExpectedIssue(
                path="src/app.py",
                start_line=10,
                end_line=10,
                category="bug",
                severity="high",
                description="bug",
            ),
            ExpectedIssue(
                path="src/other.py",
                start_line=5,
                end_line=5,
                category="security",
                severity="high",
                description="missed bug",
            ),
        ],
        judge=FakeJudge(),
    )
    clean_res = match_findings(
        case_id="clean-1",
        clean=True,
        findings=[_make_finding(start_line=20, end_line=20)],
        expected=[],
        judge=FakeJudge(),
    )

    m = compute_run_metrics(
        [buggy_res, clean_res],
        total_cost_usd=0.04,
        total_latency_ms=200.0,
    )
    assert m.tp == 1
    assert m.fp == 1
    assert m.fn == 1
    assert abs(m.precision - 0.5) < 1e-6
    assert abs(m.recall - 0.5) < 1e-6
    assert abs(m.f05 - 0.5) < 1e-6
    assert abs(m.comments_per_pr - 1.0) < 1e-6
    assert abs(m.comments_per_clean_pr - 1.0) < 1e-6
    assert abs(m.cost_per_pr - 0.02) < 1e-6
    assert abs(m.latency_ms_per_pr - 100.0) < 1e-6

    agg = aggregate_runs([m, m])
    assert abs(agg.f05.min - 0.5) < 1e-6
    assert abs(agg.f05.max - 0.5) < 1e-6


def test_end_to_end_runner_and_fetch_case_bundle(tmp_path: Path) -> None:
    cases_dir = tmp_path / "cases"
    results_dir = tmp_path / "results"

    review_input, expected_empty, meta = build_case_bundle(
        case_id="org_repo_pr1",
        repo="org/repo",
        pr_number=1,
        pr_data={"head": {"sha": "abc123"}, "title": "Fix bug", "body": ""},
        files_data=[{"filename": "src/app.py", "status": "modified", "patch": "@@ -1 +1 @@\n+x=1"}],
        file_contents={"src/app.py": "x=1\n"},
        licence="MIT",
        clean=True,
    )
    assert expected_empty == []
    write_case_dir(
        cases_dir,
        case_id="org_repo_pr1",
        review_input=review_input,
        expected=expected_empty,
        meta=meta,
    )

    loaded = load_cases(cases_dir)
    assert len(loaded) == 1
    assert isinstance(loaded[0], EvalCase)
    assert loaded[0].meta == CaseMeta(
        source="https://github.com/org/repo/pull/1",
        licence="MIT",
        clean=True,
    )

    report, out_path = run_evaluation(
        loaded,
        set_name="synthetic",
        runs=3,
        llm=FakeLLM(),
        judge=FakeJudge(),
        results_dir=results_dir,
    )
    assert out_path is not None and out_path.is_file()
    assert len(report.per_run) == 3
    assert "general" in report.prompt_hashes
    summary_text = format_report_summary(report)
    assert "Precision:" in summary_text

    # Verify JSON saved on disk is valid and matches report
    saved = json.loads(out_path.read_text(encoding="utf-8"))
    assert saved["set_name"] == "synthetic"
    assert len(saved["per_run"]) == 3

    table = format_ablation_table([report])
    assert "| E3 |" in table


def test_load_cases_handles_empty_dir(tmp_path: Path) -> None:
    assert load_cases(tmp_path / "does-not-exist") == []
    review_in = ReviewInput(
        case_or_job_id="x",
        repo="a/b",
        title="t",
        body="",
        head_sha="1",
        files=[DiffFile(path="a.py", status="modified", patch="")],
        config=ReviewConfig(reviewers=["general"]),
    )
    assert review_in.config.max_comments == 8
