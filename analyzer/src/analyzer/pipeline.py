import hashlib
import re

from pydantic import BaseModel, Field, ValidationError

from analyzer.contracts import (
    Category,
    DiffFile,
    Finding,
    ReviewInput,
    ReviewOutput,
    Severity,
    SkippedFile,
    Usage,
)
from analyzer.filters import apply_anchor_and_scope, deduplicate_findings, triage_files
from analyzer.llm import FakeLLM, LLMClient, get_review_model
from analyzer.prompts import load_prompt
from analyzer.scoring import score_and_cap
from analyzer.verifier import verify_findings


class AllReviewersFailedError(RuntimeError):
    """Raised when every requested reviewer call fails."""

    def __init__(self, failures: list[str]) -> None:
        super().__init__("; ".join(failures))
        self.failures = failures


class CandidateFinding(BaseModel):
    category: Category
    severity: Severity
    path: str
    anchor_text: str
    start_line: int | None = None
    end_line: int | None = None
    title: str
    explanation: str
    failure_scenario: str
    suggestion: str | None = None
    score: float = Field(default=0.5, ge=0.0, le=1.0)


class ReviewerPayload(BaseModel):
    findings: list[CandidateFinding] = Field(default_factory=list)


def fingerprint_finding(category: str, path: str, anchor_text: str) -> str:
    """Stable fingerprint = hash(category, path, normalized anchor text)."""
    normalized = re.sub(r"\s+", " ", anchor_text.strip())
    raw = f"{category}|{path}|{normalized}".encode()
    return hashlib.sha256(raw).hexdigest()[:16]


def format_diff_only_prompt(
    review_input: ReviewInput,
    files: list[DiffFile] | None = None,
    *,
    include_context: bool = False,
) -> str:
    """Format PR title, body, diffs, and optional repo context inside untrusted-data delimiters."""
    active_files = files if files is not None else review_input.files
    parts = [
        "<pr_data>",
        f"repo: {review_input.repo}",
        f"head_sha: {review_input.head_sha}",
        f"title: {review_input.title}",
        "body:",
        review_input.body,
        "",
        "files:",
    ]
    for f in active_files:
        parts.append(f"--- file: {f.path} (status: {f.status}) ---")
        parts.append(f.patch)

    if include_context and review_input.context:
        parts.append("")
        parts.append("<repo_context>")
        for snippet in review_input.context:
            parts.append(
                f"--- [{snippet.kind}] {snippet.path}:{snippet.start_line}-{snippet.end_line} ---"
            )
            parts.append(snippet.text)
        parts.append("</repo_context>")

    parts.append("</pr_data>")
    return "\n".join(parts)


def _strip_json_fences(text: str) -> str:
    stripped = text.strip()
    if stripped.startswith("```"):
        lines = stripped.splitlines()
        if lines and lines[0].startswith("```"):
            lines = lines[1:]
        if lines and lines[-1].strip() == "```":
            lines = lines[:-1]
        return "\n".join(lines).strip()
    return stripped


def _parse_reviewer_payload(raw_text: str) -> ReviewerPayload:
    cleaned = _strip_json_fences(raw_text)
    return ReviewerPayload.model_validate_json(cleaned)


