----------------------------- MODULE Internal -----------------------------
\* INTERNAL VIEW of the iterm-orchestrator daemon: watcher (src/watcher.rs), session book
\* (src/session.rs), action engine (src/invariants.rs), the safe_write guard, and the closure /
\* harvest endpoints the orchestrator agent drives (src/server.rs).
\*
\* What is abstracted: time is two booleans per pane (busy = agent processing, recent = user
\* typed within policy.user_quiet_secs); transcript markers are one boolean per (pane, action);
\* the orchestrator agent is nondeterministic (AgentResolve may or may not nudge; the user's
\* decision is any decision). All panes belong to one project, so per-project dedupe of
\* self-improvement harvests is per-session dedupe inside that project.
\*
\* Attention (classifying a pane as waiting and announcing it) is its own component,
\* Attention.tla: it shares only up/busy with this one, and checking both together exceeded the
\* 120 s TLC budget (decomposed 2026-10-24 rather than narrowing constants).
EXTENDS Core

VARIABLES
  up,            \* [Panes -> BOOLEAN]  pane exists in iTerm2
  busy,          \* [Panes -> BOOLEAN]  agent is processing
  recent,        \* [Panes -> BOOLEAN]  user typed within the quiet window
  sess,          \* [Panes -> SessionStates]
  everCompleted, \* [Panes -> BOOLEAN]  the session reached completed at least once
  marker,        \* [Panes -> [Actions -> BOOLEAN]]  transcript shows the action done
  signal,        \* [Panes -> BOOLEAN]  WorkCompleted emitted and not yet judged
  act,           \* [Panes -> [Actions -> ActionStatuses]]
  badWrite,      \* BOOLEAN  iterm-orchestrator typed into a busy pane or one the user just used
  decision,      \* [Panes -> Decisions]  the user's closure decision
  harvests       \* [Panes -> 0..2]  self-improvement harvests recorded for the session

vars == <<up, busy, recent, sess, everCompleted, marker, signal, act, badWrite, decision, harvests>>

Init ==
  /\ up = [p \in Panes |-> TRUE]
  /\ busy = [p \in Panes |-> FALSE]
  /\ recent = [p \in Panes |-> FALSE]
  /\ sess = [p \in Panes |-> "discovered"]
  /\ everCompleted = [p \in Panes |-> FALSE]
  /\ marker = [p \in Panes |-> [a \in Actions |-> FALSE]]
  /\ signal = [p \in Panes |-> FALSE]
  /\ act = [p \in Panes |-> [a \in Actions |-> "none"]]
  /\ badWrite = FALSE
  /\ decision = [p \in Panes |-> "none"]
  /\ harvests = [p \in Panes |-> 0]

\* Watcher::safe_write: the pane is idle and the user has been quiet.
SafeToWrite(p) == up[p] /\ ~busy[p] /\ ~recent[p]

\* @action UserPrompt
\* @layer internal
\* @controllability unit_direct
\* UserPromptSubmit hook: note_prompt. A prompt in an inactive or closed session resumes it.
UserPrompt(p) ==
  /\ up[p]
  /\ busy' = [busy EXCEPT ![p] = TRUE]
  /\ recent' = [recent EXCEPT ![p] = TRUE]
  /\ sess' = [sess EXCEPT ![p] = Go(@, "active")]
  /\ decision' = [decision EXCEPT ![p] = IF Go(sess[p], "active") = "active" THEN AfterActive(@) ELSE @]
  /\ UNCHANGED <<up, everCompleted, marker, signal, act, badWrite, harvests>>

\* @action AgentActivity
\* @layer internal
\* @controllability unit_direct
\* Tool use, a notification or SessionStart from the session running in the tab: a Claude hook
\* from the tab terminal's foreground agent, or Codex rollout lines / hooks routed by thread to
\* the tab bound to it. An inactive or closed session is back, on the same record. Hooks from
\* child agents that inherited the tab id never reach here (UNMODELED/hook-routing: the model
\* has one session per pane, so it assumes every hook lands on its own pane).
AgentActivity(p) ==
  /\ up[p]
  /\ sess' = [sess EXCEPT ![p] = Go(@, "active")]
  /\ decision' = [decision EXCEPT ![p] = IF Go(sess[p], "active") = "active" THEN AfterActive(@) ELSE @]
  /\ UNCHANGED <<up, busy, recent, everCompleted, marker, signal, act, badWrite, harvests>>

