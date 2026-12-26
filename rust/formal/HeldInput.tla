----------------------------- MODULE HeldInput -----------------------------
EXTENDS Integers, FiniteSets

CONSTANTS Hands, Slots, NoSlot, MaxAborts, ReadsTheEpochAgain

VARIABLES state, down, epoch, phase, plan, at, alive, watcher, found

vars == <<state, down, epoch, phase, plan, at, alive, watcher, found>>
worker == <<phase, plan, at>>
guard == <<watcher, found>>

Init ==
  /\ state = [s \in Slots |-> "free"]
  /\ down = [s \in Slots |-> FALSE]
  /\ epoch = 0
  /\ phase = [h \in Hands |-> "idle"]
  /\ plan = [h \in Hands |-> 0]
  /\ at = [h \in Hands |-> NoSlot]
  /\ alive = TRUE
  /\ watcher = "idle"
  /\ found = {}

Go(h, from, to) == alive /\ phase[h] = from /\ phase' = [phase EXCEPT ![h] = to]

Plan(h) ==
  /\ Go(h, "idle", "planned")
  /\ plan' = [plan EXCEPT ![h] = epoch]
  /\ UNCHANGED <<state, down, epoch, at, alive, guard>>

Refuse(h) ==
  /\ plan[h] # epoch
  /\ Go(h, "planned", "idle")
  /\ UNCHANGED <<state, down, epoch, plan, at, alive, guard>>

Check(h) ==
  /\ plan[h] = epoch
  /\ Go(h, "planned", "checked")
  /\ UNCHANGED <<state, down, epoch, plan, at, alive, guard>>

Claim(h, s) ==
  /\ state[s] = "free"
  /\ Go(h, "checked", "claimed")
  /\ state' = [state EXCEPT ![s] = "claiming"]
  /\ at' = [at EXCEPT ![h] = s]
  /\ UNCHANGED <<down, epoch, plan, alive, guard>>

Intend(h) ==
  /\ Go(h, "claimed", "intended")
  /\ state' = [state EXCEPT ![at[h]] = "intent"]
  /\ UNCHANGED <<down, epoch, plan, at, alive, guard>>

ReadAgain(h) ==
  /\ IF ReadsTheEpochAgain /\ plan[h] # epoch
     THEN /\ Go(h, "intended", "idle")
          /\ state' = [state EXCEPT ![at[h]] = IF @ = "intent" THEN "free" ELSE @]
     ELSE /\ Go(h, "intended", "pressing")
          /\ UNCHANGED state
  /\ UNCHANGED <<down, epoch, plan, at, alive, guard>>

Press(h) ==
  /\ Go(h, "pressing", "pressed")
  /\ down' = [down EXCEPT ![at[h]] = TRUE]
  /\ UNCHANGED <<state, epoch, plan, at, alive, guard>>

Posted(h) ==
  /\ Go(h, "pressed", "posted")
  /\ state' = [state EXCEPT ![at[h]] = IF @ = "intent" THEN "posted" ELSE @]
  /\ UNCHANGED <<down, epoch, plan, at, alive, guard>>

ClaimRelease(h) ==
  /\ Go(h, "posted", "releasing")
  /\ state' = [state EXCEPT ![at[h]] = "releasing"]
  /\ UNCHANGED <<down, epoch, plan, at, alive, guard>>

LetGo(h) ==
  /\ Go(h, "releasing", "released")
  /\ down' = [down EXCEPT ![at[h]] = FALSE]
  /\ UNCHANGED <<state, epoch, plan, at, alive, guard>>

Free(h) ==
  /\ Go(h, "released", "idle")
  /\ state' = [state EXCEPT ![at[h]] = "free"]
  /\ UNCHANGED <<down, epoch, plan, at, alive, guard>>

Die ==
  /\ alive
  /\ alive' = FALSE
  /\ UNCHANGED <<state, down, epoch, worker, guard>>

RaiseAbort ==
  /\ watcher = "idle"
  /\ epoch < MaxAborts
  /\ epoch' = epoch + 1
  /\ watcher' = "raised"
  /\ UNCHANGED <<state, down, worker, alive, found>>

Held == {s \in Slots : state[s] \notin {"free", "claiming"}}

LookOnly ==
  /\ watcher = "raised"
  /\ watcher' = "looked"
  /\ found' = Held
  /\ UNCHANGED <<state, down, epoch, worker, alive>>

EndWorker ==
  /\ watcher = "raised"
  /\ watcher' = "alone"
  /\ alive' = FALSE
  /\ UNCHANGED <<state, down, epoch, worker, found>>

LookAlone ==
  /\ watcher = "alone"
  /\ watcher' = "releasing"
  /\ found' = Held
  /\ UNCHANGED <<state, down, epoch, worker, alive>>

Recover(s) ==
  /\ watcher = "releasing"
  /\ s \in found
  /\ down' = [down EXCEPT ![s] = FALSE]
  /\ state' = [state EXCEPT ![s] = "free"]
  /\ found' = found \ {s}
  /\ UNCHANGED <<epoch, worker, alive, watcher>>

Finish ==
  /\ \/ watcher = "looked"
     \/ watcher = "releasing" /\ found = {}
  /\ watcher' = IF watcher = "looked" THEN "idle" ELSE "done"
  /\ found' = {}
  /\ UNCHANGED <<state, down, epoch, worker, alive>>

Next ==
  \/ Die \/ RaiseAbort \/ LookOnly \/ EndWorker \/ LookAlone \/ Finish
  \/ \E s \in Slots : Recover(s) \/ \E h \in Hands : Claim(h, s)
  \/ \E h \in Hands :
       \/ Plan(h) \/ Refuse(h) \/ Check(h) \/ Intend(h) \/ ReadAgain(h)
       \/ Press(h) \/ Posted(h) \/ ClaimRelease(h) \/ LetGo(h) \/ Free(h)

Spec == Init /\ [][Next]_vars

NothingIsDownWithoutARecord ==
  \A s \in Slots : down[s] => state[s] \in {"intent", "posted", "releasing"}
NothingStaysDownAfterRecovery == watcher = "done" => \A s \in Slots : ~down[s]
EveryLaterPressWasSeen ==
  watcher = "looked" =>
    \A h \in Hands :
      phase[h] = "pressing" /\ plan[h] < epoch => at[h] \in found
NoSlotHasTwoOwners ==
  \A one, two \in Hands :
    /\ one # two
    /\ phase[one] \notin {"idle", "planned", "checked"}
    /\ phase[two] \notin {"idle", "planned", "checked"}
    => at[one] # at[two]
=============================================================================
