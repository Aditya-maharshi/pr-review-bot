from pathlib import Path

from analyzer.contracts import Category, ReviewInput, Severity
from pydantic import BaseModel, Field


class ExpectedIssue(BaseModel):
    path: str
    start_line: int
    end_line: int
    category: Category
    severity: Severity
    description: str


class CaseMeta(BaseModel):
    source: str
    licence: str = "unknown"
    clean: bool = False


class EvalCase(BaseModel):
    case_id: str
    input: ReviewInput
    expected: list[ExpectedIssue] = Field(default_factory=list)
    meta: CaseMeta


def load_cases(cases_dir: Path) -> list[EvalCase]:
    """Load all evaluation cases from subdirectories of cases_dir."""
    if not cases_dir.is_dir():
        return []

    cases: list[EvalCase] = []
    for entry in sorted(cases_dir.iterdir()):
        if not entry.is_dir():
            continue
        input_path = entry / "input.json"
        expected_path = entry / "expected.json"
        meta_path = entry / "meta.json"
        if not (input_path.is_file() and expected_path.is_file() and meta_path.is_file()):
            continue

        review_input = ReviewInput.model_validate_json(input_path.read_text(encoding="utf-8"))
        raw_expected = expected_path.read_text(encoding="utf-8")
        expected = [
            ExpectedIssue.model_validate(item)
            for item in _parse_json_list(raw_expected, expected_path)
        ]
        meta = CaseMeta.model_validate_json(meta_path.read_text(encoding="utf-8"))
        cases.append(
            EvalCase(
                case_id=entry.name,
                input=review_input,
                expected=expected,
                meta=meta,
            )
        )
    return cases


def _parse_json_list(raw: str, path: Path) -> list[object]:
    import json

    data = json.loads(raw)
    if not isinstance(data, list):
        raise TypeError(f"{path} must contain a JSON array")
    return data
