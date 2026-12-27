# Analyzer contract
`POST /v1/review` (header `X-Analyzer-Secret`)

**ReviewInput:** `{case_or_job_id, repo, title, body, head_sha, files: [{path, status, patch, new_content|null}], context: [{path, start_line, end_line, kind: definition|reference|similar|test|rules, text}], config: {reviewers: string[], threshold, max_comments}}`

**ReviewOutput:** `{findings: Finding[], skipped_files: [{path, reason}], usage: {input_tokens, output_tokens, calls}, prompt_hashes}`

**Finding:** `{reviewer, category: bug|security|performance|architecture|testing|quality, severity: critical|high|medium|low, path, anchor_text, start_line|null, end_line|null, title, explanation, failure_scenario, suggestion|null, verdict: confirmed|uncertain|refuted|null, score, fingerprint, outcome: post|dropped, drop_reason|null}`
`drop_reason`: schema, anchor_not_found, out_of_scope, duplicate, refuted, below_threshold, style, over_cap.

If a reviewer call fails, return the others and list the failure in `usage`; never invent an empty success for a fully failed run (502).

`POST /v1/embed` `{texts: string[] (max 64)}` -> `{vectors: number[][], model}`
