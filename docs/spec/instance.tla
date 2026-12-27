------------------------------ MODULE instance ------------------------------
(* How sessions and monitor processes for ONE project interact when they    *)
(* start and stop: the SessionStart and SessionEnd hooks, the lock, the      *)
(* control socket, the ended markers and the grace timer.                    *)
(*                                                                           *)
(* Models monitor-server/src/app/managed.rs (session_start, session_end,     *)
(* acquire, run), app/control.rs (handle, drop_if_ended),                    *)
(* adapters/instance.rs (claim, bind, serve, the markers) and                *)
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
    session,   \* new, spawning (hook found no monitor), live,
               \* ending (marker written, detach not sent yet), ended
    phase,     \* none, acquiring, claimed, bound, serving, stopped, unlinked, exited
    attached,  \* sessions each monitor believes are attached; {} is Draining
    queue,     \* requests sent to a bound socket that nobody is accepting on yet
    marks,     \* sessions whose ended marker is on disk
    check      \* attached sessions whose marker the monitor has yet to look for

vars == <<session, phase, attached, queue, marks, check>>

Holding == {"claimed", "bound", "serving", "stopped", "unlinked"}
LockHeld == \E m \in Sessions : phase[m] \in Holding
In(p) == {m \in Sessions : phase[m] = p}

TypeOK ==
    /\ session \in [Sessions -> {"new", "spawning", "live", "ending", "ended"}]
    /\ phase \in [Sessions -> Holding \cup {"none", "acquiring", "exited"}]
    /\ attached \in [Sessions -> SUBSET Sessions]
    /\ \A i \in 1..Len(queue) : queue[i] \in {"attach", "detach"} \X Sessions
    /\ marks \subseteq Sessions
    /\ check \subseteq Sessions

Init ==
    /\ session = [s \in Sessions |-> "new"]
    /\ phase = [m \in Sessions |-> "none"]
    /\ attached = [m \in Sessions |-> {}]
    /\ queue = <<>>
    /\ marks = {}
    /\ check = {}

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

(* The start hook also clears the session's own marker first. No session    *)
(* is resumed here, so there is never one to clear.                          *)
StartJoins(s) ==
    /\ session[s] = "new"
    /\ \E m \in In("serving") :
         attached' = [attached EXCEPT ![m] = Apply("attach", s, @)]
    /\ session' = [session EXCEPT ![s] = "live"]
    /\ check' = check \cup {s}
    /\ UNCHANGED <<phase, queue, marks>>

(* No socket, no answer in time, or a monitor that is stopping.              *)
StartFindsNone(s) ==
    /\ session[s] = "new"
    /\ In("serving") = {}
    /\ session' = [session EXCEPT ![s] = "spawning"]
    /\ queue' = IF In("bound") # {} THEN Enqueue("attach", s) ELSE queue
    /\ UNCHANGED <<phase, attached, marks, check>>

Spawn(s) ==
    /\ session[s] = "spawning"
    /\ session' = [session EXCEPT ![s] = "live"]
    /\ phase' = [phase EXCEPT ![s] = "acquiring"]
    /\ UNCHANGED <<attached, queue, marks, check>>

(* The end hook writes the marker, then sends the detach: two steps, so a    *)
(* monitor can look between them.                                            *)
Mark(s) ==
    /\ session[s] = "live"
    /\ session' = [session EXCEPT ![s] = "ending"]
    /\ marks' = marks \cup {s}
    /\ UNCHANGED <<phase, attached, queue, check>>

(* One detach, never retried. With no socket it is lost.                     *)
End(s) ==
    /\ session[s] = "ending"
    /\ session' = [session EXCEPT ![s] = "ended"]
    /\ attached' = [m \in Sessions |->
         IF phase[m] = "serving" THEN Apply("detach", s, attached[m]) ELSE attached[m]]
    /\ queue' = IF In("bound") # {} THEN Enqueue("detach", s) ELSE queue
    /\ UNCHANGED <<phase, marks, check>>

