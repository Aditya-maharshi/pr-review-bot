import argparse
import os
import subprocess
import sys
import time
from datetime import UTC, datetime
from pathlib import Path
from typing import Literal

from analyzer.llm import FakeLLM, LLMClient, get_review_model, get_verify_model
from analyzer.pipeline import AllReviewersFailedError, review
from analyzer.scoring import CalibrationBand, build_calibration_table
from pydantic import BaseModel, Field

from eval.harness.judge import FakeJudge, Judge, LLMJudge, get_judge_model
from eval.harness.matcher import CaseMatchResult, match_findings
from eval.harness.metrics import (
    AggregatedMetrics,
    RunMetrics,
    aggregate_runs,
    compute_run_metrics,
)
from eval.harness.models import EvalCase, load_cases

ExperimentID = Literal["E0", "E1", "E2", "E3", "E4a", "E4b", "E4c", "E4d", "E4all", "E5"]

EXPERIMENT_FLAGS: dict[ExperimentID, dict[str, bool]] = {
    "E0": {
        "enable_triage": False,
        "enable_filters": False,
        "enable_verifier": False,
        "enable_scoring": False,
        "enable_context": False,
    },
    "E1": {
        "enable_triage": True,
        "enable_filters": True,
        "enable_verifier": False,
        "enable_scoring": False,
        "enable_context": False,
    },
    "E2": {
        "enable_triage": True,
        "enable_filters": True,
        "enable_verifier": True,
        "enable_scoring": True,
        "enable_context": False,
    },
    "E3": {
        "enable_triage": True,
        "enable_filters": True,
        "enable_verifier": True,
        "enable_scoring": True,
        "enable_context": True,
    },
    "E4a": {
        "enable_triage": True,
        "enable_filters": True,
        "enable_verifier": True,
        "enable_scoring": True,
        "enable_context": True,
    },
    "E4b": {
        "enable_triage": True,
        "enable_filters": True,
        "enable_verifier": True,
        "enable_scoring": True,
        "enable_context": True,
    },
    "E4c": {
        "enable_triage": True,
        "enable_filters": True,
        "enable_verifier": True,
        "enable_scoring": True,
        "enable_context": True,
    },
    "E4d": {
        "enable_triage": True,
        "enable_filters": True,
        "enable_verifier": True,
        "enable_scoring": True,
        "enable_context": True,
    },
    "E4all": {
        "enable_triage": True,
        "enable_filters": True,
        "enable_verifier": True,
        "enable_scoring": True,
        "enable_context": True,
    },
    "E5": {
        "enable_triage": True,
        "enable_filters": True,
        "enable_verifier": True,
        "enable_scoring": True,
        "enable_context": True,
    },
}

EXPERIMENT_REVIEWERS: dict[ExperimentID, list[str] | None] = {
    "E0": ["general"],
    "E1": ["general"],
    "E2": ["general"],
    "E3": ["general"],
    "E4a": ["general", "security"],
    "E4b": ["general", "performance"],
    "E4c": ["general", "architecture"],
    "E4d": ["general", "testing"],
    "E4all": ["general", "security", "performance", "architecture", "testing"],
    "E5": None,
}


class SingleRunReport(BaseModel):
    run_index: int
    metrics: RunMetrics
    cases: list[CaseMatchResult] = Field(default_factory=list)


class EvalReport(BaseModel):
    timestamp: str
    git_commit: str
    set_name: str
    experiment: ExperimentID = "E2"
    runs_requested: int
    models: dict[str, str]
    prompt_hashes: dict[str, str]
    summary: AggregatedMetrics
    calibration: list[CalibrationBand] = Field(default_factory=list)
    per_run: list[SingleRunReport]


def _current_git_commit() -> str:
    try:
        out = subprocess.check_output(
            ["git", "rev-parse", "--short", "HEAD"],
            stderr=subprocess.DEVNULL,
            text=True,
        )
        return out.strip()
    except (subprocess.SubprocessError, OSError):
        return "unknown"


def _estimate_cost_usd(input_tokens: int, output_tokens: int) -> float:
    in_rate = float(os.environ.get("LLM_INPUT_COST_PER_M", "0.0"))
    out_rate = float(os.environ.get("LLM_OUTPUT_COST_PER_M", "0.0"))
    return (input_tokens * in_rate + output_tokens * out_rate) / 1_000_000.0


