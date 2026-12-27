from typing import Literal

from pydantic import BaseModel, Field

ContextKind = Literal["definition", "reference", "similar", "test", "rules"]
Category = Literal["bug", "security", "performance", "architecture", "testing", "quality"]
Severity = Literal["critical", "high", "medium", "low"]
Verdict = Literal["confirmed", "uncertain", "refuted"]
Outcome = Literal["post", "dropped"]
DropReason = Literal[
    "schema",
    "anchor_not_found",
    "out_of_scope",
    "duplicate",
    "refuted",
    "below_threshold",
    "style",
    "over_cap",
]


class DiffFile(BaseModel):
    path: str
    status: str
    patch: str
    new_content: str | None = None


class ContextSnippet(BaseModel):
    path: str
    start_line: int
    end_line: int
    kind: ContextKind
    text: str


class ReviewConfig(BaseModel):
    reviewers: list[str]
    threshold: float = 0.5
    max_comments: int = 8


class ReviewInput(BaseModel):
    case_or_job_id: str
    repo: str
    title: str
    body: str
    head_sha: str
    files: list[DiffFile]
    context: list[ContextSnippet] = Field(default_factory=list)
    config: ReviewConfig


class Finding(BaseModel):
    reviewer: str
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
    verdict: Verdict | None = None
    score: float
    fingerprint: str
    outcome: Outcome
    drop_reason: DropReason | None = None


class SkippedFile(BaseModel):
    path: str
    reason: str


class Usage(BaseModel):
    input_tokens: int = 0
    output_tokens: int = 0
    calls: int = 0
    failures: list[str] = Field(default_factory=list)


class ReviewOutput(BaseModel):
    findings: list[Finding] = Field(default_factory=list)
    skipped_files: list[SkippedFile] = Field(default_factory=list)
    usage: Usage = Field(default_factory=Usage)
    prompt_hashes: dict[str, str] = Field(default_factory=dict)


class EmbedRequest(BaseModel):
    texts: list[str] = Field(max_length=64)


class EmbedResponse(BaseModel):
    vectors: list[list[float]]
    model: str
