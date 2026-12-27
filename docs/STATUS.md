# Status
Current milestone: M1 (awaiting human-labelled dev cases & E0 baseline run)

| Milestone | State | Evidence | Open issues |
|---|---|---|---|
| M0 | Done | `scripts/check.ps1` passed (cargo clippy + 4 tests, ruff + mypy strict + 6 pytest, tsc --noEmit + vite build) | `docker` and `make` not installed on local Windows PATH (`docker-compose.yml` and `Makefile` created; `scripts/check.ps1` runs the same checks locally) |
| M1 | Ready for gate | `scripts/check.ps1` passed (4 Rust tests, 10 analyzer tests, 6 eval tests, ruff + mypy strict, tsc + vite build) | Human to fetch & label cases (`eval/tools/fetch_case.py`), then run E0 baseline (`eval.harness.runner --set dev --runs 3`) |

## Experiment log
| ID | Commit | Precision | Recall | F0.5 | Comments/clean PR | Cost/PR | Kept? |
|---|---|---|---|---|---|---|---|