\* @action QuietPeriod
\* @layer internal
\* @controllability unit_direct
QuietPeriod(p) ==
  /\ recent[p]
  /\ recent' = [recent EXCEPT ![p] = FALSE]
  /\ UNCHANGED <<up, busy, sess, everCompleted, marker, signal, act, badWrite, decision, harvests>>

\* @action AgentCloseOut
\* @layer internal
\* @controllability unit_direct
\* The agent does an action's work itself (transcript gains the marker).
AgentCloseOut(p, a) ==
  /\ up[p] /\ busy[p] /\ ~marker[p][a]
  /\ marker' = [marker EXCEPT ![p][a] = TRUE]
  /\ UNCHANGED <<up, busy, recent, sess, everCompleted, signal, act, badWrite, decision, harvests>>

\* @action Stop
\* @layer internal
\* @controllability unit_direct
\* Stop hook: note_stop; a completion pattern moves to completed and emits WorkCompleted.
Stop(p, completes) ==
  /\ up[p] /\ busy[p]
  /\ busy' = [busy EXCEPT ![p] = FALSE]
  /\ LET stopped == Go(sess[p], "stopped")
         final == IF completes THEN Go(stopped, "completed") ELSE stopped
     IN /\ sess' = [sess EXCEPT ![p] = final]
        /\ everCompleted' = [everCompleted EXCEPT ![p] = @ \/ final = "completed"]
        /\ signal' = [signal EXCEPT ![p] = final = "completed"]
  /\ UNCHANGED <<up, recent, marker, act, badWrite, decision, harvests>>

\* @action Judge
\* @layer internal
\* @controllability unit_direct
\* Engine::handle on WorkCompleted: record each action once. Satisfied when the transcript has
\* the marker; otherwise pending, queued on the agenda for the orchestrator agent.
Judge(p, a) ==
  /\ signal[p]
  /\ act[p][a] = "none"
  /\ act' = [act EXCEPT ![p][a] = IF marker[p][a] THEN "satisfied" ELSE "pending"]
  /\ signal' = [signal EXCEPT ![p] = \E b \in Actions : b # a /\ act[p][b] = "none"]
  /\ UNCHANGED <<up, busy, recent, sess, everCompleted, marker, badWrite, decision, harvests>>

\* @action AgentResolve
\* @layer internal
\* @controllability unit_direct
\* The orchestrator agent judges a pending action; it may nudge the pane, through safe_write.
AgentResolve(p, a, nudge) ==
  /\ act[p][a] = "pending"
  /\ act' = [act EXCEPT ![p][a] = "done"]
  /\ LET wrote == nudge /\ SafeToWrite(p)
     IN badWrite' = (badWrite \/ (wrote /\ (busy[p] \/ recent[p] \/ ~up[p])))
  /\ UNCHANGED <<up, busy, recent, sess, everCompleted, marker, signal, decision, harvests>>

\* @action PaneClosed
\* @layer internal
\* @controllability unit_direct
\* poll_once sees the pane gone (closed by the user, iTerm2 quit, machine restart): the session
\* becomes inactive -- never closed.
PaneClosed(p) ==
  /\ up[p]
  /\ up' = [up EXCEPT ![p] = FALSE]
  /\ busy' = [busy EXCEPT ![p] = FALSE]
  /\ sess' = [sess EXCEPT ![p] = IF @ \in Live THEN "inactive" ELSE @]
  /\ UNCHANGED <<recent, everCompleted, marker, signal, act, badWrite, decision, harvests>>

\* @action SessionEnd
\* @layer internal
\* @controllability unit_direct
\* SessionEnd hook: the agent exited; the pane stays.
SessionEnd(p) ==
  /\ up[p] /\ ~busy[p] /\ sess[p] \in Live
  /\ sess' = [sess EXCEPT ![p] = "inactive"]
  /\ UNCHANGED <<up, busy, recent, everCompleted, marker, signal, act, badWrite, decision, harvests>>

