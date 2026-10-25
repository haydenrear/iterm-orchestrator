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
   Open tabs: `list_sessions` + `list_panes`. Pick every agent session whose tab is still open and idle (stopped or completed, pane not working) and that has turns since its last harvest (or none yet). Skip this run's own session, other orchestrator runs, and anything the user said to leave alone (see memory). These are close-out candidates: an open tab can sit forever otherwise.
4. Write `self-improvement/daily/{{date}}.md`, the rundown:
   - Done today, per project. In flight. Dangling (each with the action to take).
   - Open tabs to close out: one line each: project, session name and id, idle since, what it last did (one clause). Ask: "close out?" The user answers per tab or "all".
   - Improvement candidates for the user: the ones newly proposed or waiting on their decision, per project and cross-project, each one line with the evidence and the choice (accept -> issue, reject).
   - Actionable items: numbered, most valuable first, at most 10, each with the exact command or link.
   Delete daily files older than 30 days after carrying their open items forward.
5. `send_report` with subject "Daily rundown {{date}}" and the rundown as the body (mention this session's name so the user can answer candidates here). Move the candidates you shared to status "shared with the user".
6. Reply with the actionable items only.

Close-out of an open tab, when the user says yes to it (in this session or later): it goes straight to close-out and never through inactive.
1. Check it is still idle and the user has not touched it; if it is working, say so and wait.
2. Resume needs the real session id. A `pane:` record has none: find it first (`project_transcripts` for that cwd, newest transcript matching the tab) and use that id, or ask the user if unsure. Then `close_pane` its tab, then right away `reopen_session` (resumes it, e.g. `claude --resume <id>`), so it never sits inactive.
3. `send_to_pane` the close-out prompt (`read_prompt self_improvement_query`) to the resumed tab, and read the answer back with `read_transcript` once it stops.
4. Write OUTCOME/DANGLING/DEFECTS/FRICTION/PROPOSALS into the project's `sessions.md` (merge into pain-points/candidates as in step 1), then `record_harvest`. If it refuses with "already harvested", still write the notes and say so (issue #1).
5. `decide_session close` with the user's yes as the note, then `close_pane` the resumed tab.

This run is open in an iTerm tab with Remote Control. Leave it open after the summary
so the user can reply here. The next scheduled run replaces previous orchestrator tabs
automatically; do not count them as unfinished project work or ask to harvest them.
