import { useCallback, useEffect, useState } from "react";
import {
  fetchEvalResults,
  fetchJobDetail,
  fetchJobs,
  fetchRepos,
  rerunJob,
  submitFeedback,
} from "./api/client";
import type {
  EvalReportSummary,
  FeedbackVerdict,
  JobDetail,
  JobSummary,
  RepoSummary,
  StoredFindingView,
} from "./types/api";

type Tab = "jobs" | "repos" | "evals";

export function App() {
  const [token, setToken] = useState<string>(
    () => window.sessionStorage.getItem("prr_admin_token") ?? "",
  );
  const [tab, setTab] = useState<Tab>("jobs");
  const [repoFilter, setRepoFilter] = useState("");
  const [jobs, setJobs] = useState<JobSummary[]>([]);
  const [repos, setRepos] = useState<RepoSummary[]>([]);
  const [evals, setEvals] = useState<EvalReportSummary[]>([]);
  const [selectedJob, setSelectedJob] = useState<JobDetail | null>(null);
  const [findingFilter, setFindingFilter] = useState<"all" | "post" | "dropped">("all");
  const [feedbackSent, setFeedbackSent] = useState<Record<string, FeedbackVerdict>>({});
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  const saveToken = (next: string) => {
    setToken(next);
    window.sessionStorage.setItem("prr_admin_token", next);
  };

  const loadTabData = useCallback(async () => {
    if (!token.trim()) {
      return;
    }
    setLoading(true);
    setError(null);
    try {
      if (tab === "jobs") {
        setJobs(await fetchJobs(token, repoFilter));
      } else if (tab === "repos") {
        setRepos(await fetchRepos(token));
      } else {
        setEvals(await fetchEvalResults(token));
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [tab, token, repoFilter]);

  useEffect(() => {
    void loadTabData();
  }, [loadTabData]);

  const openJob = async (id: string) => {
    setLoading(true);
    setError(null);
    try {
      setSelectedJob(await fetchJobDetail(token, id));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  };

  const handleRerun = async (id: string) => {
    setError(null);
    try {
      await rerunJob(token, id);
      await loadTabData();
      if (selectedJob && selectedJob.job.id === id) {
        await openJob(id);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleFeedback = async (findingId: string, verdict: FeedbackVerdict) => {
    setError(null);
    try {
      await submitFeedback(token, findingId, { verdict });
      setFeedbackSent((prev) => ({ ...prev, [findingId]: verdict }));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div className="shell">
      <header className="topbar">
        <div className="brand">PR Review Platform</div>
        <nav className="nav">
          <button
            type="button"
            className={tab === "jobs" && !selectedJob ? "active" : ""}
            onClick={() => {
              setSelectedJob(null);
              setTab("jobs");
            }}
          >
            Jobs
          </button>
          <button
            type="button"
            className={tab === "repos" && !selectedJob ? "active" : ""}
            onClick={() => {
              setSelectedJob(null);
              setTab("repos");
            }}
          >
            Repos
          </button>
          <button
            type="button"
            className={tab === "evals" && !selectedJob ? "active" : ""}
            onClick={() => {
              setSelectedJob(null);
              setTab("evals");
            }}
          >
            Eval Results
          </button>
        </nav>
        <div className="token-box">
          <input
            className="input"
            type="password"
            placeholder="ADMIN_TOKEN"
            aria-label="Admin bearer token"
            value={token}
            onChange={(e) => saveToken(e.target.value)}
          />
          <button type="button" className="btn" onClick={() => void loadTabData()}>
            Refresh
          </button>
        </div>
      </header>

      {error && <div className="error-banner">{error}</div>}
      {!token.trim() && (
        <div className="card">
          <p className="muted">
            Enter your <span className="mono">ADMIN_TOKEN</span> above to load jobs, repositories,
            and evaluation results.
          </p>
        </div>
      )}

      {selectedJob ? (
        <JobDetailView
          detail={selectedJob}
          filter={findingFilter}
          feedbackSent={feedbackSent}
          onFilterChange={setFindingFilter}
          onBack={() => setSelectedJob(null)}
          onRerun={() => void handleRerun(selectedJob.job.id)}
          onFeedback={(fid, verdict) => void handleFeedback(fid, verdict)}
        />
      ) : tab === "jobs" ? (
        <section className="card">
          <div className="row-actions" style={{ marginBottom: "0.75rem" }}>
            <input
              className="input"
              placeholder="Filter by owner/repo"
              value={repoFilter}
              onChange={(e) => setRepoFilter(e.target.value)}
            />
            {loading && <span className="muted">Loading...</span>}
          </div>
          <table className="table">
            <thead>
              <tr>
                <th>Repository</th>
                <th>PR</th>
                <th>Head SHA</th>
                <th>Status</th>
                <th>Posted / Dropped</th>
                <th>Cost</th>
                <th>Actions</th>
              </tr>
            </thead>
            <tbody>
              {jobs.length === 0 ? (
                <tr>
                  <td colSpan={7} className="muted">
                    No jobs found.
                  </td>
                </tr>
              ) : (
                jobs.map((job) => (
                  <tr key={job.id}>
                    <td>{job.repo}</td>
                    <td>#{job.pr_number}</td>
                    <td className="mono">{job.head_sha.slice(0, 8)}</td>
                    <td>
                      <span className={`badge ${job.status}`}>{job.status}</span>
                    </td>
                    <td>
                      {job.posted} / {job.dropped}
                    </td>
                    <td className="mono">${job.cost.toFixed(4)}</td>
                    <td className="row-actions">
                      <button
                        type="button"
                        className="btn small"
                        onClick={() => void openJob(job.id)}
                      >
                        Inspect
                      </button>
                      {job.status === "failed" && (
                        <button
                          type="button"
                          className="btn small primary"
                          onClick={() => void handleRerun(job.id)}
                        >
                          Rerun
                        </button>
                      )}
                    </td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </section>
      ) : tab === "repos" ? (
        <section className="card">
          <table className="table">
            <thead>
              <tr>
                <th>Repository</th>
                <th>Default Branch</th>
                <th>Installation ID</th>
                <th>Indexed SHA</th>
              </tr>
            </thead>
            <tbody>
              {repos.length === 0 ? (
                <tr>
                  <td colSpan={4} className="muted">
                    No installed repositories found.
                  </td>
                </tr>
              ) : (
                repos.map((r) => (
                  <tr key={r.id}>
                    <td>{r.full_name}</td>
                    <td className="mono">{r.default_branch}</td>
                    <td className="mono">{r.installation_id}</td>
                    <td className="mono">{r.indexed_sha ? r.indexed_sha.slice(0, 8) : "unindexed"}</td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </section>
      ) : (
        <section className="card">
          <table className="table">
            <thead>
              <tr>
                <th>Timestamp</th>
                <th>Experiment</th>
                <th>Commit</th>
                <th>Precision</th>
                <th>Recall</th>
                <th>F0.5</th>
                <th>Clean PR Noise</th>
                <th>Cost/PR</th>
              </tr>
            </thead>
            <tbody>
              {evals.length === 0 ? (
                <tr>
                  <td colSpan={8} className="muted">
                    No eval result JSON files found in eval/results/.
                  </td>
                </tr>
              ) : (
                evals.map((e) => (
                  <tr key={`${e.timestamp}-${e.experiment ?? ""}`}>
                    <td className="mono">{e.timestamp}</td>
                    <td>{e.experiment ?? "—"}</td>
                    <td className="mono">{e.git_commit}</td>
                    <td className="mono">
                      {e.summary.precision.min.toFixed(3)}..{e.summary.precision.max.toFixed(3)}
                    </td>
                    <td className="mono">
                      {e.summary.recall.min.toFixed(3)}..{e.summary.recall.max.toFixed(3)}
                    </td>
                    <td className="mono">
                      {e.summary.f05.min.toFixed(3)}..{e.summary.f05.max.toFixed(3)}
                    </td>
                    <td className="mono">
                      {e.summary.comments_per_clean_pr.mean.toFixed(2)}
                    </td>
                    <td className="mono">${e.summary.cost_per_pr.mean.toFixed(4)}</td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </section>
      )}
    </div>
  );
}

function JobDetailView(props: {
  detail: JobDetail;
  filter: "all" | "post" | "dropped";
  feedbackSent: Record<string, FeedbackVerdict>;
  onFilterChange: (next: "all" | "post" | "dropped") => void;
  onBack: () => void;
  onRerun: () => void;
  onFeedback: (findingId: string, verdict: FeedbackVerdict) => void;
}) {
  const { detail, filter, feedbackSent, onFilterChange, onBack, onRerun, onFeedback } = props;
  const visible = detail.findings.filter((f) => filter === "all" || f.outcome === filter);

  return (
    <section>
      <div className="card">
        <div className="row-actions" style={{ justifyContent: "space-between" }}>
          <div className="row-actions">
            <button type="button" className="btn small" onClick={onBack}>
              Back to Jobs
            </button>
            <strong>
              {detail.job.repo} #{detail.job.pr_number}
            </strong>
            <span className="mono">{detail.job.head_sha.slice(0, 8)}</span>
            <span className={`badge ${detail.job.status}`}>{detail.job.status}</span>
          </div>
          {detail.job.status === "failed" && (
            <button type="button" className="btn small primary" onClick={onRerun}>
              Rerun Failed Job
            </button>
          )}
        </div>
        <div className="row-actions" style={{ marginTop: "0.75rem" }}>
          <button
            type="button"
            className={`btn small ${filter === "all" ? "primary" : ""}`}
            onClick={() => onFilterChange("all")}
          >
            All ({detail.findings.length})
          </button>
          <button
            type="button"
            className={`btn small ${filter === "post" ? "primary" : ""}`}
            onClick={() => onFilterChange("post")}
          >
            Posted ({detail.findings.filter((f) => f.outcome === "post").length})
          </button>
          <button
            type="button"
            className={`btn small ${filter === "dropped" ? "primary" : ""}`}
            onClick={() => onFilterChange("dropped")}
          >
            Dropped ({detail.findings.filter((f) => f.outcome === "dropped").length})
          </button>
        </div>
      </div>

      {visible.length === 0 ? (
        <div className="card muted">No findings in this view.</div>
      ) : (
        visible.map((finding) => (
          <FindingCard
            key={finding.id}
            finding={finding}
            sentVerdict={feedbackSent[finding.id]}
            onFeedback={(v) => onFeedback(finding.id, v)}
          />
        ))
      )}
    </section>
  );
}

function FindingCard(props: {
  finding: StoredFindingView;
  sentVerdict?: FeedbackVerdict;
  onFeedback: (verdict: FeedbackVerdict) => void;
}) {
  const { finding, sentVerdict, onFeedback } = props;
  // Security invariant: all code and model output is rendered strictly as plain text.
  return (
    <article className="card">
      <div className="row-actions" style={{ marginBottom: "0.5rem" }}>
        <span className={`badge ${finding.outcome}`}>
          {finding.outcome === "post" ? (finding.posted ? "posted" : "post") : "dropped"}
        </span>
        {finding.drop_reason && <span className="badge dropped">drop: {finding.drop_reason}</span>}
        <span className={`badge ${finding.severity}`}>{finding.severity}</span>
        <span className="badge">{finding.category}</span>
        <span className="badge">reviewer: {finding.reviewer}</span>
        {finding.verdict && <span className={`badge ${finding.verdict}`}>{finding.verdict}</span>}
        <span className="mono muted">score: {finding.score.toFixed(2)}</span>
      </div>

      <h3 style={{ margin: "0.25rem 0" }}>{finding.title}</h3>
      <div className="mono muted">
        {finding.path}
        {finding.start_line !== null ? `:${finding.start_line}` : ""}
        {finding.end_line !== null && finding.end_line !== finding.start_line
          ? `-${finding.end_line}`
          : ""}
      </div>

      {finding.anchor_text && <pre className="code-block">{finding.anchor_text}</pre>}
      <p>{finding.explanation}</p>
      <p>
        <strong>Failure scenario:</strong> {finding.failure_scenario}
      </p>
      {finding.suggestion && (
        <div>
          <strong className="muted">Suggested replacement:</strong>
          <pre className="code-block">{finding.suggestion}</pre>
        </div>
      )}

      <div className="row-actions" style={{ marginTop: "0.75rem" }}>
        <span className="muted">Feedback:</span>
        {(["correct", "wrong", "not_useful"] as const).map((v) => (
          <button
            key={v}
            type="button"
            className={`btn small ${sentVerdict === v ? "primary" : ""}`}
            onClick={() => onFeedback(v)}
          >
            {v.replace("_", " ")}
          </button>
        ))}
      </div>
    </article>
  );
}