\* @action Decide
\* @layer internal
\* @controllability unit_direct
\* POST /sessions/:id/decision with the user's answer: closing decisions close the session.
Decide(p, d) ==
  /\ sess[p] = "inactive"
  /\ decision[p] \in {"none", "keep"}
  /\ d # "none"
  /\ decision' = [decision EXCEPT ![p] = d]
  /\ sess' = [sess EXCEPT ![p] = IF d \in Closing THEN Go(@, "closed") ELSE @]
  /\ UNCHANGED <<up, busy, recent, everCompleted, marker, signal, act, badWrite, harvests>>

\* @action Harvest
\* @layer internal
\* @controllability unit_direct
\* query_session + POST /sessions/:id/harvest: refused when already harvested.
Harvest(p) ==
  /\ decision[p] = "close_request"
  /\ harvests[p] = 0
  /\ harvests' = [harvests EXCEPT ![p] = @ + 1]
  /\ UNCHANGED <<up, busy, recent, sess, everCompleted, marker, signal, act, badWrite, decision>>

\* @action Reopen
\* @layer internal
\* @controllability unit_direct
\* POST /sessions/:id/reopen (or the relaunch plan after recover iterm/mac): a new pane resumes it.
Reopen(p) ==
  /\ ~up[p] /\ sess[p] \in {"inactive", "closed"}
  /\ up' = [up EXCEPT ![p] = TRUE]
  /\ sess' = [sess EXCEPT ![p] = "active"]
  /\ decision' = [decision EXCEPT ![p] = AfterActive(@)]
  /\ UNCHANGED <<busy, recent, everCompleted, marker, signal, act, badWrite, harvests>>

Next ==
  \E p \in Panes :
    \/ UserPrompt(p) \/ AgentActivity(p) \/ QuietPeriod(p)
    \/ PaneClosed(p) \/ SessionEnd(p) \/ Harvest(p) \/ Reopen(p)
    \/ \E c \in BOOLEAN : Stop(p, c)
    \/ \E d \in Decisions : Decide(p, d)
    \/ \E a \in Actions : AgentCloseOut(p, a) \/ Judge(p, a) \/ \E n \in BOOLEAN : AgentResolve(p, a, n)

\* ---------------------------------------------------------------- invariants

TypeOK ==
  /\ sess \in [Panes -> SessionStates]
  /\ act \in [Panes -> [Actions -> ActionStatuses]]
  /\ decision \in [Panes -> Decisions]
  /\ harvests \in [Panes -> 0..2]

\* @invariant UserPrecedence
\* iterm-orchestrator never typed into a busy pane or one the user touched recently.
UserPrecedence == ~badWrite

\* @invariant JudgedOnlyAfterCompletion
JudgedOnlyAfterCompletion ==
  \A p \in Panes, a \in Actions : act[p][a] # "none" => everCompleted[p]

\* @invariant SatisfiedMeansMarker
SatisfiedMeansMarker == \A p \in Panes, a \in Actions : act[p][a] = "satisfied" => marker[p][a]

\* @invariant PaneGoneMeansNotLive
\* A session without a pane is inactive or closed: never silently kept as live.
PaneGoneMeansNotLive == \A p \in Panes : ~up[p] => sess[p] \in {"inactive", "closed"}

\* @invariant ClosedOnlyByDecision
\* Only the user's closing decision closes a session.
ClosedOnlyByDecision == \A p \in Panes : sess[p] = "closed" => decision[p] \in Closing

\* @invariant HarvestAtMostOnce
\* A session's self-improvement findings are collected at most once (per-project dedupe).
HarvestAtMostOnce == \A p \in Panes : harvests[p] <= 1

\* @invariant InternalInvariant
InternalInvariant ==
  /\ TypeOK
  /\ UserPrecedence
  /\ JudgedOnlyAfterCompletion
  /\ SatisfiedMeansMarker
  /\ PaneGoneMeansNotLive
  /\ ClosedOnlyByDecision
  /\ HarvestAtMostOnce

InternalSpec == Init /\ [][Next]_vars

=============================================================================
