------------------------------ MODULE Rundown ------------------------------
\* Remote Control entry point and the local daily clock. Separate from pane-session
\* closure: replacing an orchestrator tab does not decide a user's project session.
EXTENDS Naturals, FiniteSets
VARIABLES tabs, phase, day, sent, badMorning
vars == <<tabs, phase, day, sent, badMorning>>
Init == /\ tabs = {} /\ phase = "morning" /\ day = 0
        /\ sent = {} /\ badMorning = FALSE
\* Daemon startup / recovery only restores an absent entry point.
Restore == /\ tabs = {} /\ tabs' = {"agent"}
           /\ UNCHANGED <<phase, day, sent, badMorning>>
\* Open the new scheduled tab before retiring previous owned tabs. Failure to
\* open has no transition. Unrelated panes are outside this owned-tab domain.
Check == /\ tabs' = {"check"}
         /\ UNCHANGED <<phase, day, sent, badMorning>>
Daily == /\ phase = "evening" /\ day \notin sent
         /\ tabs' = {"daily"} /\ sent' = sent \cup {day}
         /\ badMorning' = badMorning \/ phase = "morning"
         /\ UNCHANGED <<phase, day>>
Close == /\ tabs # {} /\ tabs' = {}
         /\ UNCHANGED <<phase, day, sent, badMorning>>
Evening == /\ phase = "morning" /\ phase' = "evening"
           /\ UNCHANGED <<tabs, day, sent, badMorning>>
Morning == /\ phase = "evening" /\ day < 2
           /\ phase' = "morning" /\ day' = day + 1
           /\ UNCHANGED <<tabs, sent, badMorning>>
Next == Restore \/ Check \/ Daily \/ Close \/ Evening \/ Morning
OneOwnedTab == Cardinality(tabs) <= 1
NightlyOnly == ~badMorning
RundownSpec == Init /\ [][Next]_vars
=============================================================================
