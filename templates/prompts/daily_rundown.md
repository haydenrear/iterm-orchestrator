Daily self-improvement run, {{date}}. The per-project reviews for tonight have already run; their notes are in `self-improvement/projects/*/` and their summaries are below.

{{project_summaries}}

You see across every project, session and agent; use that. This is the lever that catches what each session alone cannot: the PR nobody reviewed, the issue nobody opened, the dependency left dangling, the skill that keeps misleading agents, the flaw in the method.

1. `agenda` and `list_projects`: anything still dangling today (closure decisions not answered, sessions not reopened, harvests pending, PRs without review).
2. Update the wiki in `self-improvement/wiki/` (read `self-improvement/README.md` for its rules):
   - `index.md`: one line per page.
   - `patterns.md`: recurring problems across projects, each with the projects and sessions as evidence and the proposed fix. Merge, don't append; remove what is fixed.
   - `plugins/<plugin>.md`: one page per skill or plugin we develop that showed friction (tla-spec-dev, skill-manager, the orchestrator itself, ...): symptoms, evidence, proposed change, issue link.
   - `methodology.md`: what in our way of working (tickets, worktrees, reviews, self-improvement itself) is helping or failing, with evidence.
   Keep every page compact: synthesize; no page over 200 lines; fold anything older than 30 days into one line per item.
3. For each cross-project finding with no open issue, `open_issue` in the repository of the skill/plugin it concerns (title starting "Self-improvement:").
4. Write `self-improvement/daily/{{date}}.md`, the productivity rundown:
   - Done today: per project, what landed (PRs merged, issues closed).
   - In flight: sessions and agents working, PRs open.
   - Dangling: everything that needs the user, each with the action to take.
   - Self-improvement: per project, required yes/no; issues opened tonight.
   - Actionable items: a numbered list, most valuable first, at most 10, each one line with the exact command or link.
   Delete daily files older than 30 days after folding their unfinished actionable items into today's.
5. `send_report` with subject "Daily rundown {{date}}" and the rundown as the body.
6. Reply with the actionable items only.
