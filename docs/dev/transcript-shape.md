# Claude Code transcript shape and session discovery

Spike T5 (AC-4). Written from inspecting real session files for structure only: field names, types and nesting. No content, prompts, other projects' paths or tokens were copied. The fixture `crates/monitor-server/tests/fixtures/session.jsonl` is fully synthetic and has the same shape.

Observed on one machine, Claude Code desktop entrypoint, one project, 3 main sessions and 33 subagent files. The format is unversioned and undocumented, so everything here is "as observed". Unobserved items are marked **unverified**.

## Where the files are

```
~/.claude/projects/<slug>/<session-id>.jsonl             main session transcript
~/.claude/projects/<slug>/<session-id>/subagents/agent-<agentId>.jsonl
~/.claude/projects/<slug>/<session-id>/subagents/agent-<agentId>.meta.json
~/.claude/projects/<slug>/<session-id>/tool-results/     large tool outputs (ignore)
~/.claude/projects/<slug>/memory/                         ignore
```

`<session-id>` is a lower-case UUID. `<agentId>` is `a` plus 16 hex characters (17 chars), as in the fixture (`a0000000000000001`).

### Slug from the working directory (rule for T12)

Verified on one path that contains `/` and `.`: every character outside `[A-Za-z0-9]` becomes `-`, character by character, with no collapsing. `/Users/jo.bloggs/My Docs/app` gives `-Users-jo-bloggs-My-Docs-app`. A leading `/` therefore gives a leading `-`.

Rule for T12: `slug(path) = path.chars().map(|c| if c.is_ascii_alphanumeric() {c} else {'-'}).collect()`. Total on any input, never panics. Non-ASCII letters become one `-` per char (**unverified**; Claude Code may map per UTF-16 unit). Very long paths: Claude Code is believed to truncate and add a hash suffix past about 200 characters (**unverified**, not observed). If the computed directory does not exist, report "no session found" and do not scan sibling project directories, because that would read other projects.

The project path given to `--project` is canonicalised (symlinks resolved), because Claude Code records the cwd it was started in. The path as given is looked up too when it differs, for a start through a link; the newer session of the two directories wins. A worktree has its own cwd and so its own slug (**unverified**).

### Discover the newest active session

1. List `<slug>/*.jsonl` (regular files only, not symlinks, directly in the slug directory).
2. Pick the file with the greatest modification time. Ties: greater name. Do not trust `sessionId` inside the file for this, see below.
3. Its subagent files are the `*.jsonl` and `*.meta.json` under `<slug>/<file-stem>/subagents/`. The directory may not exist yet. Poll it for new files on each tick, because subagents appear while the session runs.
4. "Active" means the newest file's mtime is within the active window (default 30 s) of now. Otherwise the monitor still shows that session but every agent is Asleep.
5. The first session found is followed until the monitor restarts, so two sessions never mix. When another one becomes the newest, a hint is logged once.

Contradiction to note: `sessionId` inside a file does not always equal the file stem. In one of three files, 394 of 744 lines carried a different `sessionId` (a continued or forked session carries earlier lines). Never key on `sessionId == file name`; key on the file name.

## Directory trust

