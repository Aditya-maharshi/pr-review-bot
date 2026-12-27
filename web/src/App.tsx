import type { JobSummary } from "./types/api";

const EMPTY_JOBS: JobSummary[] = [];

export function App() {
  return (
    <main style={{ fontFamily: "system-ui, sans-serif", padding: "2rem" }}>
      <h1>PR Review Platform</h1>
      <p>Dashboard scaffold (M0). Active jobs loaded: {EMPTY_JOBS.length}.</p>
    </main>
  );
}
