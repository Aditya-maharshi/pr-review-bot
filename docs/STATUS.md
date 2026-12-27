# Status
Current milestone: M1

| Milestone | State | Evidence | Open issues |
|---|---|---|---|
| M0 | Done | `scripts/check.ps1` passed (cargo clippy + 4 tests, ruff + mypy strict + 6 pytest, tsc --noEmit + vite build) | `docker` and `make` not installed on local Windows PATH (`docker-compose.yml` and `Makefile` created; `scripts/check.ps1` runs the same checks locally) |

## Experiment log
| ID | Commit | Precision | Recall | F0.5 | Comments/clean PR | Cost/PR | Kept? |
|---|---|---|---|---|---|---|---|
