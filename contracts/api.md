# Core API
`POST /webhooks/github`: signature auth; 202 accepted, 200 duplicate or ignored, 401 bad signature.
Other routes need `Authorization: Bearer <ADMIN_TOKEN>`.
| Route | Returns |
|---|---|
| `GET /api/repos` | installed repos and index state |
| `GET /api/jobs?repo=` | `id, repo, pr_number, head_sha, status, posted, dropped, cost, created_at` |
| `GET /api/jobs/{id}` | job + all findings |
| `POST /api/jobs/{id}/rerun` | 202; only for `failed` jobs (409 otherwise); never posts twice for one sha |
| `POST /api/findings/{id}/feedback` | `{verdict: correct|wrong|not_useful, note?}` |
Job status: queued, running, posted, no_findings, superseded, skipped, failed.
