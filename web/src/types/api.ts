export type JobStatus =
  | "queued"
  | "running"
  | "posted"
  | "no_findings"
  | "superseded"
  | "skipped"
  | "failed";

export type Category =
  | "bug"
  | "security"
  | "performance"
  | "architecture"
  | "testing"
  | "quality";

export type Severity = "critical" | "high" | "medium" | "low";

export type Verdict = "confirmed" | "uncertain" | "refuted";

export type Outcome = "post" | "dropped";

export type DropReason =
  | "schema"
  | "anchor_not_found"
  | "out_of_scope"
  | "duplicate"
  | "refuted"
  | "below_threshold"
  | "style"
  | "over_cap";

export type FeedbackVerdict = "correct" | "wrong" | "not_useful";

export interface RepoSummary {
  id: number;
  installation_id: number;
  full_name: string;
  default_branch: string;
  indexed_sha: string | null;
}

export interface JobSummary {
  id: string;
  repo: string;
  pr_number: number;
  head_sha: string;
  status: JobStatus;
  posted: number;
  dropped: number;
  cost: number;
  created_at: string;
}

export interface StoredFindingView {
  id: string;
  posted: boolean;
  reviewer: string;
  category: Category;
  severity: Severity;
  path: string;
  anchor_text: string;
  start_line: number | null;
  end_line: number | null;
  title: string;
  explanation: string;
  failure_scenario: string;
  suggestion: string | null;
  verdict: Verdict | null;
  score: number;
  fingerprint: string;
  outcome: Outcome;
  drop_reason: DropReason | null;
}

export interface JobDetail {
  job: JobSummary;
  findings: StoredFindingView[];
}

export interface FeedbackRequest {
  verdict: FeedbackVerdict;
  note?: string;
}

export interface MetricRange {
  min: number;
  max: number;
  mean: number;
}

export interface EvalReportSummary {
  timestamp: string;
  git_commit: string;
  set_name: string;
  experiment?: string;
  runs_requested: number;
  summary: {
    precision: MetricRange;
    recall: MetricRange;
    f05: MetricRange;
    comments_per_pr: MetricRange;
    comments_per_clean_pr: MetricRange;
    cost_per_pr: MetricRange;
  };
}
