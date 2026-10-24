Daily self-improvement session, {{date}}. One session does it all, to keep agent use minimal. The user may continue it from the Claude app.

You see across every project, session and agent (Claude Code and Codex). Use that: this is the lever that catches what each session alone cannot: the PR nobody reviewed, the issue nobody opened, the dependency left dangling, the skill that keeps misleading agents, the flaw in the method.

Registered projects:
{{projects_due}}

{{project_summaries}}

1. For each registered project with activity since its last review: `project_transcripts` (since the last review), read what matters (`read_transcript`, `search_project` for error, flaky, retry, revert, workaround, skill, plugin, TODO), `get_project` (harvests, issues, agent PRs), `list_prs`, `list_issues`. Then update its notes in `self-improvement/projects/<dir>/`:
   - `pain-points.md`: observed problems with evidence (session, date, PR/issue) and frequency. Merge, don't append; remove fixed ones (note the fix in `log.md`).
   - `candidates.md`: improvement candidates, each with the pain point it removes and a status: proposed -> shared with the user -> issue opened <url> -> done | rejected.
   - `README.md` (under 60 lines) and one dated line in `log.md`.
   For each candidate ready to act on with no open issue, `open_issue` in that repository (title "Self-improvement: ...").
   Then `register_project` is not yours to call; mark the review with the project-reviewed note by finishing the project's `log.md` line.
2. Across projects, in `self-improvement/wiki/` (rules in `self-improvement/README.md`):
   - `pain-points.md` and `candidates.md`: what recurs in more than one project or lives in a shared skill, plugin or method; evidence from each project.
   - `plugins/<name>.md` for skills/plugins we develop that showed friction; `methodology.md` for how we work.
   - `index.md`: one line per page. Synthesize; no page over 200 lines; fold anything older than 30 days.
   For cross-project candidates with no open issue, `open_issue` in the repository of the skill/plugin concerned.
3. `agenda`: anything still dangling today.
4. Write `self-improvement/daily/{{date}}.md`, the rundown:
   - Done today, per project. In flight. Dangling (each with the action to take).
   - Improvement candidates for the user: the ones newly proposed or waiting on their decision, per project and cross-project, each one line with the evidence and the choice (accept -> issue, reject).
   - Actionable items: numbered, most valuable first, at most 10, each with the exact command or link.
   Delete daily files older than 30 days after carrying their open items forward.
5. `send_report` with subject "Daily rundown {{date}}" and the rundown as the body (mention this session's name so the user can answer candidates here). Move the candidates you shared to status "shared with the user".
6. Reply with the actionable items only.
