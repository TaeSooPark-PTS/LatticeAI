-------------------------- MODULE DurableWorkflow --------------------------
EXTENDS Integers, FiniteSets

CONSTANTS Runners, Approvers, MaxCrashes, MaxTokens, OneRunnerAtATime, ComparesRevisions

VARIABLES run, held, phase, crashes, effects, known, consumed, cancelled

vars == <<run, held, phase, crashes, effects, known, consumed, cancelled>>

Init ==
  /\ run = [revision |-> 0, status |-> "pending", step |-> "pending",
            receipt |-> FALSE, approved |-> FALSE, token |-> 0]
  /\ held = [a \in Runners \cup Approvers |-> run]
  /\ phase = [a \in Runners \cup Approvers |-> "idle"]
  /\ crashes = 0
  /\ effects = 0
  /\ known = 0
  /\ consumed = [t \in 1..MaxTokens |-> 0]
  /\ cancelled = FALSE

Move(a, to) == phase' = [phase EXCEPT ![a] = to]
Fresh(a) == ~ComparesRevisions \/ held[a].revision = run.revision
Successor(next) == [next EXCEPT !.revision = run.revision + 1]
Recovered(r) ==
  IF r.step # "running" THEN r
  ELSE [r EXCEPT !.step = IF r.receipt THEN "completed" ELSE "pending",
                 !.status = IF @ = "running" THEN "pending" ELSE @]

Load(r) ==
  /\ phase[r] = "idle"
  /\ OneRunnerAtATime => \A other \in Runners : phase[other] = "idle"
  /\ run.status \notin {"cancelled", "completed"}
  /\ run' = IF run.step = "running" THEN Successor(Recovered(run)) ELSE run
  /\ held' = [held EXCEPT ![r] = run']
  /\ Move(r, "loaded")
  /\ UNCHANGED <<crashes, effects, known, consumed, cancelled>>

Save(a, next, to) ==
  IF Fresh(a)
  THEN /\ run' = Successor(next)
       /\ held' = [held EXCEPT ![a] = run']
       /\ Move(a, to)
  ELSE /\ Move(a, IF a \in Runners THEN "superseded" ELSE "idle")
       /\ UNCHANGED <<run, held>>

AskForApproval(r) ==
  /\ phase[r] = "loaded"
  /\ ~held[r].approved
  /\ known < MaxTokens
  /\ Save(r, [held[r] EXCEPT !.token = known + 1, !.status = "waiting", !.step = "waiting"], "idle")
  /\ known' = known + 1
  /\ UNCHANGED <<crashes, effects, consumed, cancelled>>

GiveUp(r) ==
  /\ phase[r] = "loaded"
  /\ ~held[r].approved
  /\ known = MaxTokens
  /\ Move(r, "idle")
  /\ UNCHANGED <<run, held, crashes, effects, known, consumed, cancelled>>

Replay(r) ==
  /\ phase[r] = "loaded"
  /\ held[r].approved
  /\ held[r].receipt
  /\ Save(r, [held[r] EXCEPT !.step = "completed"], "finishing")
  /\ UNCHANGED <<crashes, effects, known, consumed, cancelled>>

Begin(r) ==
  /\ phase[r] = "loaded"
  /\ held[r].approved
  /\ ~held[r].receipt
  /\ Save(r, [held[r] EXCEPT !.step = "running", !.status = "running"], "running")
  /\ UNCHANGED <<crashes, effects, known, consumed, cancelled>>

Perform(r) ==
  /\ phase[r] = "running"
  /\ effects' = effects + 1
  /\ held' = [held EXCEPT ![r].receipt = TRUE, ![r].step = "completed"]
  /\ Move(r, "performed")
  /\ UNCHANGED <<run, crashes, known, consumed, cancelled>>

Checkpoint(r) ==
  /\ phase[r] = "performed"
  /\ Save(r, held[r], "finishing")
  /\ UNCHANGED <<crashes, effects, known, consumed, cancelled>>

Complete(r) ==
  /\ phase[r] = "finishing"
  /\ Save(r, [held[r] EXCEPT !.status = "completed"], "idle")
  /\ UNCHANGED <<crashes, effects, known, consumed, cancelled>>

HandIn(r) ==
  /\ phase[r] = "superseded"
  /\ run' = Successor([run EXCEPT !.receipt = @ \/ held[r].receipt])
  /\ Move(r, "idle")
  /\ UNCHANGED <<held, crashes, effects, known, consumed, cancelled>>

Crash(r) ==
  /\ phase[r] # "idle"
  /\ crashes < MaxCrashes
  /\ crashes' = crashes + 1
  /\ Move(r, "idle")
  /\ UNCHANGED <<run, held, effects, known, consumed, cancelled>>

Present(a) ==
  /\ phase[a] = "idle"
  /\ held' = [held EXCEPT ![a] = Recovered(run)]
  /\ Move(a, "deciding")
  /\ UNCHANGED <<run, crashes, effects, known, consumed, cancelled>>

Approve(a) ==
  /\ phase[a] = "deciding"
  /\ IF held[a].status = "waiting" /\ held[a].token \in 1..known
     THEN /\ Save(a, [held[a] EXCEPT !.token = 0, !.approved = TRUE,
                                     !.status = "pending", !.step = "pending"], "idle")
          /\ consumed' = IF Fresh(a)
                         THEN [consumed EXCEPT ![held[a].token] = @ + 1]
                         ELSE consumed
     ELSE Move(a, "idle") /\ UNCHANGED <<run, held, consumed>>
  /\ UNCHANGED <<crashes, effects, known, cancelled>>

Cancel(a) ==
  /\ phase[a] = "deciding"
  /\ held[a].status \notin {"completed", "cancelled"}
  /\ Save(a, [held[a] EXCEPT !.token = 0, !.status = "cancelled",
                             !.step = IF @ = "completed" THEN @ ELSE "cancelled"], "idle")
  /\ cancelled' = (cancelled \/ Fresh(a))
  /\ UNCHANGED <<crashes, effects, known, consumed>>

Next ==
  \/ \E r \in Runners :
       \/ Load(r) \/ AskForApproval(r) \/ GiveUp(r) \/ Replay(r) \/ Begin(r)
       \/ Perform(r) \/ Checkpoint(r) \/ Complete(r) \/ HandIn(r) \/ Crash(r)
  \/ \E a \in Approvers : Present(a) \/ Approve(a) \/ Cancel(a)

Spec == Init /\ [][Next]_vars

AnApprovalCountsOnce == \A t \in 1..MaxTokens : consumed[t] <= 1
NothingRunsWithoutApproval ==
  effects > 0 => \E t \in 1..MaxTokens : consumed[t] = 1
AStepRunsAgainOnlyAfterACrash == effects <= 1 + crashes
AReceiptIsTrue == run.receipt => effects > 0
ACancelStands == cancelled => run.status = "cancelled"
NothingRunsAgainOnceItIsRecorded == [][run.receipt => effects' = effects]_vars
=============================================================================
