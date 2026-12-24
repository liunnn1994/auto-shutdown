--------------------------- MODULE AutoShutdown ---------------------------
EXTENDS Naturals, Sequences, FiniteSets
CONSTANTS MaxSwitches, MaxEvents
VARIABLES power, wire, pending, msg, monitor, age, timeout, ui, timer, click
core == <<power, wire, pending, msg, monitor, age, timeout, ui, timer>>
vars == <<core, click>>

\* A fresh challenge per round. "reply" may remain in flight across a reboot.
Frames == {"idle", "probe", "queued", "reply", "old", "other", "invalid"}
Phases == {"waiting", "online", "suspect", "lost"}
Episode == {"counting", "later", "cancelled", "sent"}
Acks == Cardinality({i \in DOMAIN msg : msg[i] = "ack"})
Front == IF msg = <<>> THEN "none" ELSE Head(msg)
TypeOK ==
    /\ click \in {"none", "current", "stale"}
    /\ power \in BOOLEAN /\ wire \in Frames /\ pending \in 0..MaxSwitches
    /\ Len(msg) <= MaxEvents /\ Acks <= pending
    /\ \A i \in DOMAIN msg : msg[i] \in {"ack", "online", "suspect", "lost"}
    /\ monitor \in Phases /\ age \in 0..2 /\ timeout \in 1..2
    /\ ui \in (Phases \ {"lost"}) \cup Episode /\ timer \in 0..2

Init ==
    /\ click = "none"
    /\ power \in BOOLEAN /\ wire = "idle" /\ pending = 0 /\ msg = <<>>
    /\ monitor = "waiting" /\ age = 0 /\ timeout \in 1..2
    /\ ui = "waiting" /\ timer = 0

Switch ==
    /\ pending < MaxSwitches /\ pending' = pending + 1
    /\ ui' = "waiting" /\ timer' = 0
    /\ UNCHANGED <<power, wire, msg, monitor, age, timeout>>

\* Old results precede the ack. New results may queue behind it.
Apply ==
    /\ pending > Acks /\ wire = "idle" /\ Len(msg) < MaxEvents
    /\ msg' = Append(msg, "ack") /\ monitor' = "waiting" /\ age' = 0
    /\ UNCHANGED <<power, wire, pending, timeout, ui, timer>>

Begin ==
    /\ wire = "idle" /\ Len(msg) < MaxEvents /\ pending = Acks
    /\ wire' = "probe"
    /\ UNCHANGED <<power, pending, msg, monitor, age, timeout, ui, timer>>

Radio ==
    /\ wire # "idle"
    /\ \/ power /\ wire = "probe" /\ wire' = "queued"
       \/ power /\ wire = "queued" /\ wire' = "reply"
       \/ wire' \in {"old", "other", "invalid"}
    /\ UNCHANGED <<power, pending, msg, monitor, age, timeout, ui, timer>>

PowerChange ==
    /\ power' = ~power
    /\ wire' = IF wire = "queued" THEN "probe" ELSE wire
    /\ UNCHANGED <<pending, msg, monitor, age, timeout, ui, timer>>

\* Failure can end a scan at any stage, including after publication.
Finish ==
    /\ wire # "idle" /\ wire' = "idle"
    /\ LET phase == CASE wire = "reply" -> "online"
                      [] monitor \in {"waiting", "lost"} -> monitor
                      [] age >= timeout -> "lost"
                      [] OTHER -> "suspect"
       IN /\ monitor' = phase
          /\ msg' = IF phase = monitor THEN msg ELSE Append(msg, phase)
    /\ age' = IF wire = "reply" THEN 0 ELSE age
    /\ UNCHANGED <<power, pending, timeout, ui, timer>>

Deliver ==
    /\ msg # <<>> /\ msg' = Tail(msg)
    /\ pending' = IF Front = "ack" THEN pending - 1 ELSE pending
    /\ IF pending > 0 THEN UNCHANGED <<ui, timer>>
       ELSE /\ ui' = IF Front = "lost" THEN "counting" ELSE Front
            /\ timer' = IF Front = "lost" THEN 2 ELSE 0
    /\ UNCHANGED <<power, wire, monitor, age, timeout>>

