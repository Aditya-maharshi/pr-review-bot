import argparse
import base64
import json
import os
from pathlib import Path
from typing import Any

import httpx
from analyzer.contracts import DiffFile, ReviewConfig, ReviewInput

from eval.harness.models import CaseMeta

MAX_FILE_BYTES = 200_000


def build_case_bundle(
    *,
    case_id: str,
    repo: str,
    pr_number: int,
    pr_data: dict[str, Any],
    files_data: list[dict[str, Any]],
    file_contents: dict[str, str | None],
    licence: str = "unknown",
    clean: bool = False,
) -> tuple[ReviewInput, list[dict[str, Any]], CaseMeta]:
    """Build (input, empty_expected, meta) objects from GitHub PR API payloads."""
    head_sha = str(pr_data["head"]["sha"])
    title = str(pr_data.get("title") or "")
    body = str(pr_data.get("body") or "")

    diff_files: list[DiffFile] = []
    for item in files_data:
        path = str(item["filename"])
        status = str(item.get("status") or "modified")
        patch = str(item.get("patch") or "")
        diff_files.append(
            DiffFile(
                path=path,
                status=status,
                patch=patch,
                new_content=file_contents.get(path),
            )
        )

    review_input = ReviewInput(
        case_or_job_id=case_id,
        repo=repo,
        title=title,
        body=body,
        head_sha=head_sha,
        files=diff_files,
        context=[],
        config=ReviewConfig(reviewers=["general"], threshold=0.5, max_comments=8),
    )
    meta = CaseMeta(
        source=f"https://github.com/{repo}/pull/{pr_number}",
        licence=licence,
        clean=clean,
    )
    # expected.json is ALWAYS left empty for human labelling.
    return review_input, [], meta


def write_case_dir(
    out_dir: Path,
    *,
    case_id: str,
    review_input: ReviewInput,
    expected: list[dict[str, Any]],
    meta: CaseMeta,
) -> Path:
    case_dir = out_dir / case_id
    case_dir.mkdir(parents=True, exist_ok=True)
    (case_dir / "input.json").write_text(review_input.model_dump_json(indent=2), encoding="utf-8")
    (case_dir / "expected.json").write_text(json.dumps(expected, indent=2) + "\n", encoding="utf-8")
    (case_dir / "meta.json").write_text(meta.model_dump_json(indent=2), encoding="utf-8")
    return case_dir


def _github_headers() -> dict[str, str]:
    headers = {
        "Accept": "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28",
    }
    token = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN")
    if token:
        headers["Authorization"] = f"Bearer {token}"
    return headers


def fetch_pr_from_github(
    *,
    repo: str,
    pr_number: int,
    timeout_seconds: float = 30.0,
) -> tuple[dict[str, Any], list[dict[str, Any]], dict[str, str | None], str]:
    base = f"https://api.github.com/repos/{repo}"
    headers = _github_headers()
    with httpx.Client(timeout=timeout_seconds, headers=headers) as client:
        repo_resp = client.get(base)
        repo_resp.raise_for_status()
        repo_json = repo_resp.json()
        licence = str((repo_json.get("license") or {}).get("spdx_id") or "unknown")

        pr_resp = client.get(f"{base}/pulls/{pr_number}")
        pr_resp.raise_for_status()
        pr_data: dict[str, Any] = pr_resp.json()
        head_sha = str(pr_data["head"]["sha"])

        files_data: list[dict[str, Any]] = []
        page = 1
        while True:
            files_resp = client.get(
                f"{base}/pulls/{pr_number}/files",
                params={"per_page": 100, "page": page},
            )
            files_resp.raise_for_status()
            batch = files_resp.json()
            if not batch:
                break
            files_data.extend(batch)
            if len(batch) < 100:
                break
            page += 1

        file_contents: dict[str, str | None] = {}
        for item in files_data:
            path = str(item["filename"])
            if item.get("status") == "removed":
                file_contents[path] = None
                continue
            content_resp = client.get(f"{base}/contents/{path}", params={"ref": head_sha})
            if content_resp.status_code != 200:
                file_contents[path] = None
                continue
            c_json = content_resp.json()
            if (
                isinstance(c_json, dict)
                and c_json.get("encoding") == "base64"
                and int(c_json.get("size", 0)) <= MAX_FILE_BYTES
            ):
                raw = base64.b64decode(str(c_json.get("content", "")))
                file_contents[path] = raw.decode("utf-8", errors="replace")
            else:
                file_contents[path] = None

    return pr_data, files_data, file_contents, licence


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Fetch a GitHub PR into an eval case folder (expected.json left empty)."
    )
    parser.add_argument("--repo", required=True, help="GitHub owner/repo")
    parser.add_argument("--pr", required=True, type=int, help="Pull request number")
    parser.add_argument("--case-id", default=None, help="Output folder name (default: repo_pr)")
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=Path("eval/cases"),
        help="Destination directory (default: eval/cases)",
    )
    parser.add_argument(
        "--clean",
        action="store_true",
        help="Mark meta.json clean=true (for clean PRs with no known bugs)",
    )
    args = parser.parse_args(argv)

    case_id = args.case_id or f"{args.repo.replace('/', '_')}_pr{args.pr}"
    pr_data, files_data, file_contents, licence = fetch_pr_from_github(
        repo=args.repo,
        pr_number=args.pr,
    )
    review_input, expected, meta = build_case_bundle(
        case_id=case_id,
        repo=args.repo,
        pr_number=args.pr,
        pr_data=pr_data,
        files_data=files_data,
        file_contents=file_contents,
        licence=licence,
        clean=args.clean,
    )
    written = write_case_dir(
        args.out_dir,
        case_id=case_id,
        review_input=review_input,
        expected=expected,
        meta=meta,
    )
    print(f"Wrote case to {written} (expected.json is empty; label by hand).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
