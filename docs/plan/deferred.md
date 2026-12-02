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
| T1-sec-2 | T1 | crates/monitor-core/src/event.rs Edit.old and Edit.new are plain String, so capped and redacted before serialisation rests on caller discipline; consider a Redacted newtype built only by the redactor | security-reviewer | open |
| T1-sec-3 | T1 | crates/monitor-core/src/event.rs derive(Debug) on Edit prints file content; consider a manual Debug that omits old and new | security-reviewer | open |
| T1-sec-4 | T1 | crates/monitor-core/src/event.rs de-dup by Edit.id lets a forged hook edit reusing a real tool-use id hide the genuine edit from the panel; depends on how the hook task assigns ids | security-reviewer | open |
| T1-sec-5 | T1 | crates/monitor-core/src/event.rs TaskRow.turn is u8 and accepts any value; the progress parser must reject turns above 4 | security-reviewer | open |
| T1-sec-6 | T1 | Cargo.lock proptest dev-dependency pulls borsh, proc-macro-crate and toml_edit via bit-vec; check whether default features can be trimmed | security-reviewer | open |
| T1-sec-7 | T1 | crates/monitor-core/src/event.rs Event payload structs accept unknown fields; consider deny_unknown_fields on payload structs at the ingest boundary once the wire contract is decided | security-reviewer | open |
| T1-sec-8 | T1 | crates/monitor-core/src/event.rs lowercase wire kinds are now an external contract; the ingest and client tasks should pin them with a per-variant test | security-reviewer | open |
| T3-code-5 | T3 | crates/monitor-server/src/redact.rs:257 redaction not idempotent when NBSP or U+3000 follows an assignment separator and straddles the 16 KiB cap; second pass redacts the truncation suffix; no exposure, settles after two passes; fix by not starting a value on the suffix at end of text | code-reviewer | open |
| T4-code-1 | T4 | .github/workflows/ci.yml:26 template comment about a wasm32 clippy line remains; add a monitor-core wasm32 build line and extend to monitor-client in T13 | code-reviewer | planned in T13 |
| T4-sec-2 | T4 | .github/workflows/ci.yml action SHA pins and dependencies.md versions not independently verified against upstream tags (impostor-commit check); dependencies.md records short SHAs only | security-reviewer | open |
| T4-sec-3 | T4 | .github/workflows/ci.yml push trigger has no branch filter so PR branches run CI twice; cost only, consider a concurrency group | security-reviewer | open |
| T4-sec-4 | T4 | .github/workflows/ci.yml cargo audit has no --deny warnings so unmaintained or yanked crates do not fail the build | security-reviewer | open |
| T4-sec-5 | T4 | .github/workflows/ci.yml cargo audit fetches the advisory database at run time and it is not pinned; expected for the tool | security-reviewer | open |
| T5-code-1 | T5 | docs/dev/transcript-shape.md:135 activity rule attributes by file and has a read-time clock fallback; attribute by line agentId and drop the fallback so replay never wakes an agent | code-reviewer | fixed in T9 |
| T5-code-2 | T5 | docs/dev/transcript-shape.md:170 several transcript files need one line buffer and offset per file, or a file id on Chunk; the TranscriptSource port in architecture.md has one offset; replay cap per file | code-reviewer | planned in T11 |
| T5-code-3 | T5 | crates/monitor-server/tests/fixtures/session.jsonl:12 toolUseResult.newString differs from the Edit input new_string on line 11; make them match | code-reviewer | open |
| T5-sec-1 | T5 | docs/dev/transcript-shape.md treat agentId as untrusted and validate it before use as a map key; never build a file path from it | security-reviewer | fixed in T9 |
| T5-sec-2 | T5 | docs/dev/transcript-shape.md extend the no-symlink regular-file-only rule to the session directory, subagents directory and each agent file and meta file | security-reviewer | planned in T12 |
| T5-sec-3 | T5 | docs/dev/transcript-shape.md cap and redact meta agentType and description before display, reduce agentType to a role-name charset, never forward the Agent prompt | security-reviewer | planned in T12 |
| T5-sec-4 | T5 | docs/dev/transcript-shape.md choose the T9 line-cap value explicitly; too large weakens the DoS limit, too small drops edits | security-reviewer | fixed in T9 |
| T6-code-9 | T6 | crates/monitor-core/src/redact/scan.rs:317 first-word-only redaction leaks spaced passphrases and typed bindings such as a const API_KEY with an explicit type; add to Known limits in mod.rs or fix | code-reviewer | open |
| T6-sec-8 | T6 | crates/monitor-core/src/redact/scan.rs skip_tags comment is false: repeated tag words re-enter assignment, quadratic in the 20 KiB bound but first pass only; fix the comment or stop matching inside a tag word | security-reviewer | open |
| T6-sec-9 | T6 | crates/monitor-core/src/redact/scan.rs bare_run is 0 after a non-breaking or ideographic space following the separator, so the whole value stays visible; skip Unicode whitespace after the separator | security-reviewer | fixed in T7 |
| T7-code-1 | T7 | crates/monitor-core/src/redact/tokens.rs:263 property test shape index range is hard-coded to the fixture count; pick from the list or assert the length | code-reviewer | open |
| T7-code-2 | T7 | crates/monitor-core/src/redact/tokens.rs:183 tests and code landed in one commit so history cannot show red first; commit failing tests separately in later tasks | code-reviewer | open |
| T7-sec-4 | T7 | crates/monitor-core/src/redact/mod.rs a token cut at the bound_input window edge can leave up to 9 characters of a Stripe or Slack body; apply the cut-window fail-closed rule | security-reviewer | open |
| T7-sec-5 | T7 | crates/monitor-core/src/redact/tokens.rs Slack workflow and trigger webhook URLs under hooks.slack.com are bearer URLs and are not covered | security-reviewer | open |
| T7-sec-6 | T7 | crates/monitor-core/src/redact/scan.rs skip_tags skips only space and tab after a tag, so a Unicode space after a YAML tag leaves the value visible; use is_inline_space | security-reviewer | open |
| T7-sec-7 | T7 | crates/monitor-core/src/redact/scan.rs bearer skips only space and tab; comma-separated Authorization setters and curl -u user:pass are not covered | security-reviewer | open |
| T8-code-2 | T8 | crates/monitor-core/src/event.rs:146 name-keyed upsert lets a Done from an older same-name spawn replace an Active entry; skip a Done whose id differs from an Active entry | code-reviewer | open |
| T8-code-3 | T8 | crates/monitor-core/src/event.rs:166 at the cap observe evicts the first-inserted Asleep entry, not the longest idle; evict by smallest last_ms or fix the comment | code-reviewer | open |
| T8-code-4 | T8 | crates/monitor-core/src/activity.rs:8 MAX_AGENTS doc line sits above MAX_SKEW_MS; move it above MAX_AGENTS | code-reviewer | open |
| T8-sec-1 | T8 | crates/monitor-core/src/event.rs agent names are not redacted or length-capped in monitor-core; T9 must pass the agent field through the field cap and redactor and add a planted-secret test | security-reviewer | fixed in T9 |
| T8-sec-2 | T8 | crates/monitor-core/src/event.rs 32 distinct non-Done names lock out new agents and a name flood evicts Asleep activity entries before the first Tick; ingest could rate-limit new names | security-reviewer | open |
| T8-sec-3 | T8 | crates/monitor-core/src/activity.rs a single record with ts_ms near u64 max pins last_ms and a huge Tick now_ms freezes the clock; Tick must come only from the server clock and record timestamps could be clamped | security-reviewer | planned in T11 |
| T9-code-1 | T9 | crates/monitor-core/src/ingest/mod.rs:13 Ingest ties one line buffer to one extractor; subagent files need one extractor per session and one line buffer per file, and the fallback edit id needs a file key | code-reviewer | planned in T11 |
| T9-code-2 | T9 | crates/monitor-core/src/ingest/extract.rs:313 module doc says control characters are dropped from every string but edit bodies are only redacted; fix the doc or strip control characters except tab and newlines before redact | code-reviewer | open |
| T9-code-3 | T9 | crates/monitor-core/src/ingest/mod.rs:156 chunking property cut offsets stop at 8000 of a 13 KB fixture; generate cuts across the whole input | code-reviewer | open |
| T9-sec-1 | T9 | crates/monitor-core/src/ingest/extract.rs:307 path_denied can miss a denied part when the path is over 16 KiB and has a control character inside it; run it on the control-stripped full path before any length check | security-reviewer | open |
| T9-sec-3 | T9 | crates/monitor-core/src/ingest/extract.rs:257 pending spawn role strings are stored at full length, up to about 32 MiB across 64 entries; cap the role at 16 KiB when pushed | security-reviewer | open |
| T9-sec-4 | T9 | crates/monitor-core/src/ingest/extract.rs cleaned does not strip bidi and format characters such as U+202E, so a name or path can mislead in the UI; strip them or handle in the client | security-reviewer | open |
