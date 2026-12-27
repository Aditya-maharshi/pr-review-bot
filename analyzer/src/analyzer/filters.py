import re
from dataclasses import dataclass, field

from analyzer.contracts import DiffFile, Finding, SkippedFile

HUNK_HEADER_RE = re.compile(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@")

LOCKFILE_NAMES = {
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "cargo.lock",
    "poetry.lock",
    "uv.lock",
    "pipfile.lock",
    "gemfile.lock",
    "composer.lock",
    "go.sum",
}

VENDOR_PREFIXES = (
    "vendor/",
    "third_party/",
    "node_modules/",
    "dist/",
    "build/",
    ".venv/",
)

GENERATED_SUFFIXES = (
    ".min.js",
    ".min.css",
    ".pb.go",
    "_pb2.py",
    ".generated.ts",
    ".generated.rs",
    ".snap",
)

BINARY_SUFFIXES = (
    ".png",
    ".jpg",
    ".jpeg",
    ".gif",
    ".webp",
    ".ico",
    ".pdf",
    ".zip",
    ".tar",
    ".gz",
    ".wasm",
    ".exe",
    ".dll",
    ".so",
    ".dylib",
    ".pyc",
)

MAX_PATCH_CHARS = 50_000
MAX_FILES_PER_REVIEW = 40


@dataclass(frozen=True)
class RightSideLine:
    line_no: int
    text: str
    is_added: bool


@dataclass
class ParsedFileDiff:
    path: str
    right_lines: list[RightSideLine] = field(default_factory=list)
    changed_right_lines: set[int] = field(default_factory=set)


def triage_files(files: list[DiffFile]) -> tuple[list[DiffFile], list[SkippedFile]]:
    """Filter out lockfiles, vendored, generated, binary, and oversized diffs."""
    kept: list[DiffFile] = []
    skipped: list[SkippedFile] = []

    for f in files:
        reason = _skip_reason(f)
        if reason is not None:
            skipped.append(SkippedFile(path=f.path, reason=reason))
        else:
            kept.append(f)

    if len(kept) > MAX_FILES_PER_REVIEW:
        # Prioritize non-test source files with smaller, reviewable patches
        kept.sort(key=lambda f: (_is_test_path(f.path), len(f.patch)))
        overflow = kept[MAX_FILES_PER_REVIEW:]
        kept = kept[:MAX_FILES_PER_REVIEW]
        for f in overflow:
            skipped.append(SkippedFile(path=f.path, reason="pr_too_large"))

    return kept, skipped


def _skip_reason(f: DiffFile) -> str | None:
    lower = f.path.lower()
    basename = lower.rsplit("/", 1)[-1]
    if basename in LOCKFILE_NAMES:
        return "lockfile"
    if any(lower.startswith(prefix) or f"/{prefix}" in lower for prefix in VENDOR_PREFIXES):
        return "vendored"
    if any(lower.endswith(suffix) for suffix in GENERATED_SUFFIXES):
        return "generated"
    if any(lower.endswith(suffix) for suffix in BINARY_SUFFIXES):
        return "binary"
    if not f.patch.strip():
        return "empty_patch"
    if len(f.patch) > MAX_PATCH_CHARS:
        return "diff_too_large"
    return None


def _is_test_path(path: str) -> bool:
    lower = path.lower()
    return (
        "/tests/" in f"/{lower}"
        or "/test/" in f"/{lower}"
        or lower.endswith("_test.py")
        or lower.endswith(".test.ts")
        or lower.endswith(".spec.ts")
    )


def parse_unified_diff(path: str, patch: str) -> ParsedFileDiff:
    """Parse a unified diff patch into RIGHT-side lines and changed line numbers."""
    parsed = ParsedFileDiff(path=path)
    cur_right: int | None = None
    pending_deletion_mark = False

    for raw_line in patch.splitlines():
        header = HUNK_HEADER_RE.match(raw_line)
        if header:
            cur_right = int(header.group(3))
            pending_deletion_mark = False
            continue
        if cur_right is None:
            continue
        if raw_line.startswith("\\ No newline"):
            continue
        if raw_line.startswith("+") and not raw_line.startswith("+++"):
            parsed.right_lines.append(
                RightSideLine(line_no=cur_right, text=raw_line[1:], is_added=True)
            )
            parsed.changed_right_lines.add(cur_right)
            cur_right += 1
            pending_deletion_mark = False
        elif raw_line.startswith("-") and not raw_line.startswith("---"):
            # Deletion exposes the adjacent right-side line (previous or next).
            if parsed.right_lines:
                parsed.changed_right_lines.add(parsed.right_lines[-1].line_no)
            pending_deletion_mark = True
        elif raw_line.startswith(" "):
            parsed.right_lines.append(
                RightSideLine(line_no=cur_right, text=raw_line[1:], is_added=False)
            )
            if pending_deletion_mark:
                parsed.changed_right_lines.add(cur_right)
                pending_deletion_mark = False
            cur_right += 1

    return parsed


def _normalize_ws(text: str) -> str:
    return re.sub(r"\s+", " ", text.strip())


def locate_anchor(anchor_text: str, diff: ParsedFileDiff) -> tuple[int, int] | None:
    """Locate anchor_text on the RIGHT side of the diff and return (start_line, end_line).

    Never trusts model-given line numbers.
    """
    raw_anchor_lines = [line for line in anchor_text.splitlines() if line.strip()]
    if not raw_anchor_lines or not diff.right_lines:
        return None

    # 1. Exact substring match for single-line anchors (preferring added lines)
    if len(raw_anchor_lines) == 1:
        needle = raw_anchor_lines[0].strip()
        norm_needle = _normalize_ws(needle)
        exact_matches = [
            rl for rl in diff.right_lines if needle in rl.text
        ]
        if exact_matches:
            chosen = next((m for m in exact_matches if m.is_added), exact_matches[0])
            return chosen.line_no, chosen.line_no

        norm_matches = [
            rl for rl in diff.right_lines if norm_needle and norm_needle in _normalize_ws(rl.text)
        ]
        if norm_matches:
            chosen = next((m for m in norm_matches if m.is_added), norm_matches[0])
            return chosen.line_no, chosen.line_no
        return None

    # 2. Multi-line contiguous block match on RIGHT-side lines (whitespace-normalized per line)
    norm_anchor = [_normalize_ws(line) for line in raw_anchor_lines]
    window = len(norm_anchor)
    best: tuple[int, int] | None = None

    for idx in range(len(diff.right_lines) - window + 1):
        slice_lines = diff.right_lines[idx : idx + window]
        # Must be contiguous line numbers on the RIGHT side
        if any(
            slice_lines[j].line_no != slice_lines[j - 1].line_no + 1
            for j in range(1, window)
        ):
            continue
        if all(
            norm_anchor[j] in _normalize_ws(slice_lines[j].text)
            for j in range(window)
        ):
            span = (slice_lines[0].line_no, slice_lines[-1].line_no)
            if any(line.is_added for line in slice_lines):
                return span
            if best is None:
                best = span

    return best


def apply_anchor_and_scope(
    findings: list[Finding],
    files: list[DiffFile],
) -> list[Finding]:
    """Derive line numbers from RIGHT-side diff anchors and enforce PR scope."""
    diffs = {f.path: parse_unified_diff(f.path, f.patch) for f in files}
    updated: list[Finding] = []

    for finding in findings:
        if finding.outcome == "dropped":
            updated.append(finding)
            continue

        file_diff = diffs.get(finding.path)
        if file_diff is None:
            updated.append(
                finding.model_copy(
                    update={
                        "start_line": None,
                        "end_line": None,
                        "outcome": "dropped",
                        "drop_reason": "anchor_not_found",
                    }
                )
            )
            continue

        span = locate_anchor(finding.anchor_text, file_diff)
        if span is None:
            updated.append(
                finding.model_copy(
                    update={
                        "start_line": None,
                        "end_line": None,
                        "outcome": "dropped",
                        "drop_reason": "anchor_not_found",
                    }
                )
            )
            continue

        start_line, end_line = span
        in_scope = any(
            line_no in file_diff.changed_right_lines
            for line_no in range(start_line, end_line + 1)
        )
        if not in_scope:
            updated.append(
                finding.model_copy(
                    update={
                        "start_line": start_line,
                        "end_line": end_line,
                        "outcome": "dropped",
                        "drop_reason": "out_of_scope",
                    }
                )
            )
            continue

        updated.append(
            finding.model_copy(
                update={
                    "start_line": start_line,
                    "end_line": end_line,
                }
            )
        )

    return updated


SEVERITY_RANK = {"critical": 4, "high": 3, "medium": 2, "low": 1}


def _claim_tokens(finding: Finding) -> set[str]:
    text = f"{finding.title} {finding.explanation}".lower()
    return {tok for tok in re.findall(r"[a-z0-9_]+", text) if len(tok) >= 3}


def _jaccard(a: set[str], b: set[str]) -> float:
    if not a or not b:
        return 0.0
    return len(a & b) / len(a | b)


def _lines_overlap(a: Finding, b: Finding, slack: int = 2) -> bool:
    if a.start_line is None or b.start_line is None:
        return False
    a_end = a.end_line if a.end_line is not None else a.start_line
    b_end = b.end_line if b.end_line is not None else b.start_line
    return a.start_line <= b_end + slack and b.start_line <= a_end + slack


def _support_key(finding: Finding) -> tuple[int, float, int]:
    return (
        SEVERITY_RANK.get(finding.severity, 0),
        finding.score,
        len(finding.failure_scenario.strip()) + len(finding.explanation.strip()),
    )


def deduplicate_findings(findings: list[Finding]) -> list[Finding]:
    """Keep the best-supported finding among overlapping duplicates; drop the rest."""
    active_indices = [i for i, f in enumerate(findings) if f.outcome == "post"]
    # Process highest-supported findings first so they become the retained representative
    ordered = sorted(active_indices, key=lambda idx: _support_key(findings[idx]), reverse=True)

    kept_indices: list[int] = []
    duplicate_indices: set[int] = set()

    for idx in ordered:
        cand = findings[idx]
        cand_tokens = _claim_tokens(cand)
        is_dup = False
        for kept_idx in kept_indices:
            kept = findings[kept_idx]
            if cand.path != kept.path:
                continue
            if cand.fingerprint == kept.fingerprint:
                is_dup = True
                break
            if _lines_overlap(cand, kept) and (
                cand.category == kept.category
                and _jaccard(cand_tokens, _claim_tokens(kept)) >= 0.35
            ):
                is_dup = True
                break
        if is_dup:
            duplicate_indices.add(idx)
        else:
            kept_indices.append(idx)

    result: list[Finding] = []
    for idx, finding in enumerate(findings):
        if idx in duplicate_indices:
            result.append(
                finding.model_copy(
                    update={"outcome": "dropped", "drop_reason": "duplicate"}
                )
            )
        else:
            result.append(finding)
    return result
