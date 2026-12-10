# Security plan

## Authentication

Owner answer (02/12/2026): there is no sign-in, no social login and no MFA. The tool has one local user. The only credential is a per-run random browser token, delivered by a single-use launch code in the printed URL and held only in the served page's `monitor-token` meta tag (never in `sessionStorage`, a cookie or a URL), plus loopback binding and exact Host and Origin checks. A separate ingest-only hook token covers `/hook`. A reload burns the launch code, so the page then shows the open-the-new-launch-URL hint and the owner opens the URL the monitor printed (or restarts it). Reason: accounts or MFA would add a credential store to a single-user localhost tool for no gain.

## Authorisation

Owner answer (02/12/2026): a token holder may read the live view, edit the five allow-listed plan docs (`plan.md`, `intent.md`, `ux.md`, `architecture.md`, `security.md`) with a hash check, and approve the plan gate through the nonce flow. Refused: any other path, `progress.md`, `learnings.md`, `deferred.md`, `.progress-seen`, `APPROVED` except through the approve action, `.claude/**`, `CLAUDE.md`, prompting the session, and approving tool-permission prompts.

## Roles

Owner answer (02/12/2026): one role, the owner (browser token). The hook token is a credential, not a role: it can only post activity and edit events to `/hook` and is rejected on every other route.

## NIST and OWASP guidance applied

OWASP Top 10: A01 broken access control (allow-list, canonical paths, nonce and hash binding, token on every route), A02 cryptographic failures (OS RNG tokens, constant-time compare; SHA-1 is a content id only, not a control), A03 injection (all text via `textContent`, strict CSP, no `innerHTML`), A04 insecure design (STRIDE per boundary, human-click-only approval), A05 misconfiguration (loopback bind, no CORS headers, `nosniff`, `no-referrer`), A06 vulnerable components (`cargo audit` in CI, dependency check per task), A08 integrity (hash-bound approval, atomic writes), A09 logging (audit line per write, no tokens or content), A10 SSRF (the server makes no outbound requests). NIST SSDF: planned security requirements, review of every change by an independent security reviewer, SBOM kept.

## Software bill of materials

`cargo cyclonedx` writes one `sbom.cdx.json` per crate in CI and uploads them as the `sbom-rust` artifact (none is committed: each file exceeds the 400-line commit limit and embeds the build path, owner decision 10/12/2026); `cargo audit` runs in CI before a PR is accepted. Each new dependency is checked for existence, maintenance and the intended package at task time, as CLAUDE.md requires. Trusted, widely used crates only.

## STRIDE table

Fill this in at the architecture step, before the approval gate. Use one row per trust boundary and threat. A trust boundary is any point where data or a request crosses between parts of the system with different levels of trust, such as browser to server or server to database.

| Threat | Property broken | Question to ask |
|---|---|---|
| Spoofing | Authentication | Can someone pretend to be the owner, a service or a callback? |
| Tampering | Integrity | Can data, a request or a stored file be changed without detection? |
| Repudiation | Non-repudiation | Can an action happen with no record of who did it? |
| Information disclosure | Confidentiality | Can secrets, tokens or user data leak through logs, errors or responses? |
| Denial of service | Availability | Can someone exhaust quota, storage or the scheduler? |
| Elevation of privilege | Authorisation | Can a lower-trust caller reach a higher-trust action? |

