# Claude Code plugin mechanics (T70 spike)

Checked 17/12/2026 against Claude Code 2.1.336 on macOS (Apple Silicon), for slice S7. Sources:

- **Docs**: code.claude.com pages `plugins/create-marketplace`, `plugins/marketplace-reference`, `plugins/manifest-reference`, `plugins/install`, `plugins/cli-reference`, `skills`, `hooks`.
- **Experiment**: a throwaway plugin in the scratchpad loaded with `claude --plugin-dir`, run with `claude -p` (non-interactive, one short prompt) from a scratch directory. Marketplace and install steps ran with `CLAUDE_CONFIG_DIR` pointing at a scratch directory, so `~/.claude` was not touched (checked: the real `known_marketplaces.json` has no spike entry). Only field names and structure were recorded, never values, session content, tokens or URLs.
- **Limit**: every experiment used `-p` mode. The interactive TUI was not driven, and GitHub (`owner/repo`) was not used.

Verdicts: YES, NO or UNKNOWN. "Confirmed by" says docs, experiment, both or neither.

## Results

| # | Mechanic | Verdict | Confirmed by | Notes |
|---|---|---|---|---|
| 1 | `.claude-plugin/marketplace.json` at a git repo root, relative `source` to a subdirectory plugin | YES | both | Docs: relative path must start `./`, resolved from the directory holding `.claude-plugin/`; `..` fails. Required: `name`, `owner.name`, `plugins[]` with `name` and `source`. Experiment: a git repo with `.claude-plugin/marketplace.json` and `"source": "./plugin"` added and installed. Docs do not say outright that the marketplace must sit at the repo root; a repo-root `.claude-plugin/` is the documented case. |
| 2 | `/plugin marketplace add owner/repo` | YES (docs) | docs only | Docs example: `/plugin marketplace add anthropics/claude-plugins-official`. The experiment used a local git path (`claude plugin marketplace add <path>`), not GitHub. |
| 3 | `/plugin install name@marketplace` | YES | both | The part after `@` is the marketplace `name` field, not the repo name. Experiment: `claude plugin install spike-plugin@spike-mp` installed at user scope, version from plugin.json. Keep the marketplace entry name equal to the manifest name (docs). |
| 4 | `.claude-plugin/plugin.json` manifest | YES | both | Docs: optional, only `name` is required. Names starting `claude-` or `anthropic-` are reserved. Experiment: `{name, version, description}` loaded. |
| 5 | `hooks/hooks.json` found by default location | YES | both | Top-level `"hooks"` key wraps the event map. Experiment: SessionStart and SessionEnd hooks both ran. |
| 6 | `commands/*.md` found by default location | YES | both | Docs call `commands/` legacy ("prefer `skills/`") but still loaded. Experiment: `/spike-plugin:probe` ran. Namespace is `/<plugin-name>:<file-stem>`, so `commands/open.md` gives `/armature-monitor:open`. |
| 7 | `${CLAUDE_PLUGIN_ROOT}` expanded in hook commands | YES | both | Docs: anywhere in `command` and `args`. Works unquoted and quoted. `claude plugin validate` warns on the unquoted form; use `"${CLAUDE_PLUGIN_ROOT}/scripts/x.sh"`. |
| 8 | `${CLAUDE_PLUGIN_ROOT}` in a plugin command | YES | both | Experiment: a `!` pre-run line `!`\`${CLAUDE_PLUGIN_ROOT}/scripts/echo.sh\`` plus `allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/scripts/echo.sh:*)` ran, and the script's stdout reached Claude. So the `!` line is the design; no fallback needed. The variable is not in the environment of commands Claude runs through the Bash tool (docs), so a script that needs the root must get it expanded on the command line. |
| 9 | SessionStart stdin fields | YES | both | Observed keys: `session_id`, `transcript_path`, `cwd`, `hook_event_name`, `source`. `source` was `startup`. Docs list `startup`, `resume`, `clear`, `compact` and also `fork` (a new session forked from an existing one). Docs add optional `model`, `session_title`, `permission_mode`, `effort`, `prompt_id`. |
| 10 | SessionEnd stdin fields | YES | both | Observed keys: `session_id`, `transcript_path`, `cwd`, `hook_event_name`, `prompt_id`, `reason`. `reason` was `other` in `-p` mode. Docs values: `clear`, `resume`, `logout`, `prompt_input_exit`, `other`. |
| 11 | `CLAUDE_PROJECT_DIR` set for hooks | YES | both | Present in both hooks. It equalled `cwd` in the experiment (session started in that directory). Also present: `CLAUDE_PLUGIN_ROOT`, `CLAUDE_PLUGIN_DATA`, `CLAUDE_ENV_FILE` (start only), and several `CLAUDE_CODE_*` names, including a messaging socket and a messaging token. The hook inherits these, so the monitor spawn must `env_clear` (already designed) and nothing may log the environment. |
| 12 | Per-hook `timeout` | YES | both | Unit is seconds; default 600 for command hooks (docs). Experiment: `timeout: 3` on a hook that sleeps 12 s; `claude -p` finished in 5 s and the hook's end-of-script marker never appeared, so the hook was killed at the limit. |
| 13 | SessionEnd has a short budget | YES (docs) | docs only | Default 1.5 s shared across all SessionEnd hooks; a per-hook `timeout` raises it, up to 60 s (docs). Not measured. |
| 14 | SessionStart stdout added to Claude's context | YES | both | Experiment: a hook echoing a marker word made Claude answer with it. Output of a hook killed by its timeout was not delivered. Design stays: the hook prints nothing. |
| 15 | A detached child outlives the hook | YES in `-p` mode | experiment | A SessionStart hook forked a child (own process group via `setpgid`, stdin, stdout and stderr to `/dev/null`) and returned. After the SessionEnd hook ran and `claude -p` exited, the child was still running, own pgid, parent pid 1. Docs say `claude -p` kills still-running async hooks at teardown and tells authors to start a fully detached process for work that must outlive the session; the docs say nothing on process groups. The hook here was not async. Interactive mode not tested. |
| 16 | Hook that keeps stdout or stderr open | UNKNOWN impact | docs only | Docs: a non-async hook whose children hold its pipes open can take up to 10 s to finish after its own process exits. The null stdio in the design avoids this. |
| 17 | Transcript file stem equals `session_id` | YES in `-p` mode | experiment | `basename(transcript_path)` without `.jsonl` equalled `session_id` in both hooks. The docs do not state the rule and their examples suggest not to assume it. Use `transcript_path` when given; the equality is a convenience. |
| 18 | `claude plugin validate <path>` exists | YES | both | Works on a marketplace root and on a plugin directory; `--json` and `--strict`/`--profile` exist. The spike marketplace and plugin validated with warnings only (unquoted root variable, no icon). |

