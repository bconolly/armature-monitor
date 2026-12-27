------------------------------ MODULE instance ------------------------------
(* How sessions and monitor processes for ONE project interact when they    *)
(* start and stop: the SessionStart and SessionEnd hooks, the lock, the      *)
(* control socket and the grace timer.                                       *)
(*                                                                           *)
(* Models monitor-server/src/app/managed.rs (session_start, session_end,     *)
(* acquire, run), adapters/instance.rs (claim, bind, serve) and              *)
(* monitor-core/src/plugin/instance.rs (step). Nothing checks the Rust       *)
(* against this file; keep them in step by hand.                             *)
(*                                                                           *)
(* Left out: the 30 minute idle stop, crashes, the 64 session cap, a session *)
(* id that is resumed after it ended, and a start-race loser that gives up   *)
(* after JOIN_WAIT. Timers have no length: a timer that can fire may fire at *)
(* any moment, so check each trace against the real durations.               *)
EXTENDS Naturals, Sequences, FiniteSets

CONSTANT Sessions

(* A session starts at most once and spawns at most one process, so a        *)
(* monitor process is named by the session that spawned it.                  *)
VARIABLES
    session,   \* new, spawning (hook found no monitor), live, ended
    phase,     \* none, acquiring, claimed, bound, serving, stopped, unlinked, exited
    attached,  \* sessions each monitor believes are attached; {} is Draining
    queue      \* requests sent to a bound socket that nobody is accepting on yet

vars == <<session, phase, attached, queue>>

Holding == {"claimed", "bound", "serving", "stopped", "unlinked"}
LockHeld == \E m \in Sessions : phase[m] \in Holding
In(p) == {m \in Sessions : phase[m] = p}

TypeOK ==
    /\ session \in [Sessions -> {"new", "spawning", "live", "ended"}]
    /\ phase \in [Sessions -> Holding \cup {"none", "acquiring", "exited"}]
    /\ attached \in [Sessions -> SUBSET Sessions]
    /\ \A i \in 1..Len(queue) : queue[i] \in {"attach", "detach"} \X Sessions

Init ==
    /\ session = [s \in Sessions |-> "new"]
    /\ phase = [m \in Sessions |-> "none"]
    /\ attached = [m \in Sessions |-> {}]
    /\ queue = <<>>

(* A client that times out has still sent its line. A repeat of the last     *)
(* request for a session changes nothing, so it is dropped to stay finite.   *)
Enqueue(verb, s) ==
    LET mine == SelectSeq(queue, LAMBDA q : q[2] = s)
    IN IF mine # <<>> /\ mine[Len(mine)] = <<verb, s>>
       THEN queue
       ELSE Append(queue, <<verb, s>>)

Apply(verb, s, set) == IF verb = "attach" THEN set \cup {s} ELSE set \ {s}

-----------------------------------------------------------------------------
(* Hooks                                                                     *)

StartJoins(s) ==
    /\ session[s] = "new"
    /\ \E m \in In("serving") :
         attached' = [attached EXCEPT ![m] = Apply("attach", s, @)]
    /\ session' = [session EXCEPT ![s] = "live"]
    /\ UNCHANGED <<phase, queue>>

(* No socket, no answer in time, or a monitor that is stopping.              *)
StartFindsNone(s) ==
    /\ session[s] = "new"
    /\ In("serving") = {}
    /\ session' = [session EXCEPT ![s] = "spawning"]
    /\ queue' = IF In("bound") # {} THEN Enqueue("attach", s) ELSE queue
    /\ UNCHANGED <<phase, attached>>

Spawn(s) ==
    /\ session[s] = "spawning"
    /\ session' = [session EXCEPT ![s] = "live"]
    /\ phase' = [phase EXCEPT ![s] = "acquiring"]
    /\ UNCHANGED <<attached, queue>>