-----------------------------------------------------------------------------
(* Monitor process m                                                         *)

Move(m, from, to) == phase[m] = from /\ phase' = [phase EXCEPT ![m] = to]

Claim(m) ==
    /\ ~LockHeld
    /\ Move(m, "acquiring", "claimed")
    /\ UNCHANGED <<session, attached, queue, marks, check>>

JoinWinner(m) ==
    /\ \E w \in In("serving") :
         attached' = [attached EXCEPT ![w] = Apply("attach", m, @)]
    /\ Move(m, "acquiring", "exited")
    /\ check' = check \cup {m}
    /\ UNCHANGED <<session, queue, marks>>

JoinTimesOut(m) ==
    /\ phase[m] = "acquiring"
    /\ In("bound") # {}
    /\ queue' = Enqueue("attach", m)
    /\ UNCHANGED <<session, phase, attached, marks, check>>

Bind(m) ==
    /\ Move(m, "claimed", "bound")
    /\ UNCHANGED <<session, attached, queue, marks, check>>

(* The lifetime starts with the session on the command line, live or not.    *)
Serve(m) ==
    /\ Move(m, "bound", "serving")
    /\ attached' = [attached EXCEPT ![m] = {m}]
    /\ check' = {m}
    /\ UNCHANGED <<session, queue, marks>>

(* The marker is looked for after the attach, never before, so an end that   *)
(* lands between the two is still seen. The read and the detach are one      *)
(* step, as the code holds its state lock over both; the attach before them  *)
(* is a separate step, which allows at least the code's interleavings.       *)
Check(m) ==
    /\ phase[m] = "serving"
    /\ \E s \in check :
         /\ check' = check \ {s}
         /\ attached' = IF s \in marks THEN [attached EXCEPT ![m] = @ \ {s}] ELSE attached
    /\ UNCHANGED <<session, phase, queue, marks>>

Drain(m) ==
    /\ phase[m] = "serving"
    /\ queue # <<>>
    /\ attached' = [attached EXCEPT ![m] = Apply(Head(queue)[1], Head(queue)[2], @)]
    /\ queue' = Tail(queue)
    /\ check' = IF Head(queue)[1] = "attach" THEN check \cup {Head(queue)[2]} ELSE check
    /\ UNCHANGED <<session, phase, marks>>

GraceEnds(m) ==
    /\ attached[m] = {}
    /\ Move(m, "serving", "stopped")
    /\ check' = {}
    /\ UNCHANGED <<session, attached, queue, marks>>

Unlink(m) ==
    /\ Move(m, "stopped", "unlinked")
    /\ queue' = <<>>
    /\ UNCHANGED <<session, attached, marks, check>>

(* Before it lets go, the monitor removes old markers. A young one is one    *)
(* whose process may still be starting, or whose detach is not sent yet;     *)
(* the model has no clock, so it says that directly. The code says "10 s     *)
(* old or older", longer than a process takes to claim or give up.           *)
Release(m) ==
    /\ Move(m, "unlinked", "exited")
    /\ marks' = {s \in marks : phase[s] = "acquiring" \/ session[s] = "ending"}
    /\ UNCHANGED <<session, attached, queue, check>>

Monitor(m) ==
    \/ Claim(m) \/ JoinWinner(m) \/ Bind(m) \/ Serve(m)
    \/ Drain(m) \/ Check(m) \/ GraceEnds(m) \/ Unlink(m) \/ Release(m)

Next == \E s \in Sessions :
    \/ StartJoins(s) \/ StartFindsNone(s) \/ Spawn(s) \/ Mark(s) \/ End(s)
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
Settled == queue = <<>> /\ check = {} /\ \A m \in Sessions : phase[m] \in {"none", "serving", "exited"}
NoGhost == Settled =>
    \A m \in In("serving") : \A s \in attached[m] : session[s] # "ended"
=============================================================================