Configure ==
    /\ ui # "counting" /\ timeout' = 3 - timeout
    /\ UNCHANGED <<power, wire, pending, msg, monitor, age, ui, timer>>

\* UI pump processes queued messages before checking deadlines.
Tick ==
    /\ msg = <<>>
    /\ age' = IF monitor # "waiting" /\ age < 2 THEN age + 1 ELSE age
    /\ ui' = CASE timer # 1 -> ui
               [] ui = "later" -> "counting"
               [] OTHER -> "sent"
    /\ timer' = CASE timer = 0 -> 0
                  [] timer = 1 /\ ui = "later" -> 2
                  [] OTHER -> timer - 1
    /\ UNCHANGED <<power, wire, pending, msg, monitor, timeout>>

Choice ==
    /\ ui = "counting" /\ ui' \in {"cancelled", "later"}
    /\ timer' = IF ui' = "later" THEN 1 ELSE 0
    /\ UNCHANGED <<power, wire, pending, msg, monitor, age, timeout>>

\* Compare the rendered countdown id with the active id at dispatch.
Press == ui = "counting" /\ click = "none" /\ click' = "current" /\ UNCHANGED core
Dispatch ==
    /\ click # "none" /\ click' = "none"
    /\ IF click = "current" /\ ui = "counting"
       THEN ui' = "sent" /\ timer' = 0
       ELSE UNCHANGED <<ui, timer>>
    /\ UNCHANGED <<power, wire, pending, msg, monitor, age, timeout>>

Next ==
    \/ Press \/ Dispatch
    \/ /\ Switch \/ Apply \/ Begin \/ Radio \/ PowerChange \/ Finish
          \/ Deliver \/ Configure \/ Tick \/ Choice
       /\ click' = IF click = "current" /\ ui' # "counting" THEN "stale" ELSE click
Spec == Init /\ [][Next]_vars
        /\ WF_core(Apply) /\ WF_core(Begin) /\ WF_core(Finish)
        /\ WF_core(Deliver) /\ WF_core(Tick) /\ WF_vars(Dispatch)

SessionSafe ==
    /\ (click = "current" => ui = "counting")
    /\ (pending > 0 => ui = "waiting")
    /\ (ui \in Episode => pending = 0 /\ (monitor = "lost" \/ Front = "online"))
    /\ (timer > 0) = (ui \in {"counting", "later"})
    /\ (monitor = "waiting" => ui = "waiting")
    /\ (Front = "lost" /\ pending = 0 => ui \in {"online", "suspect"})

CorrectLoss == [][(monitor # "lost" /\ monitor' = "lost") =>
    (monitor \in {"online", "suspect"} /\ age >= timeout /\ wire # "reply")]_vars
FreshOnly == [][(Finish /\ wire # "reply") =>
    (age' = age /\ monitor' # "online")]_vars
Deadline == [][(Tick /\ ui = "counting" /\ timer = 1) => ui' = "sent"]_vars
OnceOnly == [][(ui # "sent" /\ ui' = "sent") =>
    (ui = "counting" /\ ((Dispatch /\ click = "current") \/ (timer = 1 /\ msg = <<>> /\ Tick)))]_vars
StaleIgnored == [][(Dispatch /\ click = "stale") => UNCHANGED core]_vars
NoReopen == [][(ui \in {"sent", "cancelled"}) =>
    ui' \in {ui, "online", "waiting"}]_vars
RecoveryClears == [][(Front = "online" /\ pending = 0 /\ Deliver) =>
    (ui' = "online" /\ timer' = 0)]_vars

Reminder == (ui = "later") ~> (ui \in {"counting", "online", "waiting"})
\* Stable outage after arming, no switch/cancel or repeated postponement.
Outage == (<>[](wire # "reply" /\ pending = 0 /\ monitor # "waiting" /\ ui # "cancelled")
           /\ <>[][~Choice]_vars) => <>[](ui = "sent")
\* Healthy link means every subsequent scan receives a valid current reply.
Healthy == (<>[](power /\ pending = 0) /\ <>[][Finish => wire = "reply"]_vars)
           => <>[](ui = "online")
=============================================================================