def _run_single_reviewer(
    *,
    reviewer_name: str,
    prompt_text: str,
    user_prompt: str,
    model: str,
    client: LLMClient,
    usage: Usage,
) -> list[Finding]:
    """Call reviewer LLM, retrying once on schema error before dropping."""
    last_error: str | None = None
    current_user_prompt = user_prompt

    for attempt in range(2):
        response = client.complete(
            system_prompt=prompt_text,
            user_prompt=current_user_prompt,
            model=model,
        )
        usage.calls += 1
        usage.input_tokens += response.input_tokens
        usage.output_tokens += response.output_tokens

        try:
            payload = _parse_reviewer_payload(response.text)
        except (ValidationError, ValueError) as exc:
            last_error = str(exc)
            if attempt == 0:
                current_user_prompt = (
                    f"{user_prompt}\n\n"
                    'Your previous response was not valid JSON matching {"findings": [...]}. '
                    "Return ONLY valid JSON."
                )
                continue
            return [
                Finding(
                    reviewer=reviewer_name,
                    category="quality",
                    severity="low",
                    path="",
                    anchor_text="",
                    start_line=None,
                    end_line=None,
                    title="Invalid reviewer schema output",
                    explanation=(
                        f"Reviewer output failed schema validation after retry: {last_error}"
                    ),
                    failure_scenario="Unable to parse structured findings from model response.",
                    suggestion=None,
                    verdict=None,
                    score=0.0,
                    fingerprint=fingerprint_finding("quality", "", f"schema-error:{reviewer_name}"),
                    outcome="dropped",
                    drop_reason="schema",
                )
            ]

        return [
            Finding(
                reviewer=reviewer_name,
                category=item.category,
                severity=item.severity,
                path=item.path,
                anchor_text=item.anchor_text,
                start_line=item.start_line,
                end_line=item.end_line,
                title=item.title,
                explanation=item.explanation,
                failure_scenario=item.failure_scenario,
                suggestion=item.suggestion,
                verdict=None,
                score=item.score,
                fingerprint=fingerprint_finding(item.category, item.path, item.anchor_text),
                outcome="post",
                drop_reason=None,
            )
            for item in payload.findings
        ]

    return []


def review(
    review_input: ReviewInput,
    llm: LLMClient | None = None,
    *,
    verify_llm: LLMClient | None = None,
    enable_triage: bool = True,
    enable_filters: bool = True,
    enable_verifier: bool = True,
    enable_scoring: bool = True,
    enable_context: bool = True,
) -> ReviewOutput:
    """Single entrypoint for production and evaluation review runs."""
    client: LLMClient = llm if llm is not None else FakeLLM()
    verifier_client: LLMClient = verify_llm if verify_llm is not None else client
    model = get_review_model()

    if enable_triage:
        active_files, skipped_files = triage_files(review_input.files)
    else:
        active_files = list(review_input.files)
        skipped_files = []

    if not active_files:
        return ReviewOutput(
            findings=[],
            skipped_files=skipped_files,
            usage=Usage(),
            prompt_hashes={},
        )

    reviewers = review_input.config.reviewers or ["general"]
    usage = Usage()
    prompt_hashes: dict[str, str] = {}
    all_findings: list[Finding] = []
    succeeded = 0

    user_prompt = format_diff_only_prompt(
        review_input,
        files=active_files,
        include_context=enable_context,
    )

    for reviewer_name in reviewers:
        try:
            prompt_text, prompt_hash = load_prompt(reviewer_name)
        except FileNotFoundError as exc:
            usage.failures.append(f"{reviewer_name}: {exc}")
            continue

        prompt_hashes[reviewer_name] = prompt_hash
        try:
            reviewer_findings = _run_single_reviewer(
                reviewer_name=reviewer_name,
                prompt_text=prompt_text,
                user_prompt=user_prompt,
                model=model,
                client=client,
                usage=usage,
            )
        except Exception as exc:
            usage.failures.append(f"{reviewer_name}: {exc}")
            continue

        all_findings.extend(reviewer_findings)
        succeeded += 1

    if succeeded == 0 and usage.failures:
        raise AllReviewersFailedError(usage.failures)

    if enable_filters:
        all_findings = apply_anchor_and_scope(all_findings, active_files)
        all_findings = deduplicate_findings(all_findings)

    if enable_verifier:
        all_findings = verify_findings(
            all_findings,
            active_files,
            client=verifier_client,
            usage=usage,
            prompt_hashes=prompt_hashes,
        )

    if enable_scoring:
        all_findings = score_and_cap(
            all_findings,
            threshold=review_input.config.threshold,
            max_comments=review_input.config.max_comments,
        )

    return ReviewOutput(
        findings=all_findings,
        skipped_files=skipped_files if isinstance(skipped_files, list) else list(skipped_files),
        usage=usage,
        prompt_hashes=prompt_hashes,
    )


__all__ = [
    "AllReviewersFailedError",
    "CandidateFinding",
    "ReviewerPayload",
    "SkippedFile",
    "fingerprint_finding",
    "format_diff_only_prompt",
    "review",
]