| Boundary | Threat | Mitigation | Test or evidence | Status |
|---|---|---|---|---|
| (example) Browser to Worker | Spoofing | Access token checked on every request | `auth_rejects_missing_token` | mitigated |
| Other web pages in the owner's browser to server (/ws, /api/*) | Spoofing | Browser token in constant time; exact Origin `http://127.0.0.1:<port>` or `http://localhost:<port>`; no CORS headers; JSON content type forces preflight (T10) | `guard_rejects_missing_or_wrong_token`, `guard_rejects_foreign_origin` | mitigated |
| Other web pages to server via DNS rebinding | Spoofing | Exact Host check `127.0.0.1:<port>` or `localhost:<port>` on every route (T10) | `guard_rejects_foreign_host` | mitigated |
| Other OS users on the machine to server port, default start (no `--open`) | Spoofing | Bind 127.0.0.1 only; token held in memory only; single-use launch code so the URL seen in a process list is already burned (T10, D-4) | `launch_code_accepted_once`, `server_binds_loopback_only` | mitigated |
| Other OS users on the machine to server port, started with `--open` | Spoofing | With `--open` the unredeemed launch code is in the process list, and another OS user who redeems it first gets the browser token (document writes and the approve flow). Residual: this is a single-user local tool, `--open` is opt-in, and the exposure is the process-list view of the unredeemed code. Owner decision 10/12/2026, `msg: "Split: mitigated plus accepted (Recommended)"`; see the `--open` note in `architecture.md` (T50) | documented residual risk in `architecture.md` | accepted by you (10/12/2026) |
| Same-user processes, including agents with shell access, to approve endpoint | Elevation of privilege | Not defended by the server: a same-user process can run its own monitor or the plan-approval printf. Nonce, hash binding, token, Origin, Host and `Sec-Fetch-Site` raise the bar only. The real controls are Claude Code Bash permission rules and the `ask` rule on `docs/plan/APPROVED`. Accepted by the owner, D-1 (02/12/2026) | documented residual risk in `architecture.md` | accepted by you |
| Hook and transcript ingest to gate and doc services | Elevation of privilege | Ingest state type holds no gate or doc handle, so no hook payload or transcript line can approve or write; gate derived only from disk (T25, T43) | `approve_shaped_transcript_never_writes_marker`, `approve_shaped_and_state_shaped_bodies_change_nothing_but_activity` (hook route) | mitigated |
| Browser to POST /api/gate/approve | Tampering | One-time nonce issued when the dialog opens, bound to the source hash and to the hash of the ticked bytes shown; 10 minute expiry; single use. The server re-reads plan.md and refuses if the source hash changed. The client sends only on a trusted click (T22, T25, T26, T46) | `approve_rejects_stale_hash`, `nonce_consumed_once`, `opening_the_dialog_sends_no_approval_and_puts_focus_on_cancel`, `cancel_and_esc_send_nothing_and_return_focus_to_the_gate_button` | mitigated |
| Approve action to plan.md (approval tick) | Tampering | The only server-side plan.md write outside the editor (D-6). The pure `tick_plan_approved` changes exactly one byte (`[ ]` to `[x]`) on the single approval line in `## Planning gate checklist` and refuses if the line is missing or duplicated. It runs only inside the nonce-validated approve transaction, as a compare-and-write against the source hash, with atomic rename and an audit line. plan.md is written before the marker, so a crash between the two writes never reads Approved and never creates a marker that would unblock `plan-gate.sh` (T46, T25) | tick property tests, `never_approved_unless_the_marker_was_written`, `a_crash_after_the_plan_write_is_plan_changed`, `marker_hash_equals_written_bytes` | mitigated |
| Browser to PUT /api/docs/{name} | Tampering | Five-name allow-list; canonical docs/plan inside canonical project; refuse symlinks and hard links; base-hash compare under a store mutex; atomic temp-file rename; residual microsecond window against agent edits (T23, T24) | `traversal_name_rejected`, `symlinked_doc_rejected`, `stale_base_hash_conflicts_and_leaves_file` | mitigated |
| Browser to PUT /api/docs/{name} and approve | Repudiation | Audit line per write `plan-write <name> <old8>-><new8>` and `gate-approve <hash8> <date>` to stderr, never content; single-user tool, so the record shows what changed, not who (T23, T25) | `audit_line_has_no_content` | mitigated |
| Transcript files (agent-written content) to browser | Information disclosure | Cap each field (16 KiB, read with 4 KiB margin), redact raw text in monitor-core before serialisation, then truncate; denied paths emit no content; S1 closes PEM, JWT, Stripe, Slack, URL userinfo, Basic, x-api-key and next-line YAML gaps (T6, T7, T9) | `assert_no_secret` in `e2e.rs` (run by `a_replayed_fixture_session_shows_its_agents_asleep_and_leaks_no_secret`), `fixture_yields_the_developer_edits_and_no_secret`, redactor property tests | mitigated |
| Plan documents to browser (dialog and editor) | Information disclosure | Owner decision D-2 (02/12/2026): show exact bytes with no redaction or fail-closed check. Plan docs are owner- or agent-authored local files in the owner's own repo, and the owner must see the bytes being approved. The redactor stays on transcript-derived and hook-derived events. The page is served only to the owner's token-holding browser on 127.0.0.1 (T24, T26) | decision recorded in `architecture.md`; `get_returns_exact_bytes_unredacted` | accepted by you |
| Server to logs and terminal | Information disclosure | Tokens, nonces and file content never logged; only the single-use launch URL is printed once for the owner; tracing never records request URIs with query strings (T10, T11) | `logs_contain_no_token`, `audit_line_has_no_content` | mitigated |
| Server to browser rendering (file content, plan text, paths) | Tampering | All text set with `textContent`, never `innerHTML`; strict CSP (`default-src 'self'`, `script-src 'self' 'wasm-unsafe-eval'`, `frame-ancestors 'none'`, `base-uri 'none'`, `form-action 'none'`), `nosniff`, `no-referrer` (T10, T13) | `csp_header_present`, `csp_forbids_a_base_element_and_form_submission`, `planted_markup_reaches_the_dom_only_as_text` | mitigated |
| Hook process to POST /hook | Spoofing | Separate hook token with ingest-only scope (agents can read it from the environment); Host check; Origin absent or exact; a method other than POST is 405 and a content type other than JSON is 415 (T43) | `hook_rejects_wrong_token`, `hook_token_rejected_on_api`, `a_body_that_is_not_json_is_400_and_a_wrong_content_type_415`, `other_methods_are_not_allowed` | mitigated |
| Any local caller to /hook, /ws, /api | Denial of service | Body cap 256 KiB; at most 8 sockets; client data frames close the socket; one outstanding nonce; transcript reads capped at 1 MiB per poll and 8 MiB replay; over-long lines dropped (T9, T11, T43) | `oversize_body_413_and_nothing_is_kept` (hook), `oversize_body_is_413_and_nothing_is_written` (docs), `buffer_and_lines_never_exceed_the_cap`, `a_ninth_socket_is_refused_until_one_closes`, `a_client_data_frame_closes_the_socket` | mitigated |
| progress.md and plan.md (agent-written) to parsers | Denial of service | Parsers are total and never panic on any input; turn above 4 rejected; ids reduced to `[A-Za-z0-9._-]` (T2, T16) | parser property tests | mitigated |
| Crates and tools to build | Tampering | Every dependency checked for existence, maintenance and intended package at task time; `cargo audit` and `cargo cyclonedx` SBOM in CI before PR acceptance (T4, T44) | CI run log | open |

Status is one of: mitigated, accepted by you, or open. The security reviewer checks that every row has a mitigation, a test or a risk you have signed off.