Every file the monitor reads (transcripts, `meta.json`, `progress.md`, `plan.md`, the plan store's documents and the approval marker) is opened by one routine, `adapters/fs_open.rs`: the final component is not followed if it is a link, a FIFO cannot block the open, and only a regular file, judged on the open handle, is read. That covers the file itself, not the directories above it.

| Path | Rule |
|---|---|
| `claude_home`, `claude_home/projects` | Trusted owner configuration. Links are followed. |
| `<slug>/`, `<session-id>/`, `subagents/` | A link is refused when the directory is checked, before it is listed. |
| The project directory | Trusted. It is canonicalised at start. |
| `docs/`, `docs/plan/` for the read-only plan and progress watchers | Trusted. Links are followed. |
| `docs/`, `docs/plan/` for the plan store, which writes | A link is refused at start, and a later swap is refused by resolving the directory again. A write also holds the directory it checked open and refuses if the path names another directory before the temp file is created or renamed. |

Limits: the directory checks are made before use, so a directory swapped for a link afterwards is followed. Only a process running as the owner can do that, and it can already read the target. The plan store also refuses a file with more than one hard link; the other readers do not. The plan store has no directory-relative calls, so a swap between its last check and the rename or removal that follows is still followed, by the same owner only.

## Line framing

JSON Lines: one JSON object per `\n`. Timestamps are ISO 8601 UTC with milliseconds and `Z`, for example `2026-01-01T10:00:00.000Z`. Line sizes: p99 about 20 to 46 KB, maximum seen about 240 KB (large tool results and request records). The per-field 16 KiB cap and the line cap in T9 must therefore drop or skip an over-long line without breaking sync on the next `\n`. T9 sets the line cap at 512 KiB (`MAX_LINE_BYTES`): about twice the largest line seen, so no observed edit is dropped, while the buffer stays under half a MiB; a longer line is skipped to its next `\n` and counted. A file can end mid-line while being written, so the tail adapter must only consume complete lines.

Not every line has a `timestamp`. Of one session's lines, 1284 of 3427 had none (types listed below). Timestamps across lines are **not** monotonic. Use the largest seen timestamp for recency, not the last line's.

## Line types

Discriminator is the top-level `type` string. Counts are from the largest real session (about 4700 lines).

| `type` | Notes for ingest |
|---|---|
| `user` | Either a human prompt or a tool result. See below. |
| `assistant` | One content block per line. See below. |
| `system` | `subtype` seen: `stop_hook_summary`, `compact_boundary`. Fields include `level`, `hookCount`, `hookInfos[]`, `content` (string). Ignore. |
| `attachment` | Has an `attachment` object. Ignore. |
| `queue-operation` | `operation`, `timestamp`, `sessionId`, `content` string. Ignore, never forward `content`. |
| `file-history-snapshot`, `file-history-delta`, `derived-from` | No timestamp. Ignore. |
| `custom-title`, `agent-name`, `last-prompt`, `bridge-session`, `atis-latch`, `tools-used` | Session metadata, no timestamp, repeated many times. Ignore. `last-prompt` and `custom-title` carry user text: never forward. |
| `api-request`, `api-request-blob`, `api-request-shape`, `data-flow-records` | Request bookkeeping, the largest lines, no timestamp. Ignore. |

Rule for T9: handle `user` and `assistant`, ignore every other `type` including types never seen, and count unrecognised `type` values (never their content) so drift shows (architecture.md, second-order effects).

### Common fields on `user`, `assistant`, `system`, `attachment`

`parentUuid` (string or null), `isSidechain` (bool), `type`, `uuid`, `timestamp`, `userType`, `entrypoint`, `cwd`, `sessionId`, `version`, `gitBranch`, `slug` (sometimes). Subagent file lines also carry `agentId`. `cwd` is an absolute path: it is data, never forward it.

### `assistant`

```
{ "type": "assistant", "uuid", "parentUuid", "timestamp", "isSidechain",
  "message": { "id", "type": "message", "role": "assistant", "model",
               "content": [ ONE block ], "stop_reason", "stop_sequence", "usage": {...} },
  "requestId", ... }
```

- One content block per line. A single API message appears as several lines sharing `message.id` (observed 1 to 4 lines per id). Do not treat `message.id` as unique per line.
- Block `type` values seen: `text` (`text`), `thinking` (`thinking`, `signature`: never forward), `tool_use`.
- `tool_use` block: `{ "type": "tool_use", "id": "toolu_...", "name": <tool>, "input": {...}, "caller": {"type":"direct"} }`.
- `stop_reason` is `tool_use` on tool lines, `end_turn` on the last line of a finished turn, otherwise null (a block of a message that continues).

### Tool inputs (the edit shapes)

| `name` | `input` fields |
|---|---|
| `Edit` | `file_path` (string, absolute), `old_string`, `new_string`, `replace_all` (bool, may be absent) |
| `Write` | `file_path` (absolute), `content` (whole file text). No old text. |
| `MultiEdit` | `file_path`, `edits`: array of `{old_string, new_string}` (and possibly `replace_all`). **Unverified**: no real `MultiEdit` line was present. Shape is taken from the tool's published schema. Treat any other shape as unrecognised, never panic. |
| `NotebookEdit` | Not handled in S1. Ignore. |
| `Agent` | `subagent_type` (string), `description`, `prompt`, optional `run_in_background`, `model`. Spawns a subagent. |
| `Bash`, `Read`, `Grep`, `Glob` | `Bash` `command`, `Read` `file_path`, `Grep` and `Glob` `pattern` may show as activity detail (below). No other input is forwarded. |
| `SubagentHandback`, others | Counts as activity only. Never forward any input. |

All `input` field values are untrusted text: cap each at 16 KiB and redact before serialising. `file_path` is checked against the denied-path list before any content is emitted. A write to a denied path emits the edit with no old or new text (fixture: a `Write` to `/home/dev/project/.env`).

### Activity kind and detail

`ingest/detail.rs` reads one line's blocks and gives the kind, at most one tool link and at most one detail.

| Line | Signal |
|---|---|
| `assistant` `thinking` block | Thinking, from the block's presence only |
| `assistant` `tool_use` block | The kind of the tool `name`; `id` links to the result |
| `assistant` `stop_reason` `end_turn` | Main agent: waiting. Subagent: idle |
| `user` `tool_result` block | `tool_use_id` finishes that tool; `is_error: true` is an error |

Ids are redacted and capped the same way on both sides; an empty one, or one over 128 bytes after that, gives no link.

Detail is redacted on the raw text, then capped at 80 characters:

- `Read`: `file_path`. A path on the deny list shows `a protected file`. A long path keeps its end, after an ellipsis, from a `/` where there is one.
- `Grep`, `Glob`: `pattern`, from its start.
- `Bash`: the whole `command` is redacted, then its first line is kept, from its start. It never reaches past the raw command's first line: if a line break is gone after redaction, the line is also cut after its first `[REDACTED]`.

A field longer than the redactor can see (16 KiB) gives no detail.

### `user`

Two forms, told apart by `message.content`:

- Human or injected text: `content` is a string (also seen as a list with `text` or `image` blocks). Ignore; never forward.
- Tool result: `content` is a list with a block `{ "type": "tool_result", "tool_use_id", "content", "is_error"? }`. `content` inside is a string or a list of blocks (`text`, `image`, `tool_reference`). Ignore for display, but it is the "tool finished" signal and counts as activity.

Tool-result lines also carry a top-level `toolUseResult`, which is a dict, a list or a string, with `sourceToolAssistantUUID` linking to the assistant line. For `Edit` it holds `filePath`, `oldString`, `newString`, **`originalFile` (the entire file before the edit)**, `structuredPatch`, `userModified`, `replaceAll`. For `Write` it holds `type: "create"`, `filePath`, `content`, `originalFile`, `structuredPatch`. For `Bash` it holds `stdout`, `stderr`, `interrupted`. For `Agent` it holds `isAsync`, `status`, `agentId`, `description`, `outputFile`.

Rule: build edit events only from the assistant `tool_use` block, never from `toolUseResult`. `toolUseResult` duplicates content, adds whole files, and must never be forwarded. The only field read from it is `agentId` (to link a spawn).

Other `user` fields seen: `promptId`, `permissionMode`, `isMeta`, `isCompactSummary`, `origin`, `toolDenialKind`, `sandboxed`.

## Subagents

A subagent runs in its own file, not interleaved into the main file. Verified: in main files `isSidechain` is always `false`; in every subagent file it is `true` and every line has `agentId`. Subagent file lines have the same `user` and `assistant` shapes, and `parentUuid` of the first line is null. The first `user` line holds the spawn prompt as a string (never forward).

Contradiction to architecture.md: tailing only the main `<session-id>.jsonl` shows only the main session. Edits made by subagents (the Developer) are only in `subagents/agent-<agentId>.jsonl`, so `SessionFiles` must carry the subagent file list and the tail adapter must follow each.

### How to learn the agent name

The subagent file lines carry no role name. Use `agent-<agentId>.meta.json`:

```
{ "agentType": "developer",          // the Agent tool's subagent_type; role name for the roster
  "isBuiltIn": bool, "launchedWithDefaults": bool,
  "description": string, "toolUseId": "toolu_...", "spawnDepth": int,
  "requestShape": string, "requestNonInteractive": bool,
  "model": string, "modelNotNamed": bool, "pickedEffortModel": string,
  "finished": bool, "stoppedByUser": bool }
```

- `agentType` values seen include the Armature roles (`developer`, `code-reviewer`, `security-reviewer`, `architect`, `designer`) and `general-purpose`.
- Older files have a much smaller meta: only `requireCanUseTool`, `stoppedByUser`, `finished` and `stoppedForCopy`, with no `agentType`. Fall back to a generic name for those.
- Keys come and go between versions. Parse every field as optional.
- `toolUseId` equals the `id` of the `Agent` `tool_use` block in the main file (31 of 31 metas that had the field matched). That is the architecture's "spawn keyed by tool-use id".
- The meta file may appear after the first lines of the transcript. Until it exists, the agent is unnamed; re-read it on a later poll.
- Main session lines have no name. The main session is the agent named "main" (D-3 maps it to the generic crab).
- `Agent` with `run_in_background` returns at once with `toolUseResult.status = "async_launched"`. Its `tool_result` does not mean the subagent finished.

## Active versus idle

There is no explicit "idle" record. Derive it (T8):

- Activity for an agent is any `assistant` or `user` line that has a valid `timestamp`, attributed by the line's own `agentId` (absent means "main"), never by which file it was read from. The name comes from `meta.json` `agentType` or, failing that, from the `Agent` spawn the main file records (`tool_use` id linked to `toolUseResult.agentId`); an unlinked id is the generic "subagent". A line with no valid timestamp gives no activity, and there is no read-time clock fallback, so replaying history can never wake an agent. `agentId` is untrusted: it is accepted only as 1 to 64 characters of `[A-Za-z0-9_-]`, used only as a map key, and never to build a path (T9).
- Working or Reviewing while `now - last_activity <= active window`; otherwise Asleep. A tick never wakes an agent.
- Turn end hints, optional: an `assistant` line with `stop_reason = "end_turn"` ends a main turn. A subagent ends by calling the `SubagentHandback` tool (it appeared in 38 calls across 33 subagent files; 32 of the 33 files end on its tool result), and the last line is then the matching `tool_result`. `meta.finished = true` is written when it completes, and `stoppedByUser = true` when stopped. These may mark the agent Asleep early, but silence alone must always end in Asleep because a killed run writes none of them.
- Replaying history on start must not leave an agent Working: judge by timestamps against the clock, never by line order.

## Planted-secret cases for the redactor (T6, T7, T9, T14)

The fixture contains no literal secret shape. Secret-bearing text uses the placeholder `{{PLANTED_SECRET}}`. `scripts/replay.sh` (T14) and tests substitute it at run time with a fake value built from pieces, so no secret-shaped literal is ever committed. Placeholder positions in the fixture:

1. `Edit.input.new_string`, inside an assignment `const KEY: &str = "<secret>";`.
2. `Write.input.content`, in a comment line `// token: <secret>`.
3. `Write.input.content` for the denied path `/home/dev/project/.env`, in `API_TOKEN=<secret>`. Expect no content emitted at all.
4. `Bash` `tool_result` text `api-secret: <secret>` (never forwarded; tests assert it stays out).

Run-time recipes for fake values, each clearly fake (build by concatenation in test code, never write the joined string in a file):

| Case | Build |
|---|---|
| Stripe style | `"sk" + "_live_" + "X" * 24` |
| Slack style | `"xox" + "b-" + "1111111111-" + "X" * 24` |
| JWT style | three base64url segments `"eyJ" + "X" * 10`, `"eyJ" + "X" * 10`, `"X" * 20` joined by `.` |
| Basic header | `"Authorization: Ba" + "sic " + base64("fake:fake")` |
| API key header | `"x-api" + "-key: " + "X" * 24` |
| URL userinfo | `"https://fake:" + "X" * 12 + "@example.invalid/path"` |
| PEM block | `"-----BEGIN PRIVATE" + " KEY-----\n" + "X" * 40 + "\n-----END PRIVATE" + " KEY-----"`, plus a BEGIN with no END |
| YAML next line | `"token:\n  " + "X" * 24` |

Wrap each in arbitrary surrounding text and in text that straddles the 16 KiB cap boundary.

## Fixture layout

`session.jsonl` has 25 lines: a `file-history-snapshot`, a `queue-operation`, a human `user` line, an `attachment`, main `assistant` text, an `Agent` `tool_use` with `subagent_type = "developer"`, its async-launched `tool_result` (`agentId` `a0000000000000001`), then the sidechain lines for that agent (thinking, text, `Edit`, `Write`, `MultiEdit`, a denied `.env` `Write`, `Bash`, `SubagentHandback`), a `system` line, a final `end_turn` text line and one line of an unknown type. In a real session the sidechain lines sit in a separate subagent file; they are merged here so one file exercises everything. `scripts/replay.sh` (T14) splits them by `agentId` and writes the `meta.json`. All uuids, ids, paths (`/home/dev/project`), timestamps (2026-01-01) and text are invented. The check that every line is valid JSON is in the task report.

## Contradictions with architecture.md

1. Subagent edits are in separate files under `<session-id>/subagents/`, so `SessionLocator` and the tail adapter must handle several files (the port already returns `SessionFiles`; the tail needs one offset per file).
2. Agent names come from `meta.json` `agentType`, not from the transcript lines. Older metas have none.
3. `toolUseResult` carries whole files and full old and new text. Ingest must read `tool_use` input only, and read `agentId` from `toolUseResult` for linking.
4. Lines can reach about 240 KB, far above the 16 KiB field cap, and a line is a whole JSON value. T9 needs a line cap that skips an over-long line to the next `\n`.
5. Timestamps are missing on many line types and not monotonic, so "last activity" is the maximum timestamp seen, with a clock fallback.
6. `sessionId` can differ from the file stem, so discovery uses file mtime and name only.
7. Background `Agent` results return immediately, so spawn completion comes from `meta.finished` or `SubagentHandback`, or from silence, not from the main-file `tool_result`.
8. The 8 MiB replay cap can start mid-line: discard bytes up to the first `\n` after the cut. Real sessions here were 2 to 7 MB, so the cap is rarely hit.
