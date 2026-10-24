------------------------------- MODULE Core -------------------------------
\* Shared domain for the iterm-orchestrator program model: iTerm2 panes running agent sessions,
\* the per-session state machine kept in ~/.iterm-orchestrator/sessions, and the actions
\* (self_improvement, tickets_opened, bug_attribution, ...) judged on completion.
EXTENDS Naturals, FiniteSets

CONSTANTS
  Panes,        \* iTerm2 panes; one agent session per pane in this model
  Actions       \* configured ~/.iterm-orchestrator/actions/*.toml

\* src/session.rs SessionState
SessionStates == {"discovered", "active", "stopped", "completed", "reviewing", "reviewed", "closed"}

\* src/session.rs ActionStatus, restricted to what the engine writes
ActionStatuses == {"none", "satisfied", "nudged", "notified"}

\* SessionState::can_go, transcribed.
CanGo(from, to) ==
  /\ from # to
  /\ \/ to = "closed"
     \/ from = "closed" /\ to \in {"active", "discovered"}
     \/ from = "discovered" /\ to # "closed"
     \/ from = "active" /\ to \in {"stopped", "completed"}
     \/ from = "stopped" /\ to \in {"active", "completed", "reviewing"}
     \/ from = "completed" /\ to \in {"active", "reviewing", "reviewed"}
     \/ from = "reviewing" /\ to \in {"reviewed", "active"}
     \/ from = "reviewed" /\ to \in {"active", "completed"}

\* SessionRecord::transition: move only when the machine allows it.
Go(from, to) == IF CanGo(from, to) THEN to ELSE from

=============================================================================
