Nightly project review for {{project}} ({{name}}), {{date}}. Work since {{since}}.

Paths: {{paths}}
Your notes for this project live in `self-improvement/projects/{{safe_key}}/`. Read `README.md` there first if it exists.

1. `project_transcripts` for this project since {{since}}; read the turns that matter (`read_transcript`), and use `search_project` for recurring words (error, flaky, retry, revert, workaround, "skill", "plugin", TODO). Include sessions you never saw live.
2. `get_project` for harvested session findings, issues already opened by you, spawned agents; `list_prs` and `list_issues` for open work.
3. Decide whether self-improvement steps are required. Look for: the same defect or friction more than once; a skill, plugin or prompt that misled an agent; work finished without a PR, issue, or attribution; PRs open with no review; dependencies left dangling.
4. Update `self-improvement/projects/{{safe_key}}/`:
   - `README.md`: what the project is, its conventions, who works on it (agents, worktrees). Keep it under 60 lines.
   - `findings.md`: the current open findings, each with evidence (session id, date) and a proposed fix. Merge duplicates; drop findings that were fixed (cite the fix). This file is compacted, not appended to.
   - `log.md`: one dated line for tonight's review.
5. For each finding that needs action and has no open issue (check `get_project` issues and `list_issues`): `open_issue` in this project's repository with a title starting "Self-improvement:". If the finding is about a skill or plugin we develop, say which, and note it for the cross-project wiki in `findings.md` under "Cross-project".
6. Reply with: findings (new/still open/fixed), issues opened, and whether self-improvement steps are required (yes/no and why) in at most 10 lines.
