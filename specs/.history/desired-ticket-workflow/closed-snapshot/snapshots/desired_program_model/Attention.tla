----------------------------- MODULE Attention -----------------------------
\* ATTENTION COMPONENT of the iterm-orchestrator daemon: Watcher::poll_once classifies every pane
\* and should_announce decides which classifications reach Engine::attention (the user is
\* contacted). Shares up/busy with Internal.tla; split out to keep each TLC run inside budget.
EXTENDS Core

VARIABLES
  up,          \* [Panes -> BOOLEAN]  pane exists in iTerm2
  busy,        \* [Panes -> BOOLEAN]  agent is processing
  asking,      \* [Panes -> BOOLEAN]  a question is on screen
  classified,  \* [Panes -> BOOLEAN]  the watcher has polled this pane at least once
  waitingSeen, \* [Panes -> BOOLEAN]  watcher classified the pane waiting_for_user
  announced    \* [Panes -> BOOLEAN]  user contacted about the current question

vars == <<up, busy, asking, classified, waitingSeen, announced>>

Init ==
  /\ up = [p \in Panes |-> TRUE]
  /\ busy = [p \in Panes |-> FALSE]
  /\ asking = [p \in Panes |-> FALSE]
  /\ classified = [p \in Panes |-> FALSE]
  /\ waitingSeen = [p \in Panes |-> FALSE]
  /\ announced = [p \in Panes |-> FALSE]

\* @action UserPrompt
\* @layer internal
\* @controllability unit_direct
UserPrompt(p) ==
  /\ up[p]
  /\ busy' = [busy EXCEPT ![p] = TRUE]
  /\ asking' = [asking EXCEPT ![p] = FALSE]
  /\ UNCHANGED <<up, classified, waitingSeen, announced>>

\* @action AgentAsks
\* @layer internal
\* @controllability unit_direct
AgentAsks(p) ==
  /\ up[p] /\ busy[p] /\ ~asking[p]
  /\ asking' = [asking EXCEPT ![p] = TRUE]
  /\ UNCHANGED <<up, busy, classified, waitingSeen, announced>>

\* @action Stop
\* @layer internal
\* @controllability unit_direct
Stop(p) ==
  /\ up[p] /\ busy[p] /\ ~asking[p]
  /\ busy' = [busy EXCEPT ![p] = FALSE]
  /\ UNCHANGED <<up, asking, classified, waitingSeen, announced>>

\* @action Poll
\* @layer internal
\* @controllability unit_direct
\* Announced on the first poll too (the defect the container graph caught on 2026-10-22).
Poll(p) ==
  /\ up[p]
  /\ classified' = [classified EXCEPT ![p] = TRUE]
  /\ waitingSeen' = [waitingSeen EXCEPT ![p] = asking[p]]
  /\ announced' = [announced EXCEPT ![p] = IF asking[p] THEN (IF ~waitingSeen[p] THEN TRUE ELSE @) ELSE FALSE]
  /\ UNCHANGED <<up, busy, asking>>

\* @action PaneClosed
\* @layer internal
\* @controllability unit_direct
PaneClosed(p) ==
  /\ up[p]
  /\ up' = [up EXCEPT ![p] = FALSE]
  /\ busy' = [busy EXCEPT ![p] = FALSE]
  /\ asking' = [asking EXCEPT ![p] = FALSE]
  /\ UNCHANGED <<classified, waitingSeen, announced>>

\* @action Reopen
\* @layer internal
\* @controllability unit_direct
Reopen(p) ==
  /\ ~up[p]
  /\ up' = [up EXCEPT ![p] = TRUE]
  /\ classified' = [classified EXCEPT ![p] = FALSE]
  /\ waitingSeen' = [waitingSeen EXCEPT ![p] = FALSE]
  /\ announced' = [announced EXCEPT ![p] = FALSE]
  /\ UNCHANGED <<busy, asking>>

Next ==
  \E p \in Panes :
    UserPrompt(p) \/ AgentAsks(p) \/ Stop(p) \/ Poll(p) \/ PaneClosed(p) \/ Reopen(p)

\* @invariant WaitingIsAnnounced
\* Every pane the watcher has classified as waiting has been announced to the user.
WaitingIsAnnounced == \A p \in Panes : waitingSeen[p] => announced[p]

AttentionSpec == Init /\ [][Next]_vars

=============================================================================
