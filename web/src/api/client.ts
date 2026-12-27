import type {
  EvalReportSummary,
  FeedbackRequest,
  JobDetail,
  JobSummary,
  RepoSummary,
} from "../types/api";

const DEFAULT_API_BASE = (import.meta.env.VITE_API_URL as string | undefined) ?? "";

async function apiFetch<T>(
  path: string,
  token: string,
  init?: RequestInit,
): Promise<T> {
  const headers = new Headers(init?.headers);
  if (token) {
    headers.set("Authorization", `Bearer ${token}`);
  }
  if (init?.body && !headers.has("Content-Type")) {
    headers.set("Content-Type", "application/json");
  }
  const resp = await fetch(`${DEFAULT_API_BASE}${path}`, {
    ...init,
    headers,
  });
  if (!resp.ok) {
    const text = await resp.text();
    throw new Error(`HTTP ${resp.status}: ${text || resp.statusText}`);
  }
  return (await resp.json()) as T;
}

export function fetchRepos(token: string): Promise<RepoSummary[]> {
  return apiFetch<RepoSummary[]>("/api/repos", token);
}

export function fetchJobs(token: string, repo?: string): Promise<JobSummary[]> {
  const qs = repo && repo.trim() ? `?repo=${encodeURIComponent(repo.trim())}` : "";
  return apiFetch<JobSummary[]>(`/api/jobs${qs}`, token);
}

export function fetchJobDetail(token: string, id: string): Promise<JobDetail> {
  return apiFetch<JobDetail>(`/api/jobs/${encodeURIComponent(id)}`, token);
}

export function rerunJob(token: string, id: string): Promise<{ status: string; job_id: string }> {
  return apiFetch<{ status: string; job_id: string }>(
    `/api/jobs/${encodeURIComponent(id)}/rerun`,
    token,
    { method: "POST" },
  );
}

export function submitFeedback(
  token: string,
  findingId: string,
  payload: FeedbackRequest,
): Promise<{ id: string; finding_id: string }> {
  return apiFetch<{ id: string; finding_id: string }>(
    `/api/findings/${encodeURIComponent(findingId)}/feedback`,
    token,
    {
      method: "POST",
      body: JSON.stringify(payload),
    },
  );
}

export function fetchEvalResults(token: string): Promise<EvalReportSummary[]> {
  return apiFetch<EvalReportSummary[]>("/api/eval-results", token);
}
