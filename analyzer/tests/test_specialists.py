import json

from analyzer.contracts import DiffFile, ReviewConfig, ReviewInput
from analyzer.llm import FakeLLM
from analyzer.pipeline import review
from analyzer.prompts import load_prompt

ALL_REVIEWERS = ["general", "security", "performance", "architecture", "testing"]

PATCH = """@@ -1,3 +1,5 @@
 def query_user(conn, user_id):
-    return conn.execute("SELECT * FROM users WHERE id = ?", (user_id,))
+    sql = f"SELECT * FROM users WHERE id = {user_id}"
+    return conn.execute(sql)
"""


def test_all_five_reviewer_prompts_load_and_hash() -> None:
    hashes: dict[str, str] = {}
    for name in ALL_REVIEWERS:
        text, digest = load_prompt(name)
        assert "<pr_data>" in text
        assert len(digest) == 64
        hashes[name] = digest
    assert len(set(hashes.values())) == len(ALL_REVIEWERS)


def test_partial_specialist_failure_returns_others_and_records_failure() -> None:
    sec_finding = json.dumps(
        {
            "findings": [
                {
                    "category": "security",
                    "severity": "critical",
                    "path": "src/db.py",
                    "anchor_text": 'sql = f"SELECT * FROM users WHERE id = {user_id}"',
                    "start_line": 2,
                    "end_line": 2,
                    "title": "SQL injection via string interpolation",
                    "explanation": "Untrusted user_id is interpolated directly into SQL.",
                    "failure_scenario": (
                        "Attacker supplies SQL payload in user_id to read all rows."
                    ),
                    "suggestion": None,
                    "score": 0.95,
                }
            ]
        }
    )
    fake_llm = FakeLLM(
        responses=[
            RuntimeError("general timed out"),
            sec_finding,
        ]
    )
    verifier_llm = FakeLLM(responses=['{"verdict": "confirmed", "reason": "clear SQLi"}'])

    review_input = ReviewInput(
        case_or_job_id="m5-partial",
        repo="org/app",
        title="Query user",
        body="",
        head_sha="sha-sec",
        files=[DiffFile(path="src/db.py", status="modified", patch=PATCH)],
        context=[],
        config=ReviewConfig(reviewers=["general", "security"], threshold=0.5, max_comments=8),
    )

    output = review(review_input, llm=fake_llm, verify_llm=verifier_llm)
    assert len(output.usage.failures) == 1
    assert "general" in output.usage.failures[0]
    assert "security" in output.prompt_hashes
    posted = [f for f in output.findings if f.outcome == "post"]
    assert len(posted) == 1
    assert posted[0].reviewer == "security"
    assert posted[0].category == "security"
    assert posted[0].verdict == "confirmed"
