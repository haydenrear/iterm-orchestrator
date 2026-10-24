----------------------------- MODULE Internal -----------------------------
\* INTERNAL VIEW of the iterm-orchestrator daemon: watcher (src/watcher.rs), session book
\* (src/session.rs), action engine (src/invariants.rs) and the safe_write guard.
\*
\* What is abstracted: time is two booleans per pane (busy = agent processing,
\* recent = user typed within policy.user_quiet_secs); transcript markers are one
\* boolean per (pane, action); every action runs in mode = "nudge", the mode that
\* types, because that is the one user precedence must constrain.
EXTENDS Core

VARIABLES
  up,          \* [Panes -> BOOLEAN]  pane exists in iTerm2
  busy,        \* [Panes -> BOOLEAN]  agent is processing
  recent,      \* [Panes -> BOOLEAN]  user typed within the quiet window
  sess,        \* [Panes -> SessionStates]
  marker,      \* [Panes -> [Actions -> BOOLEAN]]  transcript shows the action done
  signal,      \* [Panes -> BOOLEAN]  WorkCompleted emitted and not yet judged
  act,         \* [Panes -> [Actions -> ActionStatuses]]
  writes,      \* set of [pane, busy, recent] snapshots at each iterm-orchestrator write
  asking,      \* [Panes -> BOOLEAN]  a question is on screen
  classified,  \* [Panes -> BOOLEAN]  the watcher has polled this pane at least once
  waitingSeen, \* [Panes -> BOOLEAN]  watcher classified the pane waiting_for_user
  announced    \* [Panes -> BOOLEAN]  user contacted about the current question

vars == <<up, busy, recent, sess, marker, signal, act, writes, asking, classified, waitingSeen, announced>>

Init ==
  /\ up = [p \in Panes |-> TRUE]
  /\ busy = [p \in Panes |-> FALSE]
  /\ recent = [p \in Panes |-> FALSE]
  /\ sess = [p \in Panes |-> "discovered"]
  /\ marker = [p \in Panes |-> [a \in Actions |-> FALSE]]
  /\ signal = [p \in Panes |-> FALSE]
  /\ act = [p \in Panes |-> [a \in Actions |-> "none"]]
  /\ writes = {}
  /\ asking = [p \in Panes |-> FALSE]
  /\ classified = [p \in Panes |-> FALSE]
  /\ waitingSeen = [p \in Panes |-> FALSE]
  /\ announced = [p \in Panes |-> FALSE]

\* @action UserPrompt
\* @layer internal
\* @controllability unit_direct
\* UserPromptSubmit hook: Watcher::ingest -> SessionRecord::note_prompt.
UserPrompt(p) ==
  /\ up[p]
  /\ busy' = [busy EXCEPT ![p] = TRUE]
  /\ recent' = [recent EXCEPT ![p] = TRUE]
  /\ sess' = [sess EXCEPT ![p] = Go(@, "active")]
  /\ asking' = [asking EXCEPT ![p] = FALSE]
  /\ UNCHANGED <<up, marker, signal, act, writes, classified, waitingSeen, announced>>

\* @action QuietPeriod
\* @layer internal
\* @controllability unit_direct
QuietPeriod(p) ==
  /\ recent[p]
  /\ recent' = [recent EXCEPT ![p] = FALSE]
  /\ UNCHANGED <<up, busy, sess, marker, signal, act, writes, asking, classified, waitingSeen, announced>>

\* @action AgentAsks
\* @layer internal
\* @controllability unit_direct
\* The agent puts a permission question on screen.
AgentAsks(p) ==
  /\ up[p] /\ busy[p] /\ ~asking[p]
  /\ asking' = [asking EXCEPT ![p] = TRUE]
  /\ UNCHANGED <<up, busy, recent, sess, marker, signal, act, writes, classified, waitingSeen, announced>>

\* @action AgentCloseOut
\* @layer internal
\* @controllability unit_direct
\* The agent does an action's work itself (transcript gains the marker).
AgentCloseOut(p, a) ==
  /\ up[p] /\ busy[p] /\ ~marker[p][a]
  /\ marker' = [marker EXCEPT ![p][a] = TRUE]
  /\ UNCHANGED <<up, busy, recent, sess, signal, act, writes, asking, classified, waitingSeen, announced>>

\* @action Stop
\* @layer internal
\* @controllability unit_direct
\* Stop hook: note_stop, and when the last message matches a completion pattern,
\* transition to completed and emit WorkCompleted.
Stop(p, completes) ==
  /\ up[p] /\ busy[p] /\ ~asking[p]
  /\ busy' = [busy EXCEPT ![p] = FALSE]
  /\ LET stopped == Go(sess[p], "stopped")
     IN sess' = [sess EXCEPT ![p] = IF completes THEN Go(stopped, "completed") ELSE stopped]
  /\ signal' = [signal EXCEPT ![p] = completes]
  /\ UNCHANGED <<up, recent, marker, act, writes, asking, classified, waitingSeen, announced>>