(* One detach, never retried. With no socket it is lost.                     *)
End(s) ==
    /\ session[s] = "live"
    /\ session' = [session EXCEPT ![s] = "ended"]
    /\ attached' = [m \in Sessions |->
         IF phase[m] = "serving" THEN Apply("detach", s, attached[m]) ELSE attached[m]]
    /\ queue' = IF In("bound") # {} THEN Enqueue("detach", s) ELSE queue
    /\ UNCHANGED phase

-----------------------------------------------------------------------------
(* Monitor process m                                                         *)

Move(m, from, to) == phase[m] = from /\ phase' = [phase EXCEPT ![m] = to]

Claim(m) ==
    /\ ~LockHeld
    /\ Move(m, "acquiring", "claimed")
    /\ UNCHANGED <<session, attached, queue>>

JoinWinner(m) ==
    /\ \E w \in In("serving") :
         attached' = [attached EXCEPT ![w] = Apply("attach", m, @)]
    /\ Move(m, "acquiring", "exited")
    /\ UNCHANGED <<session, queue>>

JoinTimesOut(m) ==
    /\ phase[m] = "acquiring"
    /\ In("bound") # {}
    /\ queue' = Enqueue("attach", m)
    /\ UNCHANGED <<session, phase, attached>>

Bind(m) ==
    /\ Move(m, "claimed", "bound")
    /\ UNCHANGED <<session, attached, queue>>

(* The lifetime starts with the session on the command line, live or not.    *)
Serve(m) ==
    /\ Move(m, "bound", "serving")
    /\ attached' = [attached EXCEPT ![m] = {m}]
    /\ UNCHANGED <<session, queue>>

Drain(m) ==
    /\ phase[m] = "serving"
    /\ queue # <<>>
    /\ attached' = [attached EXCEPT ![m] = Apply(Head(queue)[1], Head(queue)[2], @)]
    /\ queue' = Tail(queue)
    /\ UNCHANGED <<session, phase>>

GraceEnds(m) ==
    /\ attached[m] = {}
    /\ Move(m, "serving", "stopped")
    /\ UNCHANGED <<session, attached, queue>>

Unlink(m) ==
    /\ Move(m, "stopped", "unlinked")
    /\ queue' = <<>>
    /\ UNCHANGED <<session, attached>>

Release(m) ==
    /\ Move(m, "unlinked", "exited")
    /\ UNCHANGED <<session, attached, queue>>

Monitor(m) ==
    \/ Claim(m) \/ JoinWinner(m) \/ Bind(m) \/ Serve(m)
    \/ Drain(m) \/ GraceEnds(m) \/ Unlink(m) \/ Release(m)

Next == \E s \in Sessions :
    \/ StartJoins(s) \/ StartFindsNone(s) \/ Spawn(s) \/ End(s)
    \/ Monitor(s) \/ JoinTimesOut(s)

(* Processes keep running; nothing obliges a session to start or end.        *)
Spec == Init /\ [][Next]_vars /\ \A m \in Sessions : WF_vars(Monitor(m))

-----------------------------------------------------------------------------
(* Rule 1: never more than one monitor holds the project.                    *)
OneMonitor == Cardinality({m \in Sessions : phase[m] \in Holding}) <= 1

(* Rule 2: a live session is attached, or its own process is on the way.     *)
LiveIsCovered == \A s \in Sessions : session[s] = "live" =>
    \/ \E m \in In("serving") : s \in attached[m]
    \/ phase[s] \in {"acquiring", "claimed", "bound"}

(* Rule 3: once every session has ended, no monitor is left. Checked without *)
(* the idle stop, which would hide a failure for up to 30 minutes.           *)
AllEnded == \A s \in Sessions : session[s] \in {"new", "ended"}
MonitorStops ==
    <>[]AllEnded => <>[](\A m \in Sessions : phase[m] \in {"none", "exited"})

(* The same rule as an invariant, which gives the shortest trace.            *)
Settled == queue = <<>> /\ \A m \in Sessions : phase[m] \in {"none", "serving", "exited"}
NoGhost == Settled =>
    \A m \in In("serving") : \A s \in attached[m] : session[s] # "ended"
=============================================================================
