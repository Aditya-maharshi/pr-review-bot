# Status
Current milestone: M2 (code complete; awaiting dev-set E0/E1/E2 ablation runs)

| Milestone | State | Evidence | Open issues |
|---|---|---|---|
| M0 | Done | `scripts/check.ps1` passed (cargo clippy + 4 tests, ruff + mypy strict + 6 pytest, tsc --noEmit + vite build) | `docker` and `make` not installed on local Windows PATH (`docker-compose.yml` and `Makefile` created; `scripts/check.ps1` runs the same checks locally) |
| M1 | Ready for gate | `scripts/check.ps1` passed (4 Rust tests, 10 analyzer tests, 6 eval tests, ruff + mypy strict, tsc + vite build) | Human to fetch & label cases (`eval/tools/fetch_case.py`), then run E0 baseline |
| M2 | Ready for gate | `scripts/check.ps1` passed (4 Rust tests, 16 analyzer tests, 6 eval tests, ruff + mypy strict, tsc + vite build) | Human to run 3-run ablation (`eval.harness.runner --set dev --ablation --runs 3`) once dev cases are labelled |

## Experiment log
| ID | Commit | Precision | Recall | F0.5 | Comments/clean PR | Cost/PR | Kept? |
|---|---|---|---|---|---|---|---|
