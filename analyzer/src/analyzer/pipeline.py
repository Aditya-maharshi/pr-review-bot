from analyzer.contracts import ReviewInput, ReviewOutput, Usage
from analyzer.llm import FakeLLM, LLMClient, get_review_model
from analyzer.prompts import load_prompt


class AllReviewersFailedError(RuntimeError):
    """Raised when every requested reviewer call fails."""

    def __init__(self, failures: list[str]) -> None:
        super().__init__("; ".join(failures))
        self.failures = failures


def review(review_input: ReviewInput, llm: LLMClient | None = None) -> ReviewOutput:
    """Single entrypoint for production and evaluation review runs."""
    client: LLMClient = llm if llm is not None else FakeLLM()
    model = get_review_model()

    reviewers = review_input.config.reviewers or ["general"]
    usage = Usage()
    prompt_hashes: dict[str, str] = {}
    succeeded = 0

    user_prompt = review_input.model_dump_json()

    for reviewer_name in reviewers:
        try:
            prompt_text, prompt_hash = load_prompt(reviewer_name)
        except FileNotFoundError as exc:
            usage.failures.append(f"{reviewer_name}: {exc}")
            continue

        prompt_hashes[reviewer_name] = prompt_hash
        try:
            response = client.complete(
                system_prompt=prompt_text,
                user_prompt=user_prompt,
                model=model,
            )
        except Exception as exc:
            usage.failures.append(f"{reviewer_name}: {exc}")
            continue

        usage.calls += 1
        usage.input_tokens += response.input_tokens
        usage.output_tokens += response.output_tokens
        succeeded += 1

    if succeeded == 0 and usage.failures:
        raise AllReviewersFailedError(usage.failures)

    return ReviewOutput(
        findings=[],
        skipped_files=[],
        usage=usage,
        prompt_hashes=prompt_hashes,
    )
