# TLA+ pilot: monitor start and stop

`instance.tla` models how sessions, hooks and monitor processes for one project interact. It is a design check. Nothing verifies that the Rust matches it, and it is not part of CI.

## Run it

Needs Java 11 or later and `tla2tools.jar` from the official v1.7.4 release of `tlaplus/tlaplus`. The jar is not committed. SHA-256 of the copy used: `936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88` (computed locally; the jar reports revision 5a47802, the v1.7.4 tag).

```
cd docs/spec
java -cp <path>/tla2tools.jar tlc2.TLC -metadir <temp dir> -config instance_safety.cfg instance.tla
```

## Results (27/12/2026, three sessions)

| Config | Rule | Before the fix (38,324 distinct states) | Now (253,454) |
|---|---|---|---|
| `instance_safety.cfg` | At most one monitor per project; a live session always has a monitor or its own process on the way | holds | holds |
| `instance_stops.cfg` | Once all sessions have ended, no monitor is left (without the idle stop) | **fails** | holds |
| `instance_ghost.cfg` | The same rule as an invariant, for the shortest trace | **fails** | holds |

Removing the lock, or joining without attaching, makes the safety config fail, so its pass is not empty.

## What was found, and the fix

A `SessionEnd` detach is sent once. Sent before the monitor had recorded the session, it was lost or had no effect, and the monitor then held the ended session until the 30 minute idle stop (AC-55 asks for the grace period plus 5 s). That happened to the first session, ending before its monitor listened, and to a joining session, ending before its own process had joined.

Now the end hook writes an empty `<key>.<session>.ended` marker before it sends the detach, the start hook clears it, and the monitor looks for it after every attach. A stopping monitor removes only markers 10 s old or older: a variant that removes all of them fails `instance_stops.cfg` and `instance_ghost.cfg`, because a process for that session may still be starting.

## Limits

Not modelled: the idle stop, crashes, the 64 session cap, a session id resumed after it ended, a start-race loser that gives up after 5 s, and a session that ends while the binary is still being downloaded on first use (no process or hook of ours can write its marker then). Timers and marker ages have no length in the model.
