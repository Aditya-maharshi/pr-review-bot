import argparse
from collections.abc import Sequence
from pathlib import Path

from pydantic import BaseModel

from eval.harness.matcher import CaseMatchResult
from eval.harness.runner import EvalReport

DEFAULT_THRESHOLDS: tuple[float, ...] = (
    0.30,
    0.40,
    0.50,
    0.55,
    0.60,
    0.65,
    0.70,
    0.75,
    0.80,
    0.85,
)


class ThresholdPoint(BaseModel):
    threshold: float
    tp: int
    fp: int
    fn: int
    precision: float
    recall: float
    f05: float
    comments_per_pr: float
    comments_per_clean_pr: float


class ThresholdSweepResult(BaseModel):
    points: list[ThresholdPoint]
    recommended: ThresholdPoint


def sweep_thresholds(
    case_results: Sequence[CaseMatchResult],
    *,
    thresholds: Sequence[float] = DEFAULT_THRESHOLDS,
    max_clean_pr_comments: float = 1.0,
) -> ThresholdSweepResult:
    """Sweep score thresholds on dev-set results without re-calling the LLM.

    Recommends the threshold maximizing F0.5 while keeping `comments_per_clean_pr`
    within `max_clean_pr_comments` (default 1.0 per docs/01-product.md).
    """
    total_prs = len(case_results)
    clean_cases = [c for c in case_results if c.clean]
    clean_prs = len(clean_cases)
    total_expected = sum(c.expected_count for c in case_results)

    points: list[ThresholdPoint] = []
    for thr in thresholds:
        tp = 0
        fp = 0
        clean_posted = 0

        for case in case_results:
            for item in case.scored_outcomes:
                if item.score < thr:
                    continue
                if item.matched:
                    tp += 1
                else:
                    fp += 1
                if case.clean:
                    clean_posted += 1

        fn = max(0, total_expected - tp)
        precision = (tp / (tp + fp)) if (tp + fp) > 0 else (1.0 if fn == 0 else 0.0)
        recall = (tp / (tp + fn)) if (tp + fn) > 0 else 1.0
        denom = 0.25 * precision + recall
        f05 = (1.25 * precision * recall / denom) if denom > 0 else 0.0

        comments_per_pr = ((tp + fp) / total_prs) if total_prs > 0 else 0.0
        comments_per_clean_pr = (clean_posted / clean_prs) if clean_prs > 0 else 0.0

        points.append(
            ThresholdPoint(
                threshold=thr,
                tp=tp,
                fp=fp,
                fn=fn,
                precision=precision,
                recall=recall,
                f05=f05,
                comments_per_pr=comments_per_pr,
                comments_per_clean_pr=comments_per_clean_pr,
            )
        )

    feasible = [p for p in points if p.comments_per_clean_pr <= max_clean_pr_comments]
    pool = feasible if feasible else points
    recommended = max(pool, key=lambda p: (p.f05, p.precision, -p.comments_per_clean_pr))
    return ThresholdSweepResult(points=points, recommended=recommended)


def format_sweep_table(sweep: ThresholdSweepResult) -> str:
    lines = [
        "| Threshold | Precision | Recall | F0.5 | Comments/PR | Comments/clean PR |",
        "|---|---|---|---|---|---|",
    ]
    for p in sweep.points:
        mark = " *" if p.threshold == sweep.recommended.threshold else ""
        lines.append(
            f"| {p.threshold:.2f}{mark} | {p.precision:.3f} | {p.recall:.3f} "
            f"| {p.f05:.3f} | {p.comments_per_pr:.2f} | {p.comments_per_clean_pr:.2f} |"
        )
    lines.append(
        f"\nRecommended threshold: {sweep.recommended.threshold:.2f} "
        f"(F0.5={sweep.recommended.f05:.3f}, P={sweep.recommended.precision:.3f}, "
        f"R={sweep.recommended.recall:.3f}, clean={sweep.recommended.comments_per_clean_pr:.2f})"
    )
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Sweep thresholds on a saved dev eval result.")
    parser.add_argument("--result", required=True, type=Path, help="Path to eval/results/*.json")
    parser.add_argument(
        "--max-clean-comments",
        type=float,
        default=1.0,
        help="Max allowed comments per clean PR (default: 1.0)",
    )
    args = parser.parse_args(argv)

    report = EvalReport.model_validate_json(args.result.read_text(encoding="utf-8"))
    all_cases = [case for run in report.per_run for case in run.cases]
    sweep = sweep_thresholds(all_cases, max_clean_pr_comments=args.max_clean_comments)
    print(format_sweep_table(sweep))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
