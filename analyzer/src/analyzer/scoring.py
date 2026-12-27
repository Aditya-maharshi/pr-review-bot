from collections.abc import Sequence
from typing import Literal

from pydantic import BaseModel

from analyzer.contracts import Category, Finding, Severity, Verdict

SEVERITY_SCORE: dict[Severity, float] = {
    "critical": 0.95,
    "high": 0.80,
    "medium": 0.60,
    "low": 0.35,
}

SEVERITY_RANK: dict[Severity, int] = {
    "critical": 4,
    "high": 3,
    "medium": 2,
    "low": 1,
}

VERDICT_MULTIPLIER: dict[Verdict, float] = {
    "confirmed": 1.0,
    "uncertain": 0.65,
    "refuted": 0.0,
}

ConfidenceLabel = Literal["high", "medium", "low"]


class CalibrationBand(BaseModel):
    low: float
    high: float
    total: int
    correct: int
    empirical_precision: float | None


def is_style_nit(finding: Finding) -> bool:
    """Identify low-value style nits that should never be posted."""
    if finding.category == "quality" and finding.severity == "low":
        return True
    if finding.severity == "low" and len(finding.failure_scenario.strip()) < 15:
        return True
    return False


def compute_score(
    finding: Finding,
    *,
    category_weights: dict[Category, float] | None = None,
) -> float:
    """Compute a deterministic ranking score in [0.0, 1.0].

    Combines severity, verifier verdict, evidence quality, and optional category history.
    """
    base = SEVERITY_SCORE[finding.severity]

    verdict_mult = VERDICT_MULTIPLIER[finding.verdict] if finding.verdict is not None else 0.85

    # Evidence quality bonus/penalty in [0.85, 1.05]
    evidence = 0.85
    if len(finding.anchor_text.strip()) >= 4:
        evidence += 0.08
    if len(finding.failure_scenario.strip()) >= 20:
        evidence += 0.07
    if finding.suggestion is not None and finding.suggestion.strip():
        evidence += 0.05

    cat_weight = (category_weights or {}).get(finding.category, 1.0)
    raw = base * verdict_mult * evidence * cat_weight
    return round(max(0.0, min(1.0, raw)), 4)


def confidence_label(score: float) -> ConfidenceLabel:
    """Human-facing confidence label for GitHub comments (never raw percentages)."""
    if score >= 0.75:
        return "high"
    if score >= 0.50:
        return "medium"
    return "low"


def score_and_cap(
    findings: list[Finding],
    *,
    threshold: float,
    max_comments: int,
    category_weights: dict[Category, float] | None = None,
) -> list[Finding]:
    """Drop refuted/style/below-threshold findings, rank the rest, and cap at max_comments."""
    scored: list[Finding] = []
    eligible_indices: list[int] = []

    for idx, finding in enumerate(findings):
        if finding.outcome == "dropped":
            scored.append(finding)
            continue

        if finding.verdict == "refuted":
            scored.append(
                finding.model_copy(
                    update={
                        "score": 0.0,
                        "outcome": "dropped",
                        "drop_reason": "refuted",
                    }
                )
            )
            continue

        if is_style_nit(finding):
            scored.append(
                finding.model_copy(
                    update={
                        "score": compute_score(finding, category_weights=category_weights),
                        "outcome": "dropped",
                        "drop_reason": "style",
                    }
                )
            )
            continue

        new_score = compute_score(finding, category_weights=category_weights)
        if new_score < threshold:
            scored.append(
                finding.model_copy(
                    update={
                        "score": new_score,
                        "outcome": "dropped",
                        "drop_reason": "below_threshold",
                    }
                )
            )
            continue

        scored.append(finding.model_copy(update={"score": new_score}))
        eligible_indices.append(idx)

    # Rank eligible findings by (score, severity_rank) descending; cap at max_comments
    eligible_indices.sort(
        key=lambda i: (scored[i].score, SEVERITY_RANK[scored[i].severity]),
        reverse=True,
    )
    over_cap_indices = set(eligible_indices[max(0, max_comments) :])

    final: list[Finding] = []
    for idx, finding in enumerate(scored):
        if idx in over_cap_indices:
            final.append(
                finding.model_copy(
                    update={"outcome": "dropped", "drop_reason": "over_cap"}
                )
            )
        else:
            final.append(finding)

    return final


def build_calibration_table(
    scored_outcomes: Sequence[tuple[float, bool]],
    *,
    band_edges: Sequence[float] = (0.0, 0.4, 0.6, 0.75, 0.9, 1.01),
) -> list[CalibrationBand]:
    """Compute empirical precision per score band from evaluation data."""
    bands: list[CalibrationBand] = []
    for lo, hi in zip(band_edges[:-1], band_edges[1:], strict=True):
        in_band = [correct for score, correct in scored_outcomes if lo <= score < hi]
        total = len(in_band)
        correct = sum(1 for c in in_band if c)
        bands.append(
            CalibrationBand(
                low=lo,
                high=min(hi, 1.0),
                total=total,
                correct=correct,
                empirical_precision=(correct / total) if total > 0 else None,
            )
        )
    return bands
