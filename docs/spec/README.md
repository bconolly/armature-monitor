# TLA+ pilot: monitor start and stop

`instance.tla` models how sessions, hooks and monitor processes for one project interact. It is a design check. Nothing verifies that the Rust matches it, and it is not part of CI.

## Run it

Needs Java 11 or later and `tla2tools.jar` from the official v1.7.4 release of `tlaplus/tlaplus`. The jar is not committed. SHA-256 of the copy used: `936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88` (computed locally; the jar reports revision 5a47802, the v1.7.4 tag).

```
cd docs/spec
java -cp <path>/tla2tools.jar tlc2.TLC -metadir <temp dir> -config instance_safety.cfg instance.tla
```

## Results (27/12/2026, three sessions, 38,324 distinct states)

| Config | Rule | Result |
|---|---|---|
| `instance_safety.cfg` | At most one monitor per project; a live session always has a monitor or its own process on the way | holds |
| `instance_stops.cfg` | Once all sessions have ended, no monitor is left (without the idle stop) | **fails** |
| `instance_ghost.cfg` | The same rule as an invariant, for the shortest trace | **fails** |

Removing the lock, or joining without attaching, makes the safety config fail, so its pass is not empty.

## What fails

A `SessionEnd` detach is sent once. If it arrives before the monitor has recorded that session, it is lost or has no effect, and the session is then attached after it ended:

1. **First session:** it ends before its monitor is listening. The monitor then starts with that session attached.
2. **Joining session:** it ends before the process it spawned has joined the running monitor. That process then attaches it.

Either way the monitor outlives every session until the 30 minute idle stop, where AC-55 asks for the grace period plus 5 s. Both were reproduced against `app/managed.rs` with temporary tests, which are not committed. The window is short: the session must end while a monitor process is still starting.

## Limits

Not modelled: the idle stop, crashes, the 64 session cap, a session id resumed after it ended, and a start-race loser that gives up after 5 s. Timers have no length in the model.
