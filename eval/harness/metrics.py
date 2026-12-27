from pydantic import BaseModel

from eval.harness.matcher import CaseMatchResult


class RunMetrics(BaseModel):
    tp: int
    fp: int
    fn: int
    precision: float
    recall: float
    f05: float
    comments_per_pr: float
    comments_per_clean_pr: float
    cost_per_pr: float
    latency_ms_per_pr: float
    total_prs: int
    clean_prs: int


class MetricRange(BaseModel):
    min: float
    max: float
    mean: float


class AggregatedMetrics(BaseModel):
    precision: MetricRange
    recall: MetricRange
    f05: MetricRange
    comments_per_pr: MetricRange
    comments_per_clean_pr: MetricRange
    cost_per_pr: MetricRange
    latency_ms_per_pr: MetricRange


def compute_run_metrics(
    case_results: list[CaseMatchResult],
    *,
    total_cost_usd: float,
    total_latency_ms: float,
) -> RunMetrics:
    tp = sum(len(c.matches) for c in case_results)
    fp = sum(len(c.unmatched_finding_indices) for c in case_results)
    fn = sum(len(c.unmatched_expected_indices) for c in case_results)

    if tp + fp > 0:
        precision = tp / (tp + fp)
    else:
        precision = 1.0 if fn == 0 else 0.0

    if tp + fn > 0:
        recall = tp / (tp + fn)
    else:
        recall = 1.0

    beta_sq = 0.25  # F0.5 favours precision (beta = 0.5)
    denom = beta_sq * precision + recall
    f05 = ((1.0 + beta_sq) * precision * recall / denom) if denom > 0 else 0.0

    total_prs = len(case_results)
    clean_cases = [c for c in case_results if c.clean]
    clean_prs = len(clean_cases)

    total_posted = sum(c.posted_count for c in case_results)
    clean_posted = sum(c.posted_count for c in clean_cases)

    comments_per_pr = (total_posted / total_prs) if total_prs > 0 else 0.0
    comments_per_clean_pr = (clean_posted / clean_prs) if clean_prs > 0 else 0.0
    cost_per_pr = (total_cost_usd / total_prs) if total_prs > 0 else 0.0
    latency_ms_per_pr = (total_latency_ms / total_prs) if total_prs > 0 else 0.0

    return RunMetrics(
        tp=tp,
        fp=fp,
        fn=fn,
        precision=precision,
        recall=recall,
        f05=f05,
        comments_per_pr=comments_per_pr,
        comments_per_clean_pr=comments_per_clean_pr,
        cost_per_pr=cost_per_pr,
        latency_ms_per_pr=latency_ms_per_pr,
        total_prs=total_prs,
        clean_prs=clean_prs,
    )


def _range(values: list[float]) -> MetricRange:
    if not values:
        return MetricRange(min=0.0, max=0.0, mean=0.0)
    return MetricRange(
        min=min(values),
        max=max(values),
        mean=sum(values) / len(values),
    )


def aggregate_runs(runs: list[RunMetrics]) -> AggregatedMetrics:
    return AggregatedMetrics(
        precision=_range([r.precision for r in runs]),
        recall=_range([r.recall for r in runs]),
        f05=_range([r.f05 for r in runs]),
        comments_per_pr=_range([r.comments_per_pr for r in runs]),
        comments_per_clean_pr=_range([r.comments_per_clean_pr for r in runs]),
        cost_per_pr=_range([r.cost_per_pr for r in runs]),
        latency_ms_per_pr=_range([r.latency_ms_per_pr for r in runs]),
    )
