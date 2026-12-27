# Status
Current milestone: M6 (all milestones M0–M6 code complete; awaiting human eval & deployment gates)

| Milestone | State | Evidence | Open issues |
|---|---|---|---|
| M0 | Done | `scripts/check.ps1` passed (cargo clippy + 4 tests, ruff + mypy strict + 6 pytest, tsc --noEmit + vite build) | `docker` and `make` not installed on local Windows PATH (`docker-compose.yml` and `Makefile` created; `scripts/check.ps1` runs the same checks locally) |
| M1 | Ready for gate | `scripts/check.ps1` passed (4 Rust tests, 10 analyzer tests, 6 eval tests, ruff + mypy strict, tsc + vite build) | Human to fetch & label cases (`eval/tools/fetch_case.py`), then run E0 baseline |
| M2 | Ready for gate | `scripts/check.ps1` passed (4 Rust tests, 16 analyzer tests, 6 eval tests, ruff + mypy strict, tsc + vite build) | Human to run 3-run ablation (`eval.harness.runner --set dev --ablation --runs 3`) once dev cases are labelled |
| M3 | Ready for gate | `scripts/check.ps1` passed (8 Rust tests incl. crash-mid-job idempotency & webhook HMAC, 16 analyzer tests, 6 eval tests, tsc + vite build) | Human to test with a real GitHub App, Postgres, and test repo (kill worker mid-job, verify one review only) |
| M4 | Ready for gate | `scripts/check.ps1` passed (11 Rust tests incl. tree-sitter Rust/Python/TS & hybrid retrieval, 17 analyzer tests, 6 eval tests, tsc + vite build) | Human to run `server snapshot` on dev cases and compare E2 vs E3 (`--ablation`) to decide keep/remove |
| M5 | Ready for gate | `scripts/check.ps1` passed (11 Rust tests, 19 analyzer tests incl. all 5 specialist prompts & partial failure, 8 eval tests incl. threshold sweep, tsc + vite build) | Human to run E4a–d one at a time on dev, run `eval.harness.tune`, keep/drop specialists on evidence, then run holdout outside repo |
| M6 | Ready for gate | `scripts/check.ps1` passed (12 Rust tests incl. bearer auth, rerun 202/409, feedback 201; 19 analyzer tests; 8 eval tests; tsc --noEmit + vite build) | Human to deploy (`docker compose --profile full up --build`) and install GitHub App on a real repo |

## Experiment log
| ID | Commit | Precision | Recall | F0.5 | Comments/clean PR | Cost/PR | Kept? |
|---|---|---|---|---|---|---|---|