def run_evaluation(
    cases: list[EvalCase],
    *,
    set_name: str,
    experiment: ExperimentID = "E3",
    runs: int = 3,
    threshold_override: float | None = None,
    llm: LLMClient | None = None,
    verify_llm: LLMClient | None = None,
    judge: Judge | None = None,
    results_dir: Path | None = None,
) -> tuple[EvalReport, Path | None]:
    """Run `review()` across all cases `runs` times and compute metrics, ranges, and calibration."""
    review_llm: LLMClient = llm if llm is not None else FakeLLM()
    eval_judge: Judge = judge if judge is not None else FakeJudge()
    flags = EXPERIMENT_FLAGS[experiment]
    exp_reviewers = EXPERIMENT_REVIEWERS[experiment]

    per_run_reports: list[SingleRunReport] = []
    all_prompt_hashes: dict[str, str] = {}
    scored_outcomes: list[tuple[float, bool]] = []

    for run_idx in range(1, runs + 1):
        case_results: list[CaseMatchResult] = []
        total_cost = 0.0
        total_latency_ms = 0.0

        for case in cases:
            effective_input = case.input.model_copy(deep=True)
            if exp_reviewers is not None:
                effective_input.config.reviewers = list(exp_reviewers)
            if threshold_override is not None:
                effective_input.config.threshold = threshold_override

            start = time.perf_counter()
            try:
                output = review(
                    effective_input,
                    llm=review_llm,
                    verify_llm=verify_llm,
                    enable_triage=flags["enable_triage"],
                    enable_filters=flags["enable_filters"],
                    enable_verifier=flags["enable_verifier"],
                    enable_scoring=flags["enable_scoring"],
                    enable_context=flags["enable_context"],
                )
                findings = output.findings
                all_prompt_hashes.update(output.prompt_hashes)
                total_cost += _estimate_cost_usd(
                    output.usage.input_tokens,
                    output.usage.output_tokens,
                )
            except AllReviewersFailedError:
                findings = []
            elapsed_ms = (time.perf_counter() - start) * 1000.0
            total_latency_ms += elapsed_ms

            match_res = match_findings(
                case_id=case.case_id,
                clean=case.meta.clean,
                findings=findings,
                expected=case.expected,
                judge=eval_judge,
            )
            matched_indices = {m.finding_index for m in match_res.matches}
            for idx, finding in enumerate(findings):
                if finding.outcome == "post":
                    scored_outcomes.append((finding.score, idx in matched_indices))

            case_results.append(match_res)

        metrics = compute_run_metrics(
            case_results,
            total_cost_usd=total_cost,
            total_latency_ms=total_latency_ms,
        )
        per_run_reports.append(
            SingleRunReport(
                run_index=run_idx,
                metrics=metrics,
                cases=case_results,
            )
        )

    summary = aggregate_runs([r.metrics for r in per_run_reports])
    calibration = build_calibration_table(scored_outcomes)
    timestamp = datetime.now(UTC).strftime("%Y%m%dT%H%M%SZ")
    report = EvalReport(
        timestamp=timestamp,
        git_commit=_current_git_commit(),
        set_name=set_name,
        experiment=experiment,
        runs_requested=runs,
        models={
            "review": get_review_model(),
            "verify": get_verify_model(),
            "judge": get_judge_model(),
        },
        prompt_hashes=all_prompt_hashes,
        summary=summary,
        calibration=calibration,
        per_run=per_run_reports,
    )

    out_path: Path | None = None
    if results_dir is not None:
        results_dir.mkdir(parents=True, exist_ok=True)
        out_path = results_dir / f"{timestamp}_{experiment}.json"
        out_path.write_text(report.model_dump_json(indent=2), encoding="utf-8")

    return report, out_path


