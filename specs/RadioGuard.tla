---------------------------- MODULE RadioGuard ----------------------------
EXTENDS Naturals, Sequences, FiniteSets
CONSTANTS Capacity, History, Window, Gap, Valid
VARIABLES queue, tokens, recent, rejected, cooldown, published
vars == <<queue, tokens, recent, rejected, cooldown, published>>
Requests == Valid \cup {"bad"}
Items(q) == {q[i] : i \in DOMAIN q}
Seen == {recent[i].id : i \in {j \in DOMAIN recent : recent[j].ttl > 0}}

Init ==
    /\ queue = <<>> /\ tokens = Capacity /\ recent = <<>>
    /\ rejected = FALSE /\ cooldown = 0 /\ published = "none"
Reboot ==
    /\ queue' = <<>> /\ tokens' = Capacity /\ recent' = <<>>
    /\ rejected' = FALSE /\ cooldown' = 0 /\ published' = "none"
Enqueue(r) ==
    /\ tokens > 0 /\ Len(queue) < Capacity
    /\ r \notin Items(queue) \cup Seen /\ ~(r = "bad" /\ rejected)
    /\ queue' = Append(queue, r) /\ tokens' = tokens - 1
    /\ UNCHANGED <<recent, rejected, cooldown, published>>

Remember(r) ==
    Append(IF Len(recent) = History THEN Tail(recent) ELSE recent,
           [id |-> r, ttl |-> Window])

\* Both IE updates must succeed for the firmware to record publication.
Process ==
    /\ queue # <<>> /\ queue' = Tail(queue) /\ UNCHANGED tokens
    /\ LET r == Head(queue) IN
       /\ rejected' = (rejected \/ r = "bad")
       /\ \/ /\ r \in Valid /\ r \notin Seen /\ cooldown = 0
             /\ recent' = Remember(r) /\ cooldown' = Gap /\ published' = r
          \/ /\ published' = "none" /\ UNCHANGED <<recent, cooldown>>

Dec(n) == IF n = 0 THEN 0 ELSE n - 1
Tick ==
    /\ tokens' = IF tokens < Capacity THEN tokens + 1 ELSE tokens
    /\ cooldown' = Dec(cooldown)
    /\ recent' = [i \in DOMAIN recent |-> [recent[i] EXCEPT !.ttl = Dec(@)]]
    /\ UNCHANGED <<queue, rejected, published>>

Next == (\E r \in Requests : Enqueue(r)) \/ Process \/ Tick \/ Reboot
Spec == Init /\ [][Next]_vars /\ WF_vars(Process) /\ WF_vars(Tick)

Bounds ==
    /\ tokens \in 0..Capacity /\ Len(queue) <= Capacity /\ Len(recent) <= History
    /\ cooldown \in 0..Gap /\ Items(queue) \subseteq Requests
    /\ Cardinality(Items(queue)) = Len(queue)
    /\ Items(queue) \cap Seen = {}
    /\ (rejected => "bad" \notin Items(queue))
    /\ published \in Valid \cup {"none"}
    /\ \A i \in DOMAIN recent : recent[i].id \in Valid /\ recent[i].ttl \in 0..Window
NoOverwrite == [][(Len(queue') > Len(queue)) =>
    (tokens > 0 /\ tokens' + 1 = tokens /\ SubSeq(queue',1,Len(queue)) = queue)]_vars
Publication == [][(Process /\ published' # "none") =>
    (published' = Head(queue) /\ published' \in Valid /\ cooldown = 0
      /\ published' \notin Seen /\ published' \in Seen' /\ cooldown' = Gap
      /\ recent'[Len(recent')] = [id |-> published', ttl |-> Window])]_vars
FailedPublish == [][(Process /\ published' = "none") =>
    UNCHANGED <<recent, cooldown>>]_vars
Drains == \A r \in Requests : (r \in Items(queue)) ~> (r \notin Items(queue))
=============================================================================
