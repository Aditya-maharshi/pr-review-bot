CREATE EXTENSION IF NOT EXISTS vector;

CREATE TABLE repositories (
  id               bigint PRIMARY KEY,  -- GitHub repository id
  installation_id  bigint NOT NULL,
  full_name        text NOT NULL,
  default_branch   text NOT NULL,
  indexed_sha      text
);
CREATE TABLE webhook_deliveries (
  delivery_id  text PRIMARY KEY,
  event        text NOT NULL,
  received_at  timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE review_jobs (
  id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  repo_id       bigint NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
  pr_number     int NOT NULL,
  head_sha      text NOT NULL,
  base_sha      text NOT NULL,
  status        text NOT NULL DEFAULT 'queued' CHECK (status IN
                ('queued','running','posted','no_findings','superseded','skipped','failed')),
  attempts      int NOT NULL DEFAULT 0,
  lease_epoch   bigint NOT NULL DEFAULT 0,
  lease_until   timestamptz,
  review_id     bigint,  -- GitHub review id
  input_tokens  bigint NOT NULL DEFAULT 0,
  output_tokens bigint NOT NULL DEFAULT 0,
  prompt_hashes jsonb,
  error         text,
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (repo_id, pr_number, head_sha)
);
CREATE INDEX jobs_claimable ON review_jobs (created_at) WHERE status IN ('queued','running');
CREATE TABLE findings (
  id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  job_id       uuid NOT NULL REFERENCES review_jobs(id) ON DELETE CASCADE,
  reviewer     text NOT NULL,
  category     text NOT NULL,
  severity     text NOT NULL CHECK (severity IN ('critical','high','medium','low')),
  path         text NOT NULL,
  start_line   int,
  end_line     int,
  anchor_text  text NOT NULL,
  body         jsonb NOT NULL,
  verdict      text,
  score        real NOT NULL,
  fingerprint  text NOT NULL,
  outcome      text NOT NULL CHECK (outcome IN ('post','dropped')),
  drop_reason  text,
  posted       boolean NOT NULL DEFAULT false
);
CREATE INDEX findings_job ON findings (job_id);
CREATE INDEX findings_fingerprint ON findings (fingerprint);
CREATE TABLE feedback (
  id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  finding_id  uuid NOT NULL REFERENCES findings(id) ON DELETE CASCADE,
  verdict     text NOT NULL CHECK (verdict IN ('correct','wrong','not_useful')),
  note        text,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE code_chunks (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  repo_id     bigint NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
  path        text NOT NULL,
  blob_sha    text NOT NULL,
  start_line  int NOT NULL,
  end_line    int NOT NULL,
  symbol      text,
  refs        text[] NOT NULL DEFAULT '{}',
  content     text NOT NULL,
  embedding   vector(1536),  -- must equal your model's dimension (HNSW limit 2000)
  search      tsvector GENERATED ALWAYS AS (to_tsvector('simple', content)) STORED
);
CREATE INDEX chunks_path ON code_chunks (repo_id, path);
CREATE INDEX chunks_symbol ON code_chunks (repo_id, symbol);
CREATE INDEX chunks_refs ON code_chunks USING gin (refs);
CREATE INDEX chunks_search ON code_chunks USING gin (search);
CREATE INDEX chunks_embedding ON code_chunks USING hnsw (embedding vector_cosine_ops);
