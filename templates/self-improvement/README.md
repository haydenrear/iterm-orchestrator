# Self-improvement

Kept by the iterm-orchestrator agent; committed by the daemon after every run. This is the
long-term memory of how our agents, plugins and methods fail and improve, across every project.

```
wiki/                cross-project synthesis
  index.md           one line per page
  patterns.md        recurring problems across projects, with evidence and the proposed fix
  methodology.md     what in our way of working helps or fails
  plugins/<name>.md  one page per skill/plugin we develop that showed friction
projects/<key>/      one directory per project (key = GitHub repository, worktrees subsumed)
  README.md          what the project is, its conventions (under 60 lines)
  findings.md        open findings with evidence and proposed fix (compacted, not appended)
  sessions.md        harvested session findings (DANGLING / DEFECTS / FRICTION / PROPOSALS)
  log.md             one dated line per nightly review
daily/YYYY-MM-DD.md  the daily rundown e-mailed to the user (kept 30 days)
```

## Compaction rules

- Synthesize, don't append: merge a new finding into the existing one it repeats.
- A fixed finding is removed, with the fix cited once in `log.md`.
- No page over 200 lines; `sessions.md` keeps the last 30 days in full and older entries as one
  line each; daily files older than 30 days are deleted after their open items are carried forward.
- Every finding names its evidence: project, session id, date, PR or issue.
