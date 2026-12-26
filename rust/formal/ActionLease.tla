---------------------------- MODULE ActionLease ----------------------------
EXTENDS Integers, FiniteSets

CONSTANTS Workers, Budget, MaxInflight, MaxRevocations, ComparesBeforeWriting

VARIABLES generation, remaining, inflight, phase, seen, spent, used

vars == <<generation, remaining, inflight, phase, seen, spent, used>>
Word == [generation |-> generation, remaining |-> remaining, inflight |-> inflight]
Unchanged(w) == ~ComparesBeforeWriting \/ seen[w] = Word

Init ==
  /\ generation = 0
  /\ remaining = Budget
  /\ inflight = 0
  /\ phase = [w \in Workers |-> "idle"]
  /\ seen = [w \in Workers |-> Word]
  /\ spent = [w \in Workers |-> FALSE]
  /\ used = 0

Move(w, to) == phase' = [phase EXCEPT ![w] = to]
Look(w) == seen' = [seen EXCEPT ![w] = Word]

StartReserving(w) ==
  /\ phase[w] = "idle"
  /\ Look(w)
  /\ Move(w, "reserving")
  /\ UNCHANGED <<generation, remaining, inflight, spent, used>>

Refused(w) ==
  /\ phase[w] = "reserving"
  /\ \/ seen[w].generation # 0
     \/ seen[w].remaining = 0
     \/ seen[w].inflight >= MaxInflight
  /\ Move(w, "idle")
  /\ UNCHANGED <<generation, remaining, inflight, seen, spent, used>>

Reserve(w) ==
  /\ phase[w] = "reserving"
  /\ seen[w].generation = 0
  /\ seen[w].remaining > 0
  /\ seen[w].inflight < MaxInflight
  /\ IF Unchanged(w)
     THEN /\ generation' = seen[w].generation
          /\ remaining' = seen[w].remaining - 1
          /\ inflight' = seen[w].inflight + 1
          /\ Move(w, "holding")
          /\ UNCHANGED seen
     ELSE /\ Look(w)
          /\ UNCHANGED <<generation, remaining, inflight, phase>>
  /\ UNCHANGED <<spent, used>>

Act(w) ==
  /\ phase[w] = "holding"
  /\ \E acts \in BOOLEAN :
       /\ spent' = [spent EXCEPT ![w] = acts]
       /\ used' = used + (IF acts THEN 1 ELSE 0)
  /\ Look(w)
  /\ Move(w, "settling")
  /\ UNCHANGED <<generation, remaining, inflight>>

Settle(w) ==
  /\ phase[w] = "settling"
  /\ IF Unchanged(w)
     THEN /\ generation' = seen[w].generation
          /\ inflight' = seen[w].inflight - 1
          /\ remaining' = seen[w].remaining
               + (IF ~spent[w] /\ seen[w].generation = 0 THEN 1 ELSE 0)
          /\ Move(w, "idle")
          /\ UNCHANGED seen
     ELSE /\ Look(w)
          /\ UNCHANGED <<generation, remaining, inflight, phase>>
  /\ UNCHANGED <<spent, used>>

Revoke ==
  /\ generation < MaxRevocations
  /\ generation' = generation + 1
  /\ UNCHANGED <<remaining, inflight, phase, seen, spent, used>>

Next ==
  \/ Revoke
  \/ \E w \in Workers :
       StartReserving(w) \/ Refused(w) \/ Reserve(w) \/ Act(w) \/ Settle(w)

Spec == Init /\ [][Next]_vars

Holding == {w \in Workers : phase[w] \in {"holding", "settling"}}
Unspent == {w \in Workers : phase[w] = "settling" /\ ~spent[w]}
Undecided == {w \in Workers : phase[w] = "holding"}

NeverMoreThanTheBudget == used + remaining <= Budget
EveryReservationIsCounted == inflight = Cardinality(Holding)
NeverMoreAtOnceThanAllowed == Cardinality(Holding) <= MaxInflight
TheBudgetAddsUp ==
  generation = 0 =>
    used + remaining + Cardinality(Unspent) + Cardinality(Undecided) = Budget
NothingStartsAfterARevocation == [][inflight' > inflight => generation = 0]_vars
NothingComesBackAfterARevocation == [][generation > 0 => remaining' <= remaining]_vars
ARevocationStands == [][generation' >= generation]_vars
=============================================================================
