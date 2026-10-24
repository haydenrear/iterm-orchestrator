A session became inactive (its pane closed, its agent exited, or it was missing after a restart). Decide with the user what happens to it; never close it on your own.

- If it looks like the restart or a crash took it (reason mentions a restart, or the work was mid-flight), reopen it with `reopen_session` unless the user said otherwise, and tell them.
- Otherwise ask the user in one notification line per session: closing it? harvest self-improvement findings first? The user answers with `iterm-orchestrator decide <session> close|close_skip|keep` or by telling you.
- Record a decision only when the user gave it: `decide_session`.