def format_report_summary(report: EvalReport) -> str:
    s = report.summary
    lines = [
        (
            f"Eval set: {report.set_name} | experiment: {report.experiment} "
            f"| runs: {report.runs_requested} | commit: {report.git_commit}"
        ),
        (
            f"Precision:         {s.precision.min:.3f} .. {s.precision.max:.3f} "
            f"(mean {s.precision.mean:.3f})"
        ),
        f"Recall:            {s.recall.min:.3f} .. {s.recall.max:.3f} (mean {s.recall.mean:.3f})",
        f"F0.5:              {s.f05.min:.3f} .. {s.f05.max:.3f} (mean {s.f05.mean:.3f})",
        f"Comments/PR:       {s.comments_per_pr.min:.2f} .. {s.comments_per_pr.max:.2f}",
        f"Comments/clean PR: {s.comments_per_clean_pr.min:.2f} .. {s.comments_per_clean_pr.max:.2f}",
        f"Cost/PR (USD):     ${s.cost_per_pr.min:.4f} .. ${s.cost_per_pr.max:.4f}",
        f"Latency/PR (ms):   {s.latency_ms_per_pr.min:.1f} .. {s.latency_ms_per_pr.max:.1f}",
    ]
    return "\n".join(lines)


def format_ablation_table(reports: list[EvalReport]) -> str:
    header = (
        "| ID | Precision (min..max) | Recall (min..max) | F0.5 (min..max) "
        "| Comments/clean PR | Cost/PR |"
    )
    sep = "|---|---|---|---|---|---|"
    rows = [header, sep]
    for r in reports:
        s = r.summary
        rows.append(
            f"| {r.experiment} | {s.precision.min:.3f}..{s.precision.max:.3f} "
            f"| {s.recall.min:.3f}..{s.recall.max:.3f} "
            f"| {s.f05.min:.3f}..{s.f05.max:.3f} "
            f"| {s.comments_per_clean_pr.min:.2f}..{s.comments_per_clean_pr.max:.2f} "
            f"| ${s.cost_per_pr.mean:.4f} |"
        )
    return "\n".join(rows)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Run PR review evaluation harness.")
    parser.add_argument("--set", dest="set_name", default="dev", help="Eval set name (e.g. dev)")
    parser.add_argument(
        "--experiment",
        choices=["E0", "E1", "E2", "E3", "E4a", "E4b", "E4c", "E4d", "E4all", "E5"],
        default="E3",
        help="Pipeline configuration to evaluate",
    )
    parser.add_argument(
        "--threshold",
        type=float,
        default=None,
        help="Optional threshold override (for E5 tuned threshold)",
    )
    parser.add_argument(
        "--ablation",
        action="store_true",
        help="Run E0..E4d sequentially and print a Markdown ablation table",
    )
    parser.add_argument(
        "--cases-dir",
        type=Path,
        default=Path("eval/cases"),
        help="Directory containing case folders",
    )
    parser.add_argument(
        "--results-dir",
        type=Path,
        default=Path("eval/results"),
        help="Directory to write timestamped JSON results",
    )
    parser.add_argument("--runs", type=int, default=3, help="Number of repeated runs")
    parser.add_argument(
        "--fake",
        action="store_true",
        help="Use FakeLLM and FakeJudge for offline verification",
    )
    args = parser.parse_args(argv)

    cases = load_cases(args.cases_dir)
    if not cases:
        print(
            f"No evaluation cases found in {args.cases_dir}. "
            "Use eval/tools/fetch_case.py to fetch PRs and label expected.json by hand.",
            file=sys.stderr,
        )
        return 1

    llm: LLMClient
    judge: Judge
    if args.fake:
        llm = FakeLLM()
        judge = FakeJudge()
    else:
        from analyzer.llm import OpenAICompatibleLLM

        llm = OpenAICompatibleLLM.from_env()
        judge = LLMJudge(llm=llm)

    experiments: list[ExperimentID] = (
        ["E0", "E1", "E2", "E3", "E4a", "E4b", "E4c", "E4d"]
        if args.ablation
        else [args.experiment]
    )
    reports: list[EvalReport] = []
    for exp in experiments:
        report, out_path = run_evaluation(
            cases,
            set_name=args.set_name,
            experiment=exp,
            runs=args.runs,
            threshold_override=args.threshold,
            llm=llm,
            judge=judge,
            results_dir=args.results_dir,
        )
        reports.append(report)
        print(format_report_summary(report))
        if out_path is not None:
            print(f"Saved result: {out_path}")

    if args.ablation:
        print("\n" + format_ablation_table(reports))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
