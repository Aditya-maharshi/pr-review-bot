from analyzer.contracts import Finding
from pydantic import BaseModel, Field

from eval.harness.judge import Judge
from eval.harness.models import ExpectedIssue


class MatchedPair(BaseModel):
    finding_index: int
    expected_index: int
    reason: str


class JudgeRecord(BaseModel):
    finding_index: int
    expected_index: int
    same_issue: bool
    reason: str


class ScoredFindingOutcome(BaseModel):
    score: float
    matched: bool


class CaseMatchResult(BaseModel):
    case_id: str
    clean: bool
    expected_count: int = 0
    matches: list[MatchedPair] = Field(default_factory=list)
    unmatched_finding_indices: list[int] = Field(default_factory=list)
    unmatched_expected_indices: list[int] = Field(default_factory=list)
    judge_records: list[JudgeRecord] = Field(default_factory=list)
    dropped_reasons: dict[str, int] = Field(default_factory=dict)
    posted_count: int = 0
    scored_outcomes: list[ScoredFindingOutcome] = Field(default_factory=list)


def line_ranges_within(
    a_start: int | None,
    a_end: int | None,
    b_start: int,
    b_end: int,
    tolerance: int = 3,
) -> bool:
    """Return True if [a_start, a_end] is within `tolerance` lines of [b_start, b_end]."""
    if a_start is None:
        return False
    norm_a_end = a_end if a_end is not None else a_start
    norm_b_end = max(b_start, b_end)
    lo_a, hi_a = (a_start, norm_a_end) if a_start <= norm_a_end else (norm_a_end, a_start)
    return lo_a <= norm_b_end + tolerance and b_start <= hi_a + tolerance


def _line_distance(finding: Finding, expected: ExpectedIssue) -> int:
    assert finding.start_line is not None
    f_start = finding.start_line
    f_end = finding.end_line if finding.end_line is not None else f_start
    if f_end < expected.start_line:
        return expected.start_line - f_end
    if expected.end_line < f_start:
        return f_start - expected.end_line
    return 0


def match_findings(
    *,
    case_id: str,
    clean: bool,
    findings: list[Finding],
    expected: list[ExpectedIssue],
    judge: Judge,
    line_tolerance: int = 3,
) -> CaseMatchResult:
    """One-to-one matching of posted findings to expected issues.

    Matches require same path, line range within `line_tolerance` (default 3),
    and agreement from `judge`.
    """
    dropped_reasons: dict[str, int] = {}
    posted_indices: list[int] = []
    for idx, finding in enumerate(findings):
        if finding.outcome == "post":
            posted_indices.append(idx)
        else:
            reason = finding.drop_reason or "unknown"
            dropped_reasons[reason] = dropped_reasons.get(reason, 0) + 1

    # Gather candidate pairs sorted by smallest line distance first for deterministic 1-to-1 matching
    candidates: list[tuple[int, int, int]] = []
    for f_idx in posted_indices:
        finding = findings[f_idx]
        for e_idx, exp in enumerate(expected):
            if finding.path != exp.path:
                continue
            if not line_ranges_within(
                finding.start_line,
                finding.end_line,
                exp.start_line,
                exp.end_line,
                tolerance=line_tolerance,
            ):
                continue
            candidates.append((_line_distance(finding, exp), f_idx, e_idx))

    candidates.sort(key=lambda item: (item[0], item[1], item[2]))

    matched_findings: set[int] = set()
    matched_expected: set[int] = set()
    matches: list[MatchedPair] = []
    judge_records: list[JudgeRecord] = []

    for _, f_idx, e_idx in candidates:
        if f_idx in matched_findings or e_idx in matched_expected:
            continue
        decision = judge.is_same_issue(findings[f_idx], expected[e_idx])
        judge_records.append(
            JudgeRecord(
                finding_index=f_idx,
                expected_index=e_idx,
                same_issue=decision.same_issue,
                reason=decision.reason,
            )
        )
        if decision.same_issue:
            matched_findings.add(f_idx)
            matched_expected.add(e_idx)
            matches.append(
                MatchedPair(
                    finding_index=f_idx,
                    expected_index=e_idx,
                    reason=decision.reason,
                )
            )

    unmatched_finding_indices = [idx for idx in posted_indices if idx not in matched_findings]
    unmatched_expected_indices = [idx for idx in range(len(expected)) if idx not in matched_expected]

    scored_outcomes = [
        ScoredFindingOutcome(
            score=findings[idx].score,
            matched=(idx in matched_findings),
        )
        for idx in posted_indices
    ]

    return CaseMatchResult(
        case_id=case_id,
        clean=clean,
        expected_count=len(expected),
        matches=matches,
        unmatched_finding_indices=unmatched_finding_indices,
        unmatched_expected_indices=unmatched_expected_indices,
        judge_records=judge_records,
        dropped_reasons=dropped_reasons,
        posted_count=len(posted_indices),
        scored_outcomes=scored_outcomes,
    )
