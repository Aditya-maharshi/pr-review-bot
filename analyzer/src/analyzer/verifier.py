import json

from pydantic import BaseModel, ValidationError

from analyzer.contracts import DiffFile, Finding, Usage, Verdict
from analyzer.llm import LLMClient, get_verify_model
from analyzer.prompts import load_prompt


class VerifierPayload(BaseModel):
    verdict: Verdict
    reason: str = ""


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


def format_verifier_prompt(finding: Finding, file_diff: DiffFile | None) -> str:
    """Build verifier prompt with claim + code only (intentionally omitting reviewer reasoning)."""
    claim = {
        "category": finding.category,
        "severity": finding.severity,
        "path": finding.path,
        "start_line": finding.start_line,
        "end_line": finding.end_line,
        "anchor_text": finding.anchor_text,
        "title": finding.title,
        "failure_scenario": finding.failure_scenario,
    }
    patch = file_diff.patch if file_diff is not None else ""
    parts = [
        "<verify_data>",
        "claim:",
        json.dumps(claim, indent=2),
        "",
        f"diff ({finding.path}):",
        patch,
        "</verify_data>",
    ]
    return "\n".join(parts)


def verify_findings(
    findings: list[Finding],
    files: list[DiffFile],
    *,
    client: LLMClient,
    usage: Usage,
    prompt_hashes: dict[str, str],
) -> list[Finding]:
    """Run adversarial disprove pass on each active (`outcome == 'post'`) finding."""
    active_count = sum(1 for f in findings if f.outcome == "post")
    if active_count == 0:
        return findings

    prompt_text, prompt_hash = load_prompt("verifier")
    prompt_hashes["verifier"] = prompt_hash
    model = get_verify_model()
    files_by_path = {f.path: f for f in files}

    verified: list[Finding] = []
    for finding in findings:
        if finding.outcome != "post":
            verified.append(finding)
            continue

        verdict = _verify_one(
            finding=finding,
            file_diff=files_by_path.get(finding.path),
            prompt_text=prompt_text,
            model=model,
            client=client,
            usage=usage,
        )
        verified.append(finding.model_copy(update={"verdict": verdict}))

    return verified


def _verify_one(
    *,
    finding: Finding,
    file_diff: DiffFile | None,
    prompt_text: str,
    model: str,
    client: LLMClient,
    usage: Usage,
) -> Verdict:
    base_prompt = format_verifier_prompt(finding, file_diff)
    current_prompt = base_prompt

    for attempt in range(2):
        try:
            response = client.complete(
                system_prompt=prompt_text,
                user_prompt=current_prompt,
                model=model,
            )
        except Exception as exc:
            usage.failures.append(f"verifier({finding.path}): {exc}")
            return "uncertain"

        usage.calls += 1
        usage.input_tokens += response.input_tokens
        usage.output_tokens += response.output_tokens

        try:
            parsed = VerifierPayload.model_validate_json(_strip_json_fences(response.text))
            return parsed.verdict
        except (ValidationError, ValueError):
            if attempt == 0:
                current_prompt = (
                    f"{base_prompt}\n\n"
                    'Return ONLY valid JSON: {"verdict": "confirmed|uncertain|refuted", '
                    '"reason": "..."}.'
                )
                continue
            return "uncertain"

    return "uncertain"