## Other facts the design touches

- `CLAUDE_PLUGIN_ROOT` is the installed version's directory and changes on update (docs), so `release.lock` may live there but the binary cache must not. `~/Library/Caches/armature-monitor/` is right. `CLAUDE_PLUGIN_DATA` exists and persists across updates, but is not needed.
- Installing from a local path "Read from" the live directory; from git it is copied, so only `plugin/` files are present at runtime. The git copy was not tested (no GitHub use).
- `SessionStart` ran under `claude -p` with `source: startup`, so an automated test can drive the hooks with `claude -p` and a fake `open`.

## Consequences for S7

No design assumption is refuted. Items below are unknown or need care.

1. **SessionEnd budget is 1.5 s by default (13).** Affects T74/T75 (hook subcommands) and T76 (hooks.json). Give the SessionEnd hook a `timeout` (for example 5) and keep `detach` to one short socket write with a 1 s client timeout. A detach that is cut off only delays the stop to the 30-minute idle rule, not a leak.
2. **Detached survival is confirmed only in `-p` mode (15).** Affects T74 and T84. Interactive survival is documented only by the advice to detach. T84 (clean Mac, owner) must confirm the monitor stays up through an interactive session and `/clear`.
3. **`source` has a fifth value, `fork` (9).** Affects T74. Treat unknown or extra `source` and `reason` values as plain attach and detach; never reject on them.
4. **Spawn must null all stdio and clear the environment (11, 16).** Affects T74. The hook environment carries a messaging token and socket; the monitor child must not inherit them, and the hook must not hold its pipes open.
5. **Transcript stem equals `session_id` only by observation (17).** Affects T73 (follow the session) and D-15. Prefer `transcript_path` from the hook input; fall back to `<session_id>.jsonl` under the project's slug directory.
6. **`/plugin marketplace add owner/repo` against GitHub is untested (2).** Affects T77 (manifests) and T84. The manifest and relative source are verified locally; the GitHub clone path is verified only by T84.
7. **Quote the root variable (7).** Affects T76 and T77: write `"${CLAUDE_PLUGIN_ROOT}/scripts/..."` in hooks.json so `claude plugin validate` passes without warnings. Add `claude plugin validate .` to the manifest test or the T84 checklist.
8. **`commands/` is the legacy directory (6).** Affects T77. It loads and `/armature-monitor:open` works. Moving to `skills/open/SKILL.md` is possible later; the name would then be `/armature-monitor:open` as well. Not needed now.
9. **Command script output reaches Claude (8).** Affects T75/T78 and AC-57. The `!` line puts the script's stdout in Claude's context, so `open.sh` must never print the code or URL; it prints the one status line only.
