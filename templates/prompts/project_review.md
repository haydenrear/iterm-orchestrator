Nightly project review for {{project}} ({{name}}), {{date}}. Work since {{since}}.

Paths: {{paths}}
Your notes for this project live in `self-improvement/projects/{{wiki_dir}}/`. Read `README.md` there first.

1. `project_transcripts` for this project since {{since}}; read the turns that matter (`read_transcript`), and use `search_project` for recurring words (error, flaky, retry, revert, workaround, "skill", "plugin", TODO). Include sessions you never saw live.
2. `get_project` for harvested session findings, issues already opened by you, spawned agents; `list_prs` and `list_issues` for open work.
3. Decide whether self-improvement steps are required. Look for: the same defect or friction more than once; a skill, plugin or prompt that misled an agent; work finished without a PR, issue, or attribution; PRs open with no review; dependencies left dangling.
4. Update the project's notes:
   - `README.md`: what the project is, its conventions, who works on it (agents, worktrees). Under 60 lines.
   - `pain-points.md`: observed problems with evidence (session id, date) and frequency. Merge, don't append; remove fixed ones.
   - `candidates.md`: improvement candidates with the pain point each removes and a status (proposed -> shared with the user -> issue opened -> done | rejected).
   - `log.md`: one dated line for tonight's review.
5. For each finding that needs action and has no open issue (check `get_project` issues and `list_issues`): `open_issue` in this project's repository with a title starting "Self-improvement:". If the finding is about a skill or plugin we develop, say which, and mark it "cross-project" in `candidates.md`.
6. Reply with: findings (new/still open/fixed), issues opened, and whether self-improvement steps are required (yes/no and why) in at most 10 lines.
