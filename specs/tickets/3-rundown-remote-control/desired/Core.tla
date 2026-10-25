------------------------------- MODULE Core -------------------------------
\* Shared domain for the iterm-orchestrator program model: iTerm2 panes running agent sessions,
\* the per-session state machine kept in ~/.iterm-orchestrator/sessions, the session actions
\* (the plugin system: closure, self_improvement, tickets_opened, ...) and the closure decision.
EXTENDS Naturals, FiniteSets

CONSTANTS
  Panes,        \* iTerm2 panes; one agent session per pane, all in one project
  Actions       \* configured ~/.iterm-orchestrator/actions/*.toml

\* src/session.rs SessionState
SessionStates == {"discovered", "active", "stopped", "completed", "inactive", "closed"}

\* SessionState::is_live
Live == {"discovered", "active", "stopped", "completed"}

\* src/session.rs ActionStatus, as the engine and the agent write it
ActionStatuses == {"none", "pending", "satisfied", "done"}

\* src/session.rs Decision ("none" = not decided)
Decisions == {"none", "close_request", "close_skip", "keep"}
Closing == {"close_request", "close_skip"}

\* SessionState::can_go, transcribed.
CanGo(from, to) ==
  /\ from # to
  /\ \/ from = "closed" /\ to \in {"active", "discovered"}
     \/ from # "closed" /\ to \in {"closed", "inactive"}
     \/ from = "inactive" /\ to = "active"
     \/ from = "discovered" /\ to \notin {"closed", "inactive"}
     \/ from = "active" /\ to \in {"stopped", "completed"}
     \/ from = "stopped" /\ to \in {"active", "completed"}
     \/ from = "completed" /\ to = "active"

\* SessionRecord::transition: move only when the machine allows it.
Go(from, to) == IF CanGo(from, to) THEN to ELSE from

\* SessionRecord::transition to active clears a closure decision, except keep.
AfterActive(d) == IF d = "keep" THEN "keep" ELSE "none"

=============================================================================
