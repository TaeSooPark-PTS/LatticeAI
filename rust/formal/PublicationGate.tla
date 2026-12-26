-------------------------- MODULE PublicationGate --------------------------
EXTENDS Integers, FiniteSets

CONSTANTS Publishers, Revokers, MaxEpoch, AnnouncesBeforeReading

VARIABLES epoch, closed, inflight, phase, permit, waits, ended

vars == <<epoch, closed, inflight, phase, permit, waits, ended>>
None == [epoch |-> -1, closed |-> FALSE]
State == [epoch |-> epoch, closed |-> closed]

Init ==
  /\ epoch = 0
  /\ closed = FALSE
  /\ inflight = 0
  /\ phase = [p \in Publishers |-> "idle"]
  /\ permit = [p \in Publishers |-> None]
  /\ waits = [r \in Revokers |-> 0]
  /\ ended = 0

Move(p, to) == phase' = [phase EXCEPT ![p] = to]

Issue(p) ==
  /\ phase[p] = "idle"
  /\ ~closed
  /\ permit' = [permit EXCEPT ![p] = State]
  /\ UNCHANGED <<epoch, closed, inflight, phase, waits, ended>>

Announce(p) ==
  /\ phase[p] = "idle"
  /\ permit[p] # None
  /\ IF AnnouncesBeforeReading
     THEN inflight' = inflight + 1 /\ Move(p, "announced")
     ELSE /\ inflight' = inflight
          /\ Move(p, IF permit[p] = State THEN "read" ELSE "idle")
  /\ UNCHANGED <<epoch, closed, permit, waits, ended>>

Read(p) ==
  /\ \/ /\ phase[p] = "announced"
        /\ IF permit[p] = State
           THEN Move(p, "publishing") /\ UNCHANGED inflight
           ELSE Move(p, "idle") /\ inflight' = inflight - 1
     \/ /\ phase[p] = "read"
        /\ inflight' = inflight + 1
        /\ Move(p, "publishing")
  /\ UNCHANGED <<epoch, closed, permit, waits, ended>>

Leave(p) ==
  /\ phase[p] = "publishing"
  /\ inflight' = inflight - 1
  /\ Move(p, "idle")
  /\ UNCHANGED <<epoch, closed, permit, waits, ended>>

EndEpoch(r) ==
  /\ waits[r] = 0
  /\ epoch < MaxEpoch
  /\ epoch' = epoch + 1
  /\ closed' \in {closed, TRUE}
  /\ waits' = [waits EXCEPT ![r] = epoch + 1]
  /\ UNCHANGED <<inflight, phase, permit, ended>>

Drained(r) ==
  /\ waits[r] > 0
  /\ inflight = 0
  /\ ended' = IF waits[r] > ended THEN waits[r] ELSE ended
  /\ waits' = [waits EXCEPT ![r] = 0]
  /\ UNCHANGED <<epoch, closed, inflight, phase, permit>>

GiveUpWaiting(r) ==
  /\ waits[r] > 0
  /\ waits' = [waits EXCEPT ![r] = 0]
  /\ UNCHANGED <<epoch, closed, inflight, phase, permit, ended>>

Reopen ==
  /\ closed
  /\ closed' = FALSE
  /\ UNCHANGED <<epoch, inflight, phase, permit, waits, ended>>

Next ==
  \/ Reopen
  \/ \E p \in Publishers : Issue(p) \/ Announce(p) \/ Read(p) \/ Leave(p)
  \/ \E r \in Revokers : EndEpoch(r) \/ Drained(r) \/ GiveUpWaiting(r)

Spec == Init /\ [][Next]_vars

NothingIsPublishedAfterADrainedRevocation ==
  \A p \in Publishers : phase[p] = "publishing" => permit[p].epoch >= ended
EveryPublisherIsCounted ==
  inflight = Cardinality({p \in Publishers : phase[p] \in {"announced", "publishing"}})
NoPermitOfAClosedScope == \A p \in Publishers : ~permit[p].closed
ARevocationStands == [][epoch' >= epoch]_vars
=============================================================================
