# Deferred findings

Minor review findings that are not fixed in their task go here, one row each. Finding ids are `<task id>-code-<n>` and `<task id>-sec-<n>`, numbered in order of appearance. A proven flaky test gets `<task id>-flaky-<n>`. Write a one-line summary with file:line. Never put secrets, tokens or presigned URLs here. Show the owner the open rows before the judge runs.

Status is one of: `open`, `planned in <task id>`, `fixed in <task id>`, `dropped by owner, msg: "<owner's words>"`. Only the owner drops a finding. `fixed in <task id>` records that a later task fixed it. The task must be `done` in `progress.md` and not the row's own task. A `-flaky-` row is never `fixed in`.

| id | task | finding | reviewer | status |
|----|------|---------|----------|--------|
| T3-sec-1 | T3 | crates/monitor-server/src/redact.rs:23 redact() does not cover PEM private key blocks | carry-over from pre-Armature self-review, not an Armature reviewer | planned in T6 |
| T3-sec-2 | T3 | crates/monitor-server/src/redact.rs:23 redact() does not cover JWT, Stripe and Slack token shapes | carry-over from pre-Armature self-review, not an Armature reviewer | fixed in T7 |
| T3-sec-3 | T3 | crates/monitor-server/src/redact.rs:23 redact() does not cover URL userinfo (user:pass@host) | carry-over from pre-Armature self-review, not an Armature reviewer | planned in T6 |
| T3-sec-4 | T3 | crates/monitor-server/src/redact.rs:23 redact() does not cover Authorization: Basic or x-api-key headers | carry-over from pre-Armature self-review, not an Armature reviewer | fixed in T7 |
| T3-sec-5 | T3 | crates/monitor-server/src/redact.rs:23 redact() does not cover next-line YAML values after a secret key | carry-over from pre-Armature self-review, not an Armature reviewer | planned in T6 |
| T3-sec-6 | T3 | crates/monitor-server/src/redact.rs:24 collects the whole input into Vec<char>, so callers must bound reads before redact | carry-over from pre-Armature self-review, not an Armature reviewer | planned in T6 |
| T3-sec-7 | T3 | redact must run on raw text before JSON serialisation, never on serialised output (ingest contract) | carry-over from pre-Armature self-review, not an Armature reviewer | fixed in T9 |
| T1-sec-1 | T1 | crates/monitor-core/src/event.rs:81 Snapshot::apply has no MAX_AGENTS cap, so unbounded agent ids could exhaust memory; cap and evict oldest Done agent | security-reviewer | fixed in T8 |
| T1-sec-2 | T1 | crates/monitor-core/src/event.rs Edit.old and Edit.new are plain String, so capped and redacted before serialisation rests on caller discipline; consider a Redacted newtype built only by the redactor | security-reviewer | fixed in T53 |
| T1-sec-3 | T1 | crates/monitor-core/src/event.rs derive(Debug) on Edit prints file content; consider a manual Debug that omits old and new | security-reviewer | fixed in T53 |
| T1-sec-4 | T1 | crates/monitor-core/src/event.rs de-dup by Edit.id lets a forged hook edit reusing a real tool-use id hide the genuine edit from the panel; depends on how the hook task assigns ids | security-reviewer | fixed in T48 |
| T1-sec-5 | T1 | crates/monitor-core/src/event.rs TaskRow.turn is u8 and accepts any value; the progress parser must reject turns above 4 | security-reviewer | fixed in T54 |
| T1-sec-6 | T1 | Cargo.lock proptest dev-dependency pulls borsh, proc-macro-crate and toml_edit via bit-vec; check whether default features can be trimmed | security-reviewer | fixed in T67 |
| T1-sec-7 | T1 | crates/monitor-core/src/event.rs Event payload structs accept unknown fields; consider deny_unknown_fields on payload structs at the ingest boundary once the wire contract is decided | security-reviewer | fixed in T48 |
| T1-sec-8 | T1 | crates/monitor-core/src/event.rs lowercase wire kinds are now an external contract; the ingest and client tasks should pin them with a per-variant test | security-reviewer | fixed in T48 |
| T3-code-5 | T3 | crates/monitor-server/src/redact.rs:257 redaction not idempotent when NBSP or U+3000 follows an assignment separator and straddles the 16 KiB cap; second pass redacts the truncation suffix; no exposure, settles after two passes; fix by not starting a value on the suffix at end of text | code-reviewer | fixed in T47 |
| T4-code-1 | T4 | .github/workflows/ci.yml:26 template comment about a wasm32 clippy line remains; add a monitor-core wasm32 build line and extend to monitor-client in T13 | code-reviewer | fixed in T13 |
| T4-sec-2 | T4 | .github/workflows/ci.yml action SHA pins and dependencies.md versions not independently verified against upstream tags (impostor-commit check); dependencies.md records short SHAs only | security-reviewer | fixed in T67 |
| T4-sec-3 | T4 | .github/workflows/ci.yml push trigger has no branch filter so PR branches run CI twice; cost only, consider a concurrency group | security-reviewer | fixed in T67 |
| T4-sec-4 | T4 | .github/workflows/ci.yml cargo audit has no --deny warnings so unmaintained or yanked crates do not fail the build | security-reviewer | fixed in T67 |
| T4-sec-5 | T4 | .github/workflows/ci.yml cargo audit fetches the advisory database at run time and it is not pinned; expected for the tool | security-reviewer | fixed in T67 |
| T5-code-1 | T5 | docs/dev/transcript-shape.md:135 activity rule attributes by file and has a read-time clock fallback; attribute by line agentId and drop the fallback so replay never wakes an agent | code-reviewer | fixed in T9 |
| T5-code-2 | T5 | docs/dev/transcript-shape.md:170 several transcript files need one line buffer and offset per file, or a file id on Chunk; the TranscriptSource port in architecture.md has one offset; replay cap per file | code-reviewer | fixed in T11 |
| T5-code-3 | T5 | crates/monitor-server/tests/fixtures/session.jsonl:12 toolUseResult.newString differs from the Edit input new_string on line 11; make them match | code-reviewer | planned in T63 |
| T5-sec-1 | T5 | docs/dev/transcript-shape.md treat agentId as untrusted and validate it before use as a map key; never build a file path from it | security-reviewer | fixed in T9 |
| T5-sec-2 | T5 | docs/dev/transcript-shape.md extend the no-symlink regular-file-only rule to the session directory, subagents directory and each agent file and meta file | security-reviewer | fixed in T12 |
| T5-sec-3 | T5 | docs/dev/transcript-shape.md cap and redact meta agentType and description before display, reduce agentType to a role-name charset, never forward the Agent prompt | security-reviewer | fixed in T12 |
| T5-sec-4 | T5 | docs/dev/transcript-shape.md choose the T9 line-cap value explicitly; too large weakens the DoS limit, too small drops edits | security-reviewer | fixed in T9 |
| T6-code-9 | T6 | crates/monitor-core/src/redact/scan.rs:317 first-word-only redaction leaks spaced passphrases and typed bindings such as a const API_KEY with an explicit type; add to Known limits in mod.rs or fix | code-reviewer | fixed in T47 |
| T6-sec-8 | T6 | crates/monitor-core/src/redact/scan.rs skip_tags comment is false: repeated tag words re-enter assignment, quadratic in the 20 KiB bound but first pass only; fix the comment or stop matching inside a tag word | security-reviewer | fixed in T47 |
| T6-sec-9 | T6 | crates/monitor-core/src/redact/scan.rs bare_run is 0 after a non-breaking or ideographic space following the separator, so the whole value stays visible; skip Unicode whitespace after the separator | security-reviewer | fixed in T7 |
| T7-code-1 | T7 | crates/monitor-core/src/redact/tokens.rs:263 property test shape index range is hard-coded to the fixture count; pick from the list or assert the length | code-reviewer | planned in T63 |
| T7-code-2 | T7 | crates/monitor-core/src/redact/tokens.rs:183 tests and code landed in one commit so history cannot show red first; commit failing tests separately in later tasks | code-reviewer | dropped by owner, msg: "approve all" |
| T7-sec-4 | T7 | crates/monitor-core/src/redact/mod.rs a token cut at the bound_input window edge can leave up to 9 characters of a Stripe or Slack body; apply the cut-window fail-closed rule | security-reviewer | fixed in T47 |
| T7-sec-5 | T7 | crates/monitor-core/src/redact/tokens.rs Slack workflow and trigger webhook URLs under hooks.slack.com are bearer URLs and are not covered | security-reviewer | fixed in T47 |
| T7-sec-6 | T7 | crates/monitor-core/src/redact/scan.rs skip_tags skips only space and tab after a tag, so a Unicode space after a YAML tag leaves the value visible; use is_inline_space | security-reviewer | fixed in T47 |
| T7-sec-7 | T7 | crates/monitor-core/src/redact/scan.rs bearer skips only space and tab; comma-separated Authorization setters and curl -u user:pass are not covered | security-reviewer | fixed in T47 |
| T8-code-2 | T8 | crates/monitor-core/src/event.rs:146 name-keyed upsert lets a Done from an older same-name spawn replace an Active entry; skip a Done whose id differs from an Active entry | code-reviewer | fixed in T48 |
| T8-code-3 | T8 | crates/monitor-core/src/event.rs:166 at the cap observe evicts the first-inserted Asleep entry, not the longest idle; evict by smallest last_ms or fix the comment | code-reviewer | fixed in T48 |
| T8-code-4 | T8 | crates/monitor-core/src/activity.rs:8 MAX_AGENTS doc line sits above MAX_SKEW_MS; move it above MAX_AGENTS | code-reviewer | fixed in T48 |
| T8-sec-1 | T8 | crates/monitor-core/src/event.rs agent names are not redacted or length-capped in monitor-core; T9 must pass the agent field through the field cap and redactor and add a planted-secret test | security-reviewer | fixed in T9 |
| T8-sec-2 | T8 | crates/monitor-core/src/event.rs 32 distinct non-Done names lock out new agents and a name flood evicts Asleep activity entries before the first Tick; ingest could rate-limit new names | security-reviewer | fixed in T48 |
| T8-sec-3 | T8 | crates/monitor-core/src/activity.rs a record with a far-future ts_ms still pins last_ms so that agent never wakes; clamp Activity and Edit ts_ms to now plus MAX_SKEW_MS in State::observed (Tick source is fixed in T11) | security-reviewer | fixed in T48 |
| T9-code-1 | T9 | crates/monitor-core/src/ingest/mod.rs:13 Ingest ties one line buffer to one extractor; subagent files need one extractor per session and one line buffer per file, and the fallback edit id needs a file key | code-reviewer | fixed in T11 |
| T9-code-2 | T9 | crates/monitor-core/src/ingest/extract.rs:313 module doc says control characters are dropped from every string but edit bodies are only redacted; fix the doc or strip control characters except tab and newlines before redact | code-reviewer | fixed in T53 |
| T9-code-3 | T9 | crates/monitor-core/src/ingest/mod.rs:156 chunking property cut offsets stop at 8000 of a 13 KB fixture; generate cuts across the whole input | code-reviewer | planned in T63 |
| T9-sec-1 | T9 | crates/monitor-core/src/ingest/extract.rs:307 path_denied can miss a denied part when the path is over 16 KiB and has a control character inside it; run it on the control-stripped full path before any length check | security-reviewer | fixed in T53 |
| T9-sec-3 | T9 | crates/monitor-core/src/ingest/extract.rs:257 pending spawn role strings are stored at full length, up to about 32 MiB across 64 entries; cap the role at 16 KiB when pushed | security-reviewer | fixed in T55 |
| T9-sec-4 | T9 | crates/monitor-core/src/ingest/extract.rs cleaned does not strip bidi and format characters such as U+202E, so a name or path can mislead in the UI; strip them or handle in the client | security-reviewer | fixed in T55 |
| T10-code-1 | T10 | crates/monitor-server/src/http/bootstrap.rs:14 Entropy now lives in ports.rs; move Launch to the app layer | code-reviewer | fixed in T12 |
| T10-code-2 | T10 | crates/monitor-server/src/http/guard.rs:33 Guard::new accepts an empty token and subtle ct_eq treats two empty slices as equal; refuse an empty token at construction and test it | code-reviewer | fixed in T50 |
| T10-code-3 | T10 | crates/monitor-server/src/http/guard.rs:50 browsers send no Origin on same-origin GET fetches, so guarded GET routes need AbsentOrExact or the architecture Guard definition must allow a missing Origin on GETs | code-reviewer | fixed in T24 |
| T10-sec-1 | T10 | docs/plan/security.md row 39 stays open until the /api routes exist; T13 added the DOM textContent test and row 51 can be set to mitigated | security-reviewer | fixed in T24 |
| T10-sec-2 | T10 | crates/monitor-server/src/http/bootstrap.rs if the launch code is burned by another process the owner sees a 403; print a restart hint or exit on a 403 after the code is burned | security-reviewer | fixed in T12 |
| T10-sec-3 | T10 | crates/monitor-server/src/http/headers.rs consider base-uri none and form-action none in the CSP; default-src does not cover them | security-reviewer | fixed in T50 |
| T10-sec-4 | T10 | crates/monitor-server/src/http/guard.rs matches_authority builds the port string on every call; store the two expected authority strings at construction | security-reviewer | fixed in T50 |
| T11-code-1 | T11 | crates/monitor-server/src/adapters/tail.rs:78 replay cut that lands exactly on a line start discards that complete first line; check the byte before the offset before setting align and add an exact-boundary test | code-reviewer | fixed in T58 |
| T11-code-2 | T11 | crates/monitor-server/src/app/state.rs:65 transcript ts_ms far in the future is not clamped (same gap as T8-sec-3); clamp in observed or close with a recorded reason | code-reviewer | fixed in T48 |
| T11-code-3 | T11 | crates/monitor-server/src/http/ws.rs:150 the close frame send has no timeout unlike send(); wrap it in SEND_TIMEOUT | code-reviewer | fixed in T50 |
| T11-code-4 | T11 | crates/monitor-server/src/http/ws.rs:120 deltas use activity and tick kinds missing from the WebSocket kind list in architecture.md; add them and note deltas are Snapshot::apply inputs | code-reviewer | planned in T44 |
| T11-sec-1 | T11 | crates/monitor-server/src/adapters/tail.rs:49 type check then open is a symlink or FIFO race; open with O_NOFOLLOW and O_NONBLOCK and check is_file on the handle | security-reviewer | fixed in T49 |
| T11-sec-2 | T11 | crates/monitor-server/src/http/ws.rs:150 close frame has no timeout; a client that stops reading can hold a socket slot | security-reviewer | fixed in T50 |
| T11-sec-3 | T11 | crates/monitor-server/src/http/ws.rs no keepalive or idle timeout; a half-open socket holds a slot until TCP gives up; add ping and close after missed pongs | security-reviewer | fixed in T50 |
| T11-sec-4 | T11 | crates/monitor-server/src/adapters/tail.rs:118 Follower::add has no cap; cap at MAX_FILES (worst-case line buffers 128 MiB) before T12 discovery | security-reviewer | fixed in T12 |
| T11-sec-5 | T11 | crates/monitor-server/src/http/ws.rs:106 refuse a subprotocol offer that lacks plain monitor so the token is never echoed | security-reviewer | fixed in T50 |
| T11-sec-6 | T11 | docs/plan/dependencies.md futures-util row says already in Cargo.lock but T11 added it; correct the row | security-reviewer | fixed in T67 |
| T12-code-1 | T12 | crates/monitor-server/src/adapters/session.rs:129 a newer session adds its files beside the old session files and none are removed, so sessions mix and Follower::add at MAX_FILES silently starves the newest; follow one session until restart, or log when add returns false, or handle in the switch task | code-reviewer | fixed in T58 |
| T12-code-2 | T12 | crates/monitor-server/src/adapters/session.rs:104 symlink_metadata then File::open is a check-then-open race, same in progress.rs and tail.rs; open with O_NOFOLLOW and check is_file on the handle (merges with T11-sec-1) | code-reviewer | fixed in T49 |
| T12-sec-1 | T12 | crates/monitor-server/src/adapters/opener.rs --open puts the launch code on the opener command line, widening the window it sits in a process list; note in architecture.md | security-reviewer | fixed in T50 |
| T12-sec-2 | T12 | crates/monitor-server/src/adapters/progress.rs symlink_metadata then open race in session.rs, progress.rs and tail.rs; same-user only, close with O_NOFOLLOW and fstat | security-reviewer | fixed in T49 |
| T12-sec-3 | T12 | crates/monitor-server/src/app/launch.rs the burned-code hint fires on any later launch request including a cross-site one, so its meaning can mislead; it prints once | security-reviewer | fixed in T50 |
| T12-sec-4 | T12 | crates/monitor-server/src/adapters/session.rs the slug is built from the canonical project path, so a symlinked start path finds no sessions; fails closed | security-reviewer | fixed in T58 |
| T12-sec-5 | T12 | crates/monitor-server/src/adapters/session.rs claude_home and claude_home/projects are not symlink-checked; owner configuration, noted for consistency with T5-sec-2 | security-reviewer | fixed in T49 |
| T13-sec-2 | T13 | docs/plan/security.md:5 says the token is held in sessionStorage but the client keeps it only in the page meta tag; on reload the launch code is burned so the Reload to reconnect message dead-ends; align the plan text or the message | security-reviewer | planned in T44 |
| T13-sec-3 | T13 | web/dist/monitor_client_bg.wasm checked-in build output is embedded in the binary and nothing in CI rebuilds and diffs it against source; add a CI rebuild-and-diff step | security-reviewer | fixed in T68 |
| T13-sec-4 | T13 | crates/monitor-client/src/net.rs MAX_FRAME_BYTES is checked after the browser has buffered the frame so it bounds parsing only; acceptable for a same-origin authenticated source | security-reviewer | fixed in T61 |
| T14-sec-1 | T14 | scripts/verify-s1.sh the replay PID stays in pids after wait so cleanup could signal a recycled PID; remove it after wait | security-reviewer | fixed in T52 |
| T14-sec-2 | T14 | scripts/verify-s1.sh the headless Chrome call has no timeout; a hung Chrome stalls the script | security-reviewer | fixed in T52 |
| T14-sec-3 | T14 | scripts/replay.sh empties transcript files under any CLAUDE_HOME passed in; add a guard or usage warning against a real ~/.claude | security-reviewer | fixed in T52 |
| T14-sec-4 | T14 | docs/plan/security.md the STRIDE test column could name the e2e tests that now prove no planted secret reaches the DOM | security-reviewer | planned in T44 |
| T14-sec-5 | T14 | docs/proof/s1-dom.txt shows an HTML entity because tags are stripped by regex rather than decoded; cosmetic | security-reviewer | fixed in T52 |
| T14-sec-6 | T14 | scripts/verify-s1.sh the retry loop stops as soon as the page contains asleep anywhere; per-agent checks follow so no security weight | security-reviewer | fixed in T52 |
| T14-sec-7 | T14 | scripts/verify-s1.sh killed servers are not waited on; the trap kills them again anyway | security-reviewer | fixed in T52 |
| T2-code-1 | T2 | crates/monitor-core/src/progress.rs:229 the safe-charset property uses any::<String>() so it rarely reaches the id check; build the row around an arbitrary id cell | code-reviewer | planned in T63 |
| T2-code-2 | T2 | crates/monitor-core/src/progress.rs:189 a test counts rows in the live docs/plan/progress.md and will fail on the first legitimate <slice>-fix<n> row; count rows as the shell does or use the fixture test | code-reviewer | planned in T63 |
| T2-code-3 | T2 | crates/monitor-core/src/progress.rs:24 trim_matches on pipes and Unicode whitespace splits rows differently from progress-check.sh for a row that starts with two pipes; strip one pipe each side | code-reviewer | fixed in T54 |
| T2-sec-1 | T2 | crates/monitor-core/src/progress.rs ids have no length cap and rows no count cap; truncate ids to 64 and cap rows near 512 | security-reviewer | fixed in T54 |
| T2-sec-2 | T2 | crates/monitor-core/src/progress.rs owner_accepted is set by any msg quote substring in an agent-writable file; label it as claimed in the UI | security-reviewer | fixed in T54 |
| T2-sec-3 | T2 | crates/monitor-server/src/adapters/progress.rs symlink_metadata then open race; open with O_NOFOLLOW and fstat | security-reviewer | fixed in T49 |
| T2-sec-4 | T2 | crates/monitor-core/src/progress.rs the slice skip is case and whitespace sensitive; cosmetic | security-reviewer | fixed in T54 |
| T15-code-1 | T15 | crates/monitor-server/tests/common/rig.rs:64 a failed wait on the server launch line leaks the server child; build the Rig guard before waiting | code-reviewer | fixed in T52 |
| T15-code-2 | T15 | crates/monitor-server/tests/common/browser.rs:247 console_errors misses errors that arrive after the last command; drain before returning | code-reviewer | fixed in T21 |
| T15-code-3 | T15 | crates/monitor-server/tests/common/browser.rs:64 a bad CHROME path prints skip and passes, and an instantly exiting Chrome waits 15 s with no cause; panic on a bad explicit path and check try_wait | code-reviewer | fixed in T52 |
| T15-code-4 | T15 | crates/monitor-server/tests/common/rig.rs:80 Rig lacks a project path accessor, a write_progress helper and a multi-agent setup that T17 and T21 need | code-reviewer | fixed in T21 |
| T15-code-5 | T15 | crates/monitor-server/tests/browser_smoke.rs:41 the comment says End but the test presses Home | code-reviewer | fixed in T52 |
| T15-code-6 | T15 | web/index.html the S1 page 404s on favicon.ico so Chrome logs a console error and the smoke test filters it; add a data icon link | code-reviewer | fixed in T61 |
| T15-sec-1 | T15 | crates/monitor-server/tests/common/rig.rs:64 server child is not killed if the launch line wait panics before Rig is built | security-reviewer | fixed in T52 |
| T15-sec-2 | T15 | crates/monitor-server/tests/common/rig.rs the reader thread drops the server stdout after the first line so a later server write could fail with EPIPE; keep draining | security-reviewer | fixed in T52 |
| T15-sec-3 | T15 | crates/monitor-server/tests/common/browser.rs add --disable-background-networking, --disable-component-update and --no-pings to keep Chrome offline | security-reviewer | fixed in T52 |
| T15-sec-4 | T15 | crates/monitor-server/tests/common/browser.rs Child::kill is SIGKILL on the main Chrome process only; add a process-group kill if helpers are orphaned in CI | security-reviewer | fixed in T52 |
| T16-code-1 | T16 | crates/monitor-core/src/lane.rs:172 the lane property uses any::<String>() so it rarely has real tasks; build the plan from structured rows and assert ids appear once | code-reviewer | planned in T63 |
| T16-code-2 | T16 | crates/monitor-core/src/plan.rs:235 the table-shaped fuzz rarely matches a header; prefix a fixed header and try an id column last | code-reviewer | planned in T63 |
| T16-code-3 | T16 | crates/monitor-core/src/lane.rs:138 real-file tests return silently if docs/plan moves; expect the file instead | code-reviewer | planned in T63 |
| T16-code-4 | T16 | crates/monitor-core/src/plan.rs:39 any earlier table row with a cell named id can be taken as the header so the real task table is skipped; accept a header only when it opens a table | code-reviewer | fixed in T54 |
| T16-sec-1 | T16 | crates/monitor-core/src/plan.rs:127 bidi and invisible format characters (Cf) pass through names; drop them (same as T9-sec-4) or isolate fields in the UI | security-reviewer | fixed in T55 |
| T16-sec-2 | T16 | crates/monitor-core/src/plan.rs the id charset keeps dots so a bare dot-dot id is valid; any consumer that builds paths from ids must reject it | security-reviewer | fixed in T54 |
| T16-sec-3 | T16 | crates/monitor-core/src/plan.rs parse_plan has no total input size cap; the plan.md reader adapter must cap bytes and refuse symlinks (T17) | security-reviewer | fixed in T17 |
| T16-sec-4 | T16 | crates/monitor-core/src/plan.rs the first table with an id column wins so an earlier table can shadow the task table; display only | security-reviewer | fixed in T54 |
| T17-code-1 | T17 | crates/monitor-server/src/adapters/watch.rs:45 symlink check then open can be raced; open with O_NOFOLLOW and check is_file on the handle | code-reviewer | fixed in T49 |
| T17-sec-1 | T17 | crates/monitor-server/src/adapters/watch.rs read_capped opens without O_NOFOLLOW or O_NONBLOCK so a swapped FIFO blocks the plan feed; add both flags | security-reviewer | fixed in T49 |
| T17-sec-2 | T17 | crates/monitor-server/src/app/plan.rs PlanFeed::step does blocking filesystem calls inside a tokio task; move changed and read into spawn_blocking, same for the progress reader | security-reviewer | fixed in T58 |
| T17-sec-3 | T17 | crates/monitor-server/src/adapters/watch.rs only the file itself is checked for links, a symlinked docs or docs/plan directory is followed; consistent with the trust model | security-reviewer | fixed in T49 |
| T18-code-1 | T18 | crates/monitor-core/src/diff.rs:250 never_panics uses a regex that excludes newlines so it only diffs single lines; generate multi-line input | code-reviewer | planned in T64 |
| T18-code-2 | T18 | crates/monitor-core/src/diff.rs:237 no property checks old_no and new_no sequences; add the invariant to round_trip | code-reviewer | planned in T64 |
| T18-code-3 | T18 | crates/monitor-core/src/diff.rs:228 hostile max-size test does not assert the LCS path ran; assert a Context row and the line count | code-reviewer | planned in T64 |
| T18-code-4 | T18 | crates/monitor-core/src/diff.rs:4 an empty old text renders a phantom removed empty line and a trailing newline a phantom context row; may be intended | code-reviewer | fixed in T51 |
| T18-sec-1 | T18 | crates/monitor-core/src/diff.rs whole_replace has no row cap beyond the input caps; bound the emitted rows | security-reviewer | fixed in T51 |
| T18-sec-2 | T18 | crates/monitor-core/src/diff.rs add a test that the caller redacts before diffing when it lands; planned for T20 review | security-reviewer | fixed in T20 |
| T18-sec-3 | T18 | crates/monitor-core/src/diff.rs Cursor counters should use saturating_add | security-reviewer | fixed in T51 |
| T19-code-1 | T19 | crates/monitor-core/src/palette.rs:15 CODE_BG is 111111 but the approved mockup panel is 162431 and the keyword colour differs; align with web/tokens.css | code-reviewer | fixed in T20 |
| T19-code-2 | T19 | crates/monitor-core/src/highlight.rs:35 a Rust lifetime pair on one line such as fn f<'a>(x: &'a str) is coloured as a string; accept only char literal forms | code-reviewer | fixed in T51 |
| T19-code-3 | T19 | crates/monitor-core/src/highlight.rs:44 a hash anywhere starts a comment so r#"x"# and this.#x miscolour the line; only at line start or after whitespace | code-reviewer | fixed in T51 |
| T19-sec-1 | T19 | crates/monitor-core/src/highlight.rs next_token and string_len are quadratic on lines with many unpaired single quotes; bounded by the 16 KiB field cap | security-reviewer | fixed in T51 |
| T19-sec-2 | T19 | crates/monitor-core/src/highlight.rs apply the highlighter after redact and truncation and set spans with textContent when wired in T20 | security-reviewer | fixed in T20 |
| T20-code-3 | T20 | crates/monitor-core/src/code_view.rs:138 when old is empty a blank added line can match the single empty old line and show as context; build all Added rows directly | code-reviewer | fixed in SH-fix1 |
| T20-code-4 | T20 | web/style.css:29 token colours and code background are copied from palette.rs with no test tying them; add a test reading the stylesheet | code-reviewer | planned in T65 |
| T20-code-5 | T20 | crates/monitor-client/src/code.rs:108 no test for the typing branch when only the chip changes; the mutant typing true passes | code-reviewer | planned in T65 |
| T20-sec-1 | T20 | crates/monitor-client/src/web.rs Dom set_attr should take a static str name so session data cannot reach an attribute name | security-reviewer | fixed in T61 |
| T20-sec-2 | T20 | crates/monitor-core/src/code_view.rs build reruns diff and highlighter on every render; cache per edit id | security-reviewer | fixed in T61 |
| T20-sec-3 | T20 | crates/monitor-client/src/code.rs:54 chip class built with format; keep the class a static str from monitor-core | security-reviewer | fixed in T61 |
| T21-code-1 | T21 | crates/monitor-server/tests/browser_s2.rs:129 contrast is measured against the panel background only, not the tinted added and removed line backgrounds | code-reviewer | planned in T38 |
| T21-code-2 | T21 | web/style.css:12 inactive tab label and chip are about 2.6:1 on the white page background, below AC-27; fix in T38 | code-reviewer | planned in T38 |
| T21-code-3 | T21 | crates/monitor-server/tests/browser_s2.rs:136 a 4 s activity window may expire before the chip is read on a slow runner; use 6 to 8 s | code-reviewer | planned in T65 |
| T22-code-1 | T22 | crates/monitor-core/src/gate/nonce.rs:46 issue overwrites the outstanding nonce so Superseded is never produced; drop the variant or record it and test the transition | code-reviewer | fixed in T25 |
| T22-code-2 | T22 | crates/monitor-core/src/gate/state.rs:190 and marker.rs:137 proptest generators rarely form a valid marker so the Approved and reformat branches are weakly covered; mix structured inputs | code-reviewer | planned in T64 |
| T22-sec-1 | T22 | crates/monitor-core/src/gate/nonce.rs:35 NonceBook derives Debug and would print the nonce id if logged; hand-write a redacting Debug before T25 | security-reviewer | fixed in T25 |
| T22-sec-2 | T22 | crates/monitor-core/src/gate/nonce.rs issue accepts any id string; the server must issue at least 128-bit OS-RNG ids and reject short ones | security-reviewer | fixed in T25 |
| T22-sec-3 | T22 | crates/monitor-core/src/gate/nonce.rs expiry trusts the caller's now; use a monotonic clock in T25 | security-reviewer | fixed in T25 |
| T23-code-1 | T23 | crates/monitor-server/src/adapters/plan_store.rs:108 file mode is masked by the umask so a 0664 doc is rewritten as 0644; set_permissions after open and test 0664 | code-reviewer | fixed in T57 |
| T23-code-2 | T23 | crates/monitor-server/src/adapters/plan_store.rs:83 open follows links and blocks if the file is swapped for a FIFO after the check; open with O_NOFOLLOW and O_NONBLOCK and check the handle | code-reviewer | fixed in T49 |
| T23-code-3 | T23 | crates/monitor-server/src/adapters/plan_store.rs:113 docs/plan swapped for a link between check_dir and rename can redirect the write; use openat or recheck before rename and document the window | code-reviewer | fixed in T57 |
| T23-code-4 | T23 | crates/monitor-server/src/adapters/plan_store.rs:251 the allow-list property restates the implementation and rarely generates a real name; use a literal oracle and mix the five names in | code-reviewer | planned in T64 |
| T23-sec-1 | T23 | crates/monitor-server/src/adapters/plan_store.rs read_file FIFO swap blocks under the store mutex and stalls all writes; same fix as T23-code-2 | security-reviewer | fixed in T49 |
| T23-sec-2 | T23 | crates/monitor-server/src/adapters/plan_store.rs path-based operations after check_dir leave a same-user directory swap window; directory-relative calls would close it | security-reviewer | open |
| T23-sec-3 | T23 | crates/monitor-server/src/adapters/plan_store.rs a crash between temp create and rename leaves a full-content temp file in docs/plan; sweep at startup | security-reviewer | fixed in T57 |
| T23-sec-4 | T23 | crates/monitor-server/src/adapters/plan_store.rs present and list read and hash up to 10 MiB to test existence; use lstat once routes poll them | security-reviewer | fixed in T57 |
| T24-code-1 | T24 | crates/monitor-server/src/app/docs.rs:327 two property tests rarely reach the success branch or an allowed name; derive base from old and pick names from a small set | code-reviewer | planned in T64 |
| T24-code-2 | T24 | crates/monitor-server/src/app/boot.rs:87 plan store is built once at start so docs created later 404 until restart and an Unsafe refusal is silent; create lazily and log the reason | code-reviewer | fixed in T59 |
| T24-sec-1 | T24 | docs/plan/security.md rows 49 and 53 name tests that differ from the code names get_returns_exact_bytes_unredacted and oversize_body_is_413_and_nothing_is_written | security-reviewer | planned in T44 |
| T24-sec-2 | T24 | crates/monitor-server/src/http/docs.rs Path extractor runs before the guard so a bad percent-encoding answers 400 before 403 | security-reviewer | fixed in T60 |
| T24-sec-3 | T24 | crates/monitor-server/src/http/docs.rs optionally refuse Sec-Fetch-Site cross-site on GET when Origin is absent as defence in depth | security-reviewer | fixed in T60 |
| T24-sec-4 | T24 | crates/monitor-server/src/http/docs.rs put_needs_a_json_content_type has dead h.clear test code | security-reviewer | planned in T64 |
| T46-code-2 | T46 | crates/monitor-core/src/gate/approval.rs:303 crash property asserts the store flag not step.marker_reached; assert on the model and add a pure next_action | code-reviewer | planned in T64 |
| T46-sec-1 | T46 | crates/monitor-core/src/gate/tick.rs find_approval ignores fenced code blocks so a fenced approval line or heading counts as live; track fence state and test | security-reviewer | fixed in T56 |
| T46-sec-2 | T46 | crates/monitor-core/src/gate/tick.rs a lookalike or zero-width suffixed line can render as a second identical looking approval box; show the one-byte diff location in the dialog | security-reviewer | fixed in T26 |
| T46-sec-3 | T46 | crates/monitor-core/src/gate/approval.rs Step variants are public so a caller can build MarkerWritten directly; check in the T25 review that only apply is used | security-reviewer | fixed in T25 |
| T46-sec-4 | T46 | docs/plan/security.md row 45 names crash_after_tick_never_approved but the code tests are never_approved_unless_the_marker_was_written and a_crash_after_the_plan_write_is_plan_changed; align names | security-reviewer | planned in T44 |
| T46-sec-5 | T46 | docs/plan/plan.md line 106 T46 row says Review and approve after a crash with no previous marker but D-8 option b gives Plan changed; correct the wording at the next plan re-approval | security-reviewer | planned in T44 |
| T46-sec-6 | T46 | crates/monitor-server approve handler must drive Step until is_terminal on every exit path so a failure never leaves the nonce live; use one function returning only terminal steps | security-reviewer | fixed in T25 |
| T46-sec-7 | T46 | crates/monitor-server approve handler must take the nonce out of its slot atomically at validation before any write so concurrent requests cannot both validate it | security-reviewer | fixed in T25 |
| T25-code-1 | T25 | crates/monitor-server/src/app/gate.rs:245 NonceConsumed is fed on every path even when a bad body or unknown nonce consumed nothing, so the step trace overstates; feed it only after redeem Ok or HashMismatch or fix the comments | code-reviewer | fixed in T60 |
| T25-code-2 | T25 | crates/monitor-server/src/app/gate.rs:1001 the approve property does not check marker line 2 against the hash of the disk plan on the AlreadyTicked path | code-reviewer | planned in T64 |
| T25-sec-1 | T25 | Cargo.lock before merge confirm jiff-core 0.1.8 is published by the jiff maintainer on crates.io and run cargo audit and cargo tree -e features -i jiff-core | security-reviewer | planned in T67 |
| T25-sec-2 | T25 | crates/monitor-server/src/adapters/clock.rs Instant stops while a Mac sleeps so a nonce can outlive ten wall minutes; also check a boot-time clock if strict expiry matters | security-reviewer | fixed in T60 |
| T25-sec-3 | T25 | crates/monitor-server/src/http/gate.rs POST /api/gate/dialog does not check Sec-Fetch-Site; add the same check as approve for consistency | security-reviewer | fixed in T60 |
| T26-code-1 | T26 | docs/plan/architecture.md:50 wire kind list lacks gate_state and the gate feed 1 s poll through gate_from_disk; update the doc and record the extra T26 files | code-reviewer | planned in T44 |
| T26-code-2 | T26 | crates/monitor-core/src/gate/marker.rs:6 derived Deserialize on ApprovalDate bypasses ApprovalDate::new validation; use try_from and test an out-of-range date | code-reviewer | fixed in T56 |
| T26-code-3 | T26 | crates/monitor-client/src/gate.rs:155 after a successful approval focus returns to the gate button which is then replaced so focus falls to body; focus the status text or defer to T37 | code-reviewer | planned in T37 |
| T26-sec-1 | T26 | crates/monitor-server/src/app/boot.rs the gate feed closure captures the whole PlanStore including write methods; pass a narrower read-only trait | security-reviewer | fixed in T60 |
| T26-sec-2 | T26 | crates/monitor-client/src/gate.rs a late approval reply from a closed dialog is applied to a newly opened one; tag requests with a dialog generation | security-reviewer | fixed in T62 |
| T26-sec-3 | T26 | docs/plan/security.md row 44 names no_approval_on_open_cancel_esc but the tests are opening_the_dialog_sends_no_approval_and_puts_focus_on_cancel and cancel_and_esc_send_nothing_and_return_focus_to_the_gate_button; align | security-reviewer | planned in T44 |
| T27-code-1 | T27 | crates/monitor-core/src/editor.rs:246 a pending background Refresh survives edit and save so a late read can replace the saved text with the old text; clear pending Refresh on Save and test it | code-reviewer | fixed in T62 |
| T27-code-2 | T27 | crates/monitor-core/src/editor.rs:315 in Conflict a failed Reload notice is hidden by the conflict text; show both and test it | code-reviewer | fixed in T62 |
| T27-code-3 | T27 | crates/monitor-client/src/editor.rs:154 feat commits precede their test commits so two commits do not build under test; commit tests with the code next time | code-reviewer | dropped by owner, msg: "approve all" |
| T27-sec-1 | T27 | crates/monitor-client/src/editor.rs a textarea turns CRLF into LF so saving an edited CRLF doc rewrites every line ending against the exact-bytes rule; keep a read-only notice or restore endings and test a CRLF round trip | security-reviewer | fixed in T62 |
| T27-sec-2 | T27 | crates/monitor-client/src/editor.rs the docs list click handler reads data-doc only from the event target so padding clicks are ignored; use closest | security-reviewer | fixed in T62 |
| T28-code-2 | T28 | crates/monitor-server/tests/browser_s3.rs:372 the post-refusal gate check runs before the push so it passes on stale text; wait for Plan changed first and drop the vacuous check at 379 | code-reviewer | planned in T65 |
| T28-code-3 | T28 | crates/monitor-server/tests/browser_s3.rs:399 the old-marker case passes immediately because the page already shows Plan changed; move the gate to another state first | code-reviewer | planned in T65 |
| T28-code-4 | T28 | crates/monitor-server/tests/browser_s3.rs:253 resource-timing counts may miss an in-flight request; settle before counting | code-reviewer | planned in T65 |
| T28-sec-1 | T28 | crates/monitor-server/src/app/gate_feed.rs gate_from_disk maps a read error on APPROVED to Hidden so snapshot and push disagree; show a distinct error state | security-reviewer | fixed in T56 |
| T28-sec-2 | T28 | crates/monitor-server/src/app/boot.rs a plan directory created after boot never gets a gate or editor until restart; re-check on a watcher event | security-reviewer | fixed in T59 |
| T28-sec-3 | T28 | crates/monitor-server/tests/common/rig.rs ARMATURE_PROOF_DIR lets a run write screenshots anywhere; keep documented as owner-set only | security-reviewer | fixed in T52 |
| T28-sec-4 | T28 | crates/monitor-server/tests/browser_s3.rs the git hash-object cross-check panics when git is missing; skip with a message | security-reviewer | fixed in T52 |
| T29-code-1 | T29 | docs/dev/webgpu-proof.md:82 ten more crates in Cargo.lock overstates growth since bitflags indexmap and log are already locked; recount when T32 lands | code-reviewer | planned in T32 |
| T29-code-2 | T29 | docs/dev/webgpu-proof.md:53 the 12 to 40 percent growth range understates the top end which is about 46 percent; correct the figure | code-reviewer | open |
| T29-sec-1 | T29 | T32 and T33 keep the CSP unchanged with no unsafe-eval and never put agent or transcript text into WGSL; only numbers cross to shaders | security-reviewer | fixed in T33 |
| T29-sec-2 | T29 | T35 harness takes extra Chrome launch flags from a fixed allow-list in test code not from environment input and enable-unsafe-webgpu stays out of user-facing docs | security-reviewer | fixed in T35 |
| T29-sec-3 | T29 | the client must not send or log requestAdapter info vendor and arch | security-reviewer | fixed in T32 |
| T29-sec-4 | T29 | if T32 adopts wasm-opt or binaryen it needs the dependency check and an SBOM entry | security-reviewer | fixed in T32 |
| T30-code-1 | T30 | crates/monitor-core/src/persona.rs:182 the totality proptest cannot fail on unknown names getting the generic persona; assert against a reference key | code-reviewer | open |
| T30-code-2 | T30 | crates/monitor-core/src/persona.rs:188 the separator and case proptest is a 7-value loop that never tries underscores or mixed case; generate variations | code-reviewer | open |
| T30-sec-1 | T30 | crates/monitor-core/src/persona.rs the doc comment says hyphens are treated alike but they pass through unchanged and non-ASCII lookalikes fall back to generic; align the comment | security-reviewer | open |
| T31-code-1 | T31 | crates/monitor-core/src/scene.rs:238 the property only checks a working crab sits above the shelf not inside the stage; assert the stage bound | code-reviewer | open |
| T31-sec-1 | T31 | crates/monitor-core/src/scene.rs the totality property checks only left bottom and size; also assert right top and beam endpoints are finite | security-reviewer | open |
| T31-sec-2 | T31 | the code that builds the agent list for scene layout should cap the agent count at ingest so a runaway transcript cannot drive a large per-frame allocation | security-reviewer | fixed in T32 |
| T32-code-1 | T32 | crates/monitor-client/src/gpu/mod.rs:48 no test covers the roster state to AgentState mapping in crab_specs; add an example test over working reviewing asleep done | code-reviewer | fixed in T33 |
| T32-code-2 | T32 | docs/dev/webgpu-proof.md:82 still says ten more crates; correct to 35 lock entries and 14 compiled for wasm32 and fix the growth range from T29-code-2 | code-reviewer | open |
| T32-code-3 | T32 | crates/monitor-client/src/gpu/device.rs:50 no uncaptured-error or device-lost handler after request_device so a later validation error may panic the wasm module; add handlers that drop errors silently and stop drawing | code-reviewer | open |
| T32-sec-1 | T32 | crates/monitor-client/Cargo.toml wgpu uses a caret version while sibling wasm crates use exact pins; pin =30.0.2 | security-reviewer | fixed in T67 |
| T32-sec-2 | T32 | cargo audit was not run by the reviewer so the no new advisory claim is unverified until CI runs it in T44 | security-reviewer | fixed in T67 |
| T33-code-1 | T33 | crates/monitor-client/src/gpu/device.rs:282 a failed request_animation_frame leaves looping true so animation never restarts; reset the flag on failure | code-reviewer | open |
| T33-code-2 | T33 | crates/monitor-client/src/gpu/anim.rs:353 performance.now is cast to f32 before the modulo so the dash flow steps on a long-running tab; reduce in f64 first | code-reviewer | open |
| T33-code-3 | T33 | crates/monitor-client/src/gpu/anim.rs:328 animation clocks are keyed by scene index so eviction or reorder lets a crab inherit a neighbour's wake time; key by a stable id | code-reviewer | open |
| T33-code-4 | T33 | crates/monitor-client/src/gpu/mod.rs:44 the writing rule and its 5 s window live in the client crate and differ from the 30 s active window; move to monitor-core | code-reviewer | open |
| T33-sec-1 | T33 | crates/monitor-client/src/gpu/device.rs request_frame ignores a request_animation_frame error so the loop can stall and leak its closure; clear looping and take the slot on failure | security-reviewer | open |
| T33-sec-2 | T33 | crates/monitor-client/src/gpu/anim.rs writing state follows the snapshot clock so a stalled feed leaves the beam flowing and the loop rendering at full rate; stop animating when ticks stop | security-reviewer | open |
| T33-sec-3 | T33 | crates/monitor-client/proptest-regressions/gpu/beam.txt keep the extreme viewport regression seed committed | security-reviewer | open |
| T45-code-1 | T45 | crates/monitor-client/src/gpu/accessory.rs:17 id hard-codes 6.0 and 7.0 instead of delegating to accessory_extra::spec so two sources of truth for accessory ids | code-reviewer | open |
| T45-code-2 | T45 | crates/monitor-client/src/gpu/device.rs:73 no committed test validates the concatenated WGSL with naga; add a native test or cover in T35 and record naga as a dev-dependency | code-reviewer | fixed in T35 |
| T34-code-1 | T34 | crates/monitor-core/src/announce.rs:53 announcements carry the agent name and state but never the redacted file path AC-28 gives as an example; confirm with the owner or add the redacted file to the Working line | code-reviewer | fixed in S4-fix4 |
| T34-code-2 | T34 | crates/monitor-server/tests/browser_s2.rs:316 the same-state check waits a fixed 2 s and can pass without proving anything; wait on a visible update marker instead | code-reviewer | open |
| T34-sec-1 | T34 | crates/monitor-core/src/announce.rs two agents whose names share the first 64 characters collapse to one entry so one change is not announced; accessibility only | security-reviewer | open |
| T34-sec-2 | T34 | crates/monitor-client/src/roster.rs rapid snapshot bursts can make a screen reader read several 4-line batches in a row; coalesce across updates | security-reviewer | open |
| T35-sec-1 | T35 | crates/monitor-core/src/ingest/extract.rs tool_name forwards any charset-valid name up to 64 chars that the redactor passes; accept only known tool names plus mcp__*__* to close a residual unrecognised-secret path | security-reviewer | open |
| T35-code-4 | T35 | crates/monitor-core/src/event.rs wire_kind_of_every_variant omits Event::Tool so the server-side serde round-trip for the tool kind has no test | code-reviewer | fixed in T53 |
| T35-code-5 | T35 | docs/plan/architecture.md not updated for the tool wire kind and AgentActivity.last_tool; needs owner confirmation to edit | code-reviewer | open |
| S4-fix1-code-1 | S4-fix1 | crates/monitor-core/src/progress.rs:40 parser drops rows in the reviewing state so a task vanishes from the lane during review | code-reviewer | fixed in S4-fix2 |
| S4-fix1-code-2 | S4-fix1 | crates/monitor-server/tests/common/scene.rs:215 shelf area threshold is in canvas pixels while the probe counts screenshot pixels; compare in sampled units | code-reviewer | fixed in T52 |
| S4-fix1-sec-1 | S4-fix1 | web/dist/monitor_client_bg.wasm integrity rests on the developer rebuild; keep a rebuild-and-diff check in CI or the T44 release step | security-reviewer | open |
| S4-fix3-code-1 | S4-fix3 | crates/monitor-server/tests/browser_s4.rs:342 the typing watcher selects rows by the typing class so a different valid reduced-motion fix would time out; select added rows instead | code-reviewer | open |
| S4-fix4-sec-1 | S4-fix4 | crates/monitor-core/src/ingest/extract.rs:343 edit bodies reach redact() with zero-width characters in place so a deliberately split secret can show whole in the code panel; drop them but keep newline, tab and CR | security-reviewer | fixed in S4-fix5 |
| S4-fix4-sec-2 | S4-fix4 | crates/monitor-core/src/ingest/extract.rs edit bodies skip the control-character drop that the module contract states | security-reviewer | fixed in S4-fix5 |
| S4-fix4-sec-3 | S4-fix4 | docs/plan/security.md names a test planted_secret_never_in_dom that does not exist; update the evidence name | security-reviewer | open |
| S4-fix4-sec-4 | S4-fix4 | crates/monitor-core/src/ingest/extract.rs names differing only by invisible characters merge into one roster row | security-reviewer | open |
| S4-fix4-sec-5 | S4-fix4 | web/dist/monitor_client_bg.wasm link to source unchecked; confirm with a rebuild in CI | security-reviewer | open |
| S4-fix5-flaky-1 | S4-fix5 | crates/monitor-server/tests/browser_s3.rs::a_concurrent_write_keeps_the_owners_text_disables_save_and_reload_recovers failed 1 of 12 full runs, passed 5 of 5 alone and 11 of 11 later full runs | developer | open |
| S4-fix5-code-1 | S4-fix5 | crates/monitor-core/src/redact/visible.rs:388 the speed test bound is loose and rescans at every removal point can stall ingest about a second per crafted field | code-reviewer | open |
| S4-fix5-sec-1 | S4-fix5 | crates/monitor-core/src/redact/visible.rs removal-point rescan is quadratic and could be made linear | security-reviewer | open |
| S4-fix5-sec-2 | S4-fix5 | crates/monitor-core/src/ingest/extract.rs:158 a raw path over 20 KiB skips the path deny check on its visible form | security-reviewer | fixed in T53 |
| S4-fix5-sec-3 | S4-fix5 | crates/monitor-core/src/redact/mod.rs some format characters such as U+0600 to U+0605 and U+13430 to U+1343F are not treated as invisible | security-reviewer | fixed in T47 |
| S4-fix5-sec-4 | S4-fix5 | web/dist/monitor_client_bg.wasm rebuilt binary still not checked against source (same as S4-fix4-sec-5) | security-reviewer | open |
| S4-fix6-code-1 | S4-fix6 | crates/monitor-client/src/roster.rs:48 a row with a record and no tool ignores the tool held on its activity entry | code-reviewer | open |
| S4-fix6-sec-1 | S4-fix6 | web/dist/monitor_client_bg.wasm binary not checked against source (same as S4-fix4-sec-5) | security-reviewer | open |
| S4-fix6-sec-2 | S4-fix6 | docs/proof/s4-verify.txt prose mentions the open flaky row, no security effect | security-reviewer | open |
| T66-sec-2 | T66 | web/dist/monitor_client_bg.wasm embeds an absolute Cargo home path with a user name; remap in scripts/build.sh and recommit, history keeps the old copies | security-reviewer | fixed in T68 |
| T66-sec-3 | T66 | .github/workflows/ci.yml runs-on ubuntu-latest floats; pin the runner image if CI rebuilds become the source of truth for web/dist | security-reviewer | fixed in T67 |
| T67-code-1 | T67 | crates/monitor-core/tests/supply_chain.rs:4 is outside the T67 file list and puts repository guards in the domain crate tests | code-reviewer | open |
| T67-code-2 | T67 | docs/plan/dependencies.md:28 cargo tree -e features -i jiff-core output not recorded, the remaining part of T25-sec-1 | code-reviewer | open |
| T67-sec-2 | T67 | .github/workflows/ci.yml rust-toolchain pin is a commit on a rewritten stable branch with no tag, so it could be removed upstream and break CI | security-reviewer | open |
| T67-sec-3 | T67 | .github/workflows/ci.yml ubuntu-26.04 is a label not a fixed image, so web/dist builds are not guaranteed bit for bit | security-reviewer | open |
| T67-sec-4 | T67 | crates/monitor-core/tests/supply_chain.rs is not in the T67 file list in plan.md, scope note | security-reviewer | open |
| T67-sec-5 | T67 | crates/monitor-core/tests/supply_chain.rs guards are text checks, so a step with continue-on-error would pass them | security-reviewer | open |
| T67-sec-6 | T67 | docs/plan/deferred.md still showed T32-sec-1 and T66-sec-3 open at review time | security-reviewer | open |
| T47-sec-2 | T47 | crates/monitor-core/src/redact/visible.rs re-scan after removed characters is quadratic and T47 added end-of-line readers; add a bound or a worst-case timing test | security-reviewer | open |
| T47-sec-4 | T47 | crates/monitor-core/src/redact/scan.rs a chained binding leaves the later part visible and Known limits does not name it | security-reviewer | open |
| T47-sec-5 | T47 | crates/monitor-core/src/redact/mod.rs Known limits leaks remain: Authorization with a type or compound operator, minus-equals and shift-equals, backtick value after a secret key | security-reviewer | open |
| T53-sec-2 | T53 | crates/monitor-core/src/redact/mod.rs Redacted from an owned String copies instead of reusing the buffer; reviewer says fine as is | security-reviewer | open |
| T53-sec-3 | T53 | crates/monitor-core/src/ingest/hook.rs (T43) must apply path_denied before accepting an edit body, because deserialising an Edit redacts but sees no path | security-reviewer | open |
| T53-sec-4 | T53 | crates/monitor-core/src/redact child modules can see the private Redacted field; move Redacted to its own leaf module | security-reviewer | open |
| T48-code-1 | T48 | crates/monitor-core/src/ingest/hook.rs (T43): Edit.source defaults to Transcript at event.rs:60, so remove the default or never deserialise source from a hook body | code-reviewer | open |
| T48-sec-1 | T48 | crates/monitor-core/src/ingest/hook.rs (T43): over 50 hook edits could push transcript edits out of the window; cap per source and add a property test | security-reviewer | open |
| T48-sec-2 | T48 | crates/monitor-core/src/ingest/hook.rs (T43): set EditSource::Hook server side and test that a body claiming Transcript is refused or overwritten | security-reviewer | open |
| T48-sec-3 | T48 | crates/monitor-core/src/activity.rs a name flood can keep a returning agent out; let an evicted name come back without using a slot | security-reviewer | open |
| T48-sec-4 | T48 | crates/monitor-core/src/lane.rs and gate/marker.rs nested types still accept unknown fields | security-reviewer | fixed in T56 |
| T48-sec-5 | T48 | crates/monitor-core/src/event.rs same-name spawn rule is unused in production until something produces agent events | security-reviewer | open |
| T48-sec-6 | T48 | crates/monitor-core/src/event.rs new source field changes the wire format; safe only because client and server ship together | security-reviewer | open |
| T54-sec-1 | T54 | crates/monitor-server/src/adapters/progress.rs has no byte-size limit, so parse_progress cost grows with a progress.md that has under 512 good rows | security-reviewer | open |
| T54-sec-2 | T54 | crates/monitor-core/src/progress.rs owner accepted match is case-sensitive as the hook is, and any agent can write it; the claimed label is the control | security-reviewer | open |
| T54-sec-3 | T54 | crates/monitor-core/src/lane.rs state value stays the plain lane state, so nothing weights a claimed acceptance; reviewer says fine as is | security-reviewer | open |
| T55-code-1 | T55 | crates/monitor-core/src/ingest/extract.rs:167 cleaned returns the last cut unchecked if it has not settled after four passes; return None instead | code-reviewer | open |
| T55-sec-1 | T55 | crates/monitor-core/src/ingest/extract.rs cleaned should fail closed when passes run out, same point as T55-code-1 | security-reviewer | open |
| T55-sec-2 | T55 | crates/monitor-client could isolate name and path fields so strong right-to-left letters cannot reorder the line | security-reviewer | open |
| T55-sec-3 | T55 | rescan cost, tool name list and merging of names that differ by invisible characters still need scheduling | security-reviewer | open |
| T56-code-2 | T56 | crates/monitor-core/src/gate/tick.rs:126 a tab-indented heading or underline inside a list item does not make the section doubtful | code-reviewer | open |
| T56-code-3 | T56 | crates/monitor-client/src/gate.rs owner asked: a refusal caused by a fence, heading or lone CR should say why instead of saying there is no approval line (T62 reworded the message to name all three causes; distinct reasons still need server and core reason codes) | developer | open |
| T56-sec-2 | T56 | crates/monitor-core/src/gate/tick.rs an approval line inside an HTML comment or block still counts as live | security-reviewer | open |
| T56-sec-3 | T56 | web/dist does not know the Unreadable gate state, so the shipped page keeps the last gate until the rebuild after T62 | security-reviewer | open |
| T56-sec-4 | T56 | crates/monitor-server/src/app/gate.rs approve does not read the marker again before writing it | security-reviewer | fixed in T60 |
| T56-sec-5 | T56 | crates/monitor-core/src/gate/tick.rs headings inside list items or blockquotes are not treated as doubtful | security-reviewer | open |
| T56-sec-6 | T56 | crates/monitor-core/src/gate/tick.rs an indented underline after the approval line turns it into a heading but it is still ticked | security-reviewer | open |
| T49-code-1 | T49 | crates/monitor-server/src/adapters/plan_store.rs:173 compare_and_write takes the file mode by path after reading through the handle | code-reviewer | fixed in T57 |
| T49-sec-1 | T49 | crates/monitor-server/src/adapters/fs_open.rs would open a device node at a watched path, which needs root to plant | security-reviewer | open |
| T49-sec-2 | T49 | crates/monitor-server/src/adapters/fs_open.rs a non-blocking open of a pipe can release a blocked same-user writer | security-reviewer | open |
| T49-sec-3 | T49 | crates/monitor-server/src/adapters directory swap after its check could be closed with held directory handles | security-reviewer | open |
| T49-sec-4 | T49 | crates/monitor-server/src/adapters/fs_open.rs read_capped accepts hard-linked files unlike the plan store | security-reviewer | open |
| SH-fix1-sec-1 | SH-fix1 | crates/monitor-core/src/code_view.rs one_sided relies on the body cap alone to bound its line count | security-reviewer | fixed in T51 |
| T57-code-1 | T57 | crates/monitor-server/src/adapters/plan_store.rs:688 swap test comment claims the checked directory is unchanged but a temp file stays until the next start | code-reviewer | open |
| T57-sec-1 | T57 | crates/monitor-server/src/adapters/plan_store.rs write_marker reads the existing marker mode by path | security-reviewer | open |
| T57-sec-2 | T57 | crates/monitor-server/src/adapters/plan_store.rs a failed directory sync after rename returns an error with no audit line though the file changed | security-reviewer | open |
| T57-sec-3 | T57 | crates/monitor-server/src/adapters/plan_store.rs startup sweep could spare the temp file of a running second monitor | security-reviewer | open |
| T58-code-1 | T58 | crates/monitor-server/src/adapters/session.rs:563 the lookup property uses random paths that almost never find a session so its stays-in-slug check rarely runs | code-reviewer | open |
| T58-sec-1 | T58 | docs/plan/security.md rows 48 and 53 name tests that do not exist | security-reviewer | open |
| T58-sec-2 | T58 | crates/monitor-server/src/adapters/session.rs the link path slug folder could later hold another project's sessions if the link is repointed | security-reviewer | open |
| T58-sec-3 | T58 | crates/monitor-server/src/adapters/session.rs a deleted followed session shows nothing new until restart | security-reviewer | open |
| T59-sec-1 | T59 | docs/plan/security.md the hook-to-gate STRIDE row names test hook_cannot_reach_gate which does not exist under crates/; add the test or rename the reference | security-reviewer | open |
| T59-sec-2 | T59 | crates/monitor-server/src/app/docs.rs while the plan directory is missing every gate poll runs canonicalize and stat holding the store lock; negligible cost | security-reviewer | open |
| T59-sec-3 | T59 | crates/monitor-server/src/app/docs.rs an opened store is kept for the run; a later link swap relies on the per-operation checks in the plan store | security-reviewer | open |
| T50-sec-1 | T50 | docs/plan/security.md the process-list row should point to the --open note and the rendering row should list base-uri and form-action | security-reviewer | open |
| T50-sec-2 | T50 | docs/plan/architecture.md whether another OS user can read process arguments on this macOS version was not checked; it sets the width of the --open window | security-reviewer | open |
| SH-fix2-code-1 | SH-fix2 | crates/monitor-server/src/adapters/fs_open.rs:315 the swap count assertion in the new test cannot fail because the racing loop already guarantees it | code-reviewer | open |
| SH-fix2-code-2 | SH-fix2 | crates/monitor-server/src/adapters/fs_open.rs:310 the 100 ms sleep appears to do nothing and its comment at line 300 describes an ordering it does not force | code-reviewer | open |
| SH-fix2-sec-1 | SH-fix2 | crates/monitor-server/src/adapters/fs_open.rs the new test sleeps 3 s twice, leaving less headroom under its 20 s limit on a slow runner | security-reviewer | open |
| T60-code-1 | T60 | crates/monitor-server/src/app/gate.rs:345 the marker is re-read after plan.md is ticked, so an unreadable marker leaves the plan ticked with no marker; read it before any write too | code-reviewer | open |
| T60-sec-1 | T60 | crates/monitor-server/src/app/gate.rs checking the marker before the tick would avoid the half-done state | security-reviewer | open |
| T60-sec-2 | T60 | docs/plan/security.md some STRIDE evidence test names do not match the code, including no_approval_on_open_cancel_esc and oversize_body_413 | security-reviewer | open |
| T60-sec-3 | T60 | crates/monitor-server/src/http/docs.rs an Origin-less docs read with no Sec-Fetch-Site header is still accepted; the token is the control there by design | security-reviewer | open |
| T51-code-1 | T51 | crates/monitor-core/src/diff.rs:341 with one side empty the rows cannot show a trailing-newline difference, so diff of empty to a and to a with newline give the same rows; document the limit or change the rule | code-reviewer | open |
| T51-sec-1 | T51 | crates/monitor-core/src/editor.rs view hides the cut-diff warning while a failed-save notice shows; show both | security-reviewer | fixed in T62 |
| T61-sec-1 | T61 | crates/monitor-core/src/code_view.rs RowCache guards stale rows with a fixed-key 64-bit hash; comparing old and new text for equality would remove a crafted-collision display error | security-reviewer | open |
| T61-sec-2 | T61 | crates/monitor-server/src/http/static_files.rs asset responses carry no Cache-Control header; they hold no secrets | security-reviewer | open |
| T62-sec-1 | T62 | docs/plan/security.md the approve row names test no_approval_on_open_cancel_esc which does not exist; the client gate tests cover the behaviour | security-reviewer | open |
| T62-sec-2 | T62 | web/dist/monitor_client_bg.wasm cannot be checked against the reviewed Rust from source; a reproducible-build check in CI would close it | security-reviewer | open |
| T62-sec-3 | T62 | crates/monitor-core/src/editor.rs a lone CR reaching Edit for an all-CRLF file without passing the textarea would be saved as a bare CR; owner file only | security-reviewer | open |
| T68-code-1 | T68 | crates/monitor-core/tests/dist_integrity.rs:9 tests of repo tooling and the embedded client sit in the domain crate; move them to monitor-server tests where web/dist is embedded | code-reviewer | open |
| T68-sec-2 | T68 | scripts/build.sh the Cargo home remap goes into RUSTFLAGS which splits on spaces, so a home path with a space would fail the build loudly | security-reviewer | open |
| T68-sec-3 | T68 | crates/monitor-core/tests/dist_integrity.rs two guards only search the script and workflow text, the same limit as T67-sec-5 | security-reviewer | open |
| T52-sec-3 | T52 | scripts/verify-s1.sh with_timeout kills only Chrome's main process, not its helpers; start it in its own process group and kill the group on timeout | security-reviewer | open |
| T52-sec-4 | T52 | docs/plan/security.md the Status column still reads open on rows whose evidence now exists | security-reviewer | open |
| T52-sec-5 | T52 | scripts/replay.sh the guard refuses an exact real home but still accepts an ancestor of it or a path inside it such as the projects folder | security-reviewer | open |
