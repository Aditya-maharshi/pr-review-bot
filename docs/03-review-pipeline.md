# Review pipeline
1. **Triage:** skip drafts, generated files, lockfiles, vendored code, binaries. Too large: review the highest-risk files and say what was skipped.
2. **Context:** per changed hunk, gather symbols, callers, tests, base-branch rules.
3. **Reviewers:** each returns JSON candidates. Allowed to return none.
4. **Schema check:** invalid output retried once, then dropped.
5. **Anchor check:** the finding must quote `anchor_text`. Code locates that text on the RIGHT side of the diff and derives the line numbers. Model-given line numbers are never trusted. Not found: drop.
6. **Scope check:** the problem must be introduced or exposed by this PR.
7. **Dedupe:** same file and overlapping lines with similar claim; keep the best supported, record the others.
8. **Verify:** a separate call gets the claim and code, not the reviewer's reasoning, and tries to disprove it. Result: `confirmed`, `uncertain`, `refuted`.
9. **Score and rank:** verdict, severity, category history, evidence quality. Drop `refuted`; drop style nits.
10. **Cap and post:** above threshold, top 8 inline. Recheck head sha first.

## Confidence
A model's self-rating is not a probability. The score is for ranking until the calibration table (share of findings that were correct in each score band, on eval data) supports reading it as one. Show "high / medium" in GitHub, not a percentage.

## Comment format
Severity and category; the problem; a concrete failure scenario; a fix. A `suggestion` block only if the replacement covers exactly the anchored lines. Dropped findings never go to GitHub.

## Repeat suppression
Fingerprint = hash(category, path, normalized anchor text). Never post the same fingerprint twice on a PR.
