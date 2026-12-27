# Status
Current milestone: M3 (code complete; awaiting live test-repo verification)

| Milestone | State | Evidence | Open issues |
|---|---|---|---|
| M0 | Done | `scripts/check.ps1` passed (cargo clippy + 4 tests, ruff + mypy strict + 6 pytest, tsc --noEmit + vite build) | `docker` and `make` not installed on local Windows PATH (`docker-compose.yml` and `Makefile` created; `scripts/check.ps1` runs the same checks locally) |
| M1 | Ready for gate | `scripts/check.ps1` passed (4 Rust tests, 10 analyzer tests, 6 eval tests, ruff + mypy strict, tsc + vite build) | Human to fetch & label cases (`eval/tools/fetch_case.py`), then run E0 baseline |
| M2 | Ready for gate | `scripts/check.ps1` passed (4 Rust tests, 16 analyzer tests, 6 eval tests, ruff + mypy strict, tsc + vite build) | Human to run 3-run ablation (`eval.harness.runner --set dev --ablation --runs 3`) once dev cases are labelled |
| M3 | Ready for gate | `scripts/check.ps1` passed (8 Rust tests incl. crash-mid-job idempotency & webhook HMAC, 16 analyzer tests, 6 eval tests, tsc + vite build) | Human to test with a real GitHub App, Postgres, and test repo (kill worker mid-job, verify one review only) |

## Experiment log
| ID | Commit | Precision | Recall | F0.5 | Comments/clean PR | Cost/PR | Kept? |
|---|---|---|---|---|---|---|---|