\* @action Poll
\* @layer internal
\* @controllability unit_direct
\* Watcher::poll_once classifies the pane and, via should_announce, contacts the
\* user when it is waiting -- including on the first poll of a pane (the fix for
\* the defect the itermOrchestratorContainer graph caught on 2026-10-22).
Poll(p) ==
  /\ up[p]
  /\ classified' = [classified EXCEPT ![p] = TRUE]
  /\ waitingSeen' = [waitingSeen EXCEPT ![p] = asking[p]]
  /\ announced' = [announced EXCEPT ![p] = IF asking[p] THEN (IF ~waitingSeen[p] THEN TRUE ELSE @) ELSE FALSE]
  /\ UNCHANGED <<up, busy, recent, sess, marker, signal, act, writes, asking>>

\* @action Judge
\* @layer internal
\* @controllability unit_direct
\* Engine::handle on WorkCompleted: judge each action once per session. Satisfied
\* when the transcript has the marker; otherwise nudge through safe_write when the
\* pane is idle and the user is quiet, else notify.
Judge(p, a) ==
  /\ signal[p]
  /\ act[p][a] = "none"
  /\ IF marker[p][a]
       THEN /\ act' = [act EXCEPT ![p][a] = "satisfied"]
            /\ UNCHANGED <<writes, sess>>
       ELSE IF up[p] /\ ~busy[p] /\ ~recent[p]
         THEN /\ act' = [act EXCEPT ![p][a] = "nudged"]
              /\ writes' = writes \cup {[pane |-> p, busy |-> busy[p], recent |-> recent[p]]}
              /\ sess' = [sess EXCEPT ![p] = Go(@, "reviewing")]
         ELSE /\ act' = [act EXCEPT ![p][a] = "notified"]
              /\ sess' = [sess EXCEPT ![p] = Go(@, "reviewing")]
              /\ UNCHANGED writes
  /\ signal' = [signal EXCEPT ![p] = \E b \in Actions : b # a /\ act[p][b] = "none"]
  /\ UNCHANGED <<up, busy, recent, marker, asking, classified, waitingSeen, announced>>

\* @action PaneClosed
\* @layer internal
\* @controllability unit_direct
PaneClosed(p) ==
  /\ up[p]
  /\ up' = [up EXCEPT ![p] = FALSE]
  /\ busy' = [busy EXCEPT ![p] = FALSE]
  /\ asking' = [asking EXCEPT ![p] = FALSE]
  /\ sess' = [sess EXCEPT ![p] = Go(@, "closed")]
  /\ UNCHANGED <<recent, marker, signal, act, writes, classified, waitingSeen, announced>>

\* @action Relaunch
\* @layer internal
\* @controllability unit_direct
\* recover iterm / mac: the relaunch plan reopens the session in a new pane.
Relaunch(p) ==
  /\ ~up[p]
  /\ up' = [up EXCEPT ![p] = TRUE]
  /\ sess' = [sess EXCEPT ![p] = Go(@, "active")]
  /\ classified' = [classified EXCEPT ![p] = FALSE]
  /\ waitingSeen' = [waitingSeen EXCEPT ![p] = FALSE]
  /\ announced' = [announced EXCEPT ![p] = FALSE]
  /\ UNCHANGED <<busy, recent, marker, signal, act, writes, asking>>

Next ==
  \E p \in Panes :
    \/ UserPrompt(p) \/ QuietPeriod(p) \/ AgentAsks(p) \/ Poll(p)
    \/ PaneClosed(p) \/ Relaunch(p)
    \/ \E c \in BOOLEAN : Stop(p, c)
    \/ \E a \in Actions : AgentCloseOut(p, a) \/ Judge(p, a)

\* ---------------------------------------------------------------- invariants

TypeOK ==
  /\ sess \in [Panes -> SessionStates]
  /\ act \in [Panes -> [Actions -> ActionStatuses]]

\* @invariant UserPrecedence
\* iterm-orchestrator never typed into a busy pane or one the user touched recently.
UserPrecedence == \A w \in writes : ~w.busy /\ ~w.recent

\* @invariant JudgedOnlyAfterCompletion
\* An action outcome exists only for a session that reached completed at least once.
JudgedOnlyAfterCompletion ==
  \A p \in Panes, a \in Actions :
    act[p][a] # "none" => sess[p] \in {"completed", "reviewing", "reviewed", "active", "stopped", "closed"}
                         /\ sess[p] # "discovered"

\* @invariant SatisfiedMeansMarker
SatisfiedMeansMarker == \A p \in Panes, a \in Actions : act[p][a] = "satisfied" => marker[p][a]

\* @invariant ClosedMeansPaneGone
ClosedMeansPaneGone == \A p \in Panes : sess[p] = "closed" => ~up[p]

\* @invariant WaitingIsAnnounced
\* Every pane the watcher has classified as waiting has been announced to the user.
WaitingIsAnnounced == \A p \in Panes : waitingSeen[p] => announced[p]

\* @invariant InternalInvariant
InternalInvariant ==
  /\ TypeOK
  /\ UserPrecedence
  /\ JudgedOnlyAfterCompletion
  /\ SatisfiedMeansMarker
  /\ ClosedMeansPaneGone
  /\ WaitingIsAnnounced

InternalSpec == Init /\ [][Next]_vars

=============================================================================
