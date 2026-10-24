# Self-improvement

Kept by the iterm-orchestrator agent; committed by the daemon after every run. The long-term
memory of how our agents, plugins and methods fail and improve, within each project and across
all of them.

```
wiki/                  across projects
  index.md             one line per page
  pain-points.md       problems seen in more than one project or in a shared skill/plugin/method
  candidates.md        cross-project improvement candidates and their status
  methodology.md       what in our way of working helps or fails
  plugins/<name>.md    one page per skill/plugin we develop that showed friction
projects/<owner__name>/  one directory per project (deduped by GitHub repository; worktrees subsumed)
  README.md            what the project is, its conventions (under 60 lines)
  pain-points.md       observed problems, evidence, frequency (merged, not appended)
  candidates.md        improvement candidates: proposed -> shared with the user -> issue opened -> done | rejected
  sessions.md          harvested session findings (DANGLING / DEFECTS / FRICTION / PROPOSALS)
  log.md               one dated line per review; fixes recorded once
daily/YYYY-MM-DD.md    the daily rundown sent to the user (kept 30 days)
```

## Rules

- Synthesize, don't append: merge a new pain point into the one it repeats; promote a pain point
  to `wiki/` when a second project shows it.
- Every pain point and candidate names its evidence: project, session id, date, PR or issue.
- Candidates reach the user through the daily rundown; an accepted one becomes an issue
  (`open_issue`, deduped by title); a rejected one stays, marked rejected, so it is not proposed again.
- No page over 200 lines; `sessions.md` keeps 30 days in full, older entries one line each;
  daily files older than 30 days are deleted after their open items are carried forward.
