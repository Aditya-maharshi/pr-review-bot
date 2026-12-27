from analyzer.contracts import DiffFile, ReviewConfig, ReviewInput
from analyzer.llm import FakeLLM

from eval.harness.judge import FakeJudge
from eval.harness.matcher import CaseMatchResult, ScoredFindingOutcome
from eval.harness.models import CaseMeta, EvalCase
from eval.harness.runner import run_evaluation
from eval.harness.tune import format_sweep_table, sweep_thresholds


def test_threshold_sweep_picks_best_f05_within_clean_pr_budget() -> None:
    cases = [
        CaseMatchResult(
            case_id="buggy-1",
            clean=False,
            expected_count=2,
            scored_outcomes=[
                ScoredFindingOutcome(score=0.85, matched=True),
                ScoredFindingOutcome(score=0.72, matched=True),
                ScoredFindingOutcome(score=0.45, matched=False),
            ],
        ),
        CaseMatchResult(
            case_id="clean-1",
            clean=True,
            expected_count=0,
            scored_outcomes=[
                ScoredFindingOutcome(score=0.60, matched=False),
                ScoredFindingOutcome(score=0.40, matched=False),
            ],
        ),
    ]

    sweep = sweep_thresholds(
        cases,
        thresholds=(0.30, 0.50, 0.70, 0.80),
        max_clean_pr_comments=1.0,
    )
    # At 0.70: tp=2, fp=0, fn=0, clean_comments=0.0 -> F0.5 = 1.0!
    assert sweep.recommended.threshold == 0.70
    assert sweep.recommended.f05 == 1.0
    assert sweep.recommended.comments_per_clean_pr == 0.0

    table = format_sweep_table(sweep)
    assert "| 0.70 * |" in table


def test_e4a_experiment_runs_general_and_security_reviewers() -> None:
    case = EvalCase(
        case_id="e4a-smoke",
        input=ReviewInput(
            case_or_job_id="e4a-smoke",
            repo="org/app",
            title="Change",
            body="",
            head_sha="sha1",
            files=[DiffFile(path="src/a.py", status="modified", patch="@@ -1 +1 @@\n+x = 1")],
            config=ReviewConfig(reviewers=["general"]),
        ),
        expected=[],
        meta=CaseMeta(source="synthetic", licence="MIT", clean=True),
    )

    report, _ = run_evaluation(
        [case],
        set_name="synthetic",
        experiment="E4a",
        runs=1,
        llm=FakeLLM(),
        judge=FakeJudge(),
    )
    assert report.experiment == "E4a"
    assert "general" in report.prompt_hashes
    assert "security" in report.prompt_hashes
