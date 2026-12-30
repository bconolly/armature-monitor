# UX

Source: `docs/plan/intent.md` and the owner's concept `docs/design/ui-concept-crabs.html` (look kept, not redesigned). Mockups are static, self-contained HTML in `docs/plan/mockups/` (regenerate with `python3 gen.py`). Screenshots are in `docs/plan/mockups/screenshots/`, taken with headless Chrome. The phone shots render the page in a 390px iframe because headless Chrome will not open a window narrower than about 500px.

## Owner answers
- Accessible app: YES. DOM panels are fully keyboard and screen-reader operable. The WebGPU scene is decorative and all of its state is mirrored as text. `prefers-reduced-motion` is honoured. Contrast is checked.
- Native controls: YES. Real `button`, `textarea` and `dialog` elements.
- Layouts: desktop AND tablet/phone. Panels stack on narrow screens.

## Decisions carried from the owner's feedback
- Bigger cel-shaded crabs in the BC Guides crab style, one persona per agent (Architect: scroll and glasses; Developer: headset; Code reviewer: magnifier; Security reviewer: shield and visor; Judge: wig and gavel).
- Idle crabs sleep, greyed, small, resting on the bench, and hop up (larger) when working. A sleeping crab shows only its name chip and the word "asleep"; working crabs also show a role line.
- Activity chip sits inside the active file tab. A beam runs from the working crab to the code panel.
- Slices and tasks show plain names, with ids (S1, T4) secondary.
- The header "events/s" number is a placeholder and is not an acceptance criterion.
- Approval is a human click only: the gate button opens a native dialog that shows the plan; a confirm click inside the dialog performs the approval.

## Mockups
| File | Shows | Screenshots |
|---|---|---|
| `mockups/monitor.html` | Main screen, responsive (two columns above 840px, stacked at or below) | `monitor-desktop-1440.png`, `monitor-900.png`, `monitor-tablet-768.png`, `monitor-phone-390.png` |
| `mockups/gate-states.html` | The four gate states and the approval dialog | `gate-states-desktop.png`, `gate-states-phone.png` |
| `mockups/editor-conflict.html` | Plan editor with hash-conflict message and diff | `editor-conflict-desktop.png`, `editor-conflict-phone.png` |
| `mockups/webgpu-missing.html` | "WebGPU required" banner, scene replaced by text roster | `webgpu-missing-desktop.png`, `webgpu-missing-phone.png` |
| `mockups/no-plan.html` | No `docs/plan/`: gate and editor hidden, empty task lane | `no-plan-desktop.png`, `no-plan-phone.png` |
| `mockups/disconnected.html` | Reconnecting: stale data marked, approve disabled | `disconnected-desktop.png`, `disconnected-phone.png` |
| `mockups/crab-activity.html` | Crab idle loop and activity states, directions A, B and C (owner chose A on 29/12/2026); animated with CSS, open in a browser to see motion | `crab-activity-desktop.png`, `crab-activity-phone.png`, `crab-activity-reduced.png` |

Mockup limits: the crabs are static SVG stand-ins for the WebGPU scene, the bench is a shelf the small sleepers rest on, with their name and "asleep" text below it, and motion (hop, typing-in, beam flow) is not shown. The unchanged-from-concept look is the palette, crab style, tab chip and task lane.

## Draft acceptance criteria

### Scene
- AC-1: The scene shows exactly one crab per agent currently known to the session, each with a distinct persona accessory and colour (checked by screenshot against the five personas).
- AC-2: An agent with no activity in the current window renders asleep (closed eyes, greyed, visibly smaller than a working crab) resting on the bench with no gap between crab and shelf; an agent with activity renders awake off the bench (checked by test on the state-to-view mapping and by screenshot).
- AC-3: Every crab has a DOM label showing the agent name and its state as real text; a working crab (active or reviewing) also shows its role line, and a sleeping crab shows the name and "asleep" only, with no role line; the label is not drawn only in the canvas (checked by test on the DOM and by screenshot).
- AC-4: No agent is shown active unless the server reported activity for it within the active window (checked by test with a fake event stream: silence turns it asleep).
- AC-5: While an agent is writing a file, a beam is drawn from its crab to the code panel (checked by screenshot).

### Code panel
- AC-6: The code panel shows one tab per file being edited, and the tab for the file currently being written carries an activity chip with the agent's name and persona colour (checked by test and screenshot).
- AC-7: Added lines and removed lines are marked with a `+` or `-` sign in the gutter in addition to colour (checked by test on the DOM).
- AC-8: Code is syntax-coloured, and the colours meet the contrast rule in AC-27 (checked by test).
- AC-9: New edits appear in the panel without a page reload, and the panel stays scrollable by keyboard (checked by test).
- AC-10: File paths and code shown are redacted by the server before reaching the browser; no secret pattern appears in the DOM (checked by test with a planted fake secret).

### Task lane
- AC-11: The lane lists slices in plan order, and each slice lists its tasks with the plain task name first and the id (for example T4) second (checked by test against a sample `plan.md` and `progress.md`).
- AC-12: Each task shows its state as text (done, in review with turn number, building, not started) and not by colour alone (checked by test).
- AC-13: The task lane updates when `progress.md` changes, without reload (checked by test with a fake file watcher).

### Gate
- AC-14: With no `docs/plan/plan.md`, no approve control is in the DOM and no space is reserved for it.
- AC-15: With `plan.md` and no approval marker, the control reads "Review and approve plan" and is an enabled `button`.
- AC-16: With a marker whose hash matches `plan.md`, the control reads "Plan approved" followed by the approval date (dd/mm/yyyy) and does not open the dialog.
- AC-17: With a marker whose hash differs from `plan.md`, the control reads "Plan changed: re-approve" and is an enabled `button`.
- AC-18: Activating the control opens a native `dialog` via `showModal()` showing the current `plan.md` text read-only and its short hash, with Cancel and Approve plan buttons.
- AC-19: No approval request is sent on opening the dialog, on Cancel or on Esc. It is sent only by a click on Approve plan inside the dialog (checked by test that counts requests).
- AC-20: The approval is bound to the hash shown in the dialog; if `plan.md` changed after the dialog opened, the server rejects it and the dialog tells the owner to reopen (checked by test).
- AC-21: Closing the dialog returns focus to the gate button.

### Editor
- AC-22: The editor lists only the `docs/plan/*.md` files and edits one at a time in a native `textarea` with a visible `label` (checked by test: no other path is offered or accepted).
- AC-23: Review diff shows the owner's edit against the current file on disk, with `+` and `-` signs, before Save is used.
- AC-24: Save sends the base hash the editor opened with. If the file on disk changed, nothing is written, a message with role alert says the file changed on disk, the owner's text is kept, and Save stays disabled until Reload from disk or a new base is chosen (checked by test with a concurrent write).
- AC-25: After a successful save of an approved `plan.md`, the gate shows "Plan changed: re-approve" (checked by test).

### Accessibility
- AC-26: Every control (gate, dialog buttons, tabs, editor buttons, file list, view links) is reachable and operable by keyboard alone, with a visible focus ring of at least 3px (checked by test and screenshot).
- AC-27: Text contrast is at least 4.5:1 and non-text boundaries (button borders, focus ring) at least 3:1 in every mockup state (checked by a contrast script over the palette tokens).
- AC-28: The crab scene canvas is `aria-hidden` and not focusable; agent state changes are announced through a polite live region (for example "Developer started editing src/parser.rs") (checked by test).
- AC-29: Under `prefers-reduced-motion: reduce`, no hop, glow, beam flow or typing-in animation runs; new code and state changes appear at once (checked by test with the media query emulated).
- AC-30: The page passes an automated axe-style check with zero serious or critical violations in each state (monitor, dialog open, editor, each degraded state).
- AC-31: Page language is set, headings form a valid outline, tabs use `role=tablist`/`tab`, and a skip link reaches the code panel.
- AC-32: No state is conveyed by colour alone (task states, diff lines, connection state, gate states each also carry text or a symbol).

### Responsive
- AC-33: At 1440, 900, 768 and 390 pixel widths the page has no horizontal scroll at page level (checked by test at each width).
- AC-34: At 840px and below the panels stack in the order header, scene, code, task lane; above 840px scene and code sit side by side with the lane below (checked by screenshot).
- AC-35: At 520px and below the task lane becomes a single column of rows, and the gate button spans the full width.
- AC-36: Touch targets are at least 40px high on tablet and phone.
- AC-37: The code panel and diff view scroll inside their own region on narrow screens so wide lines never widen the page.

### Degraded states
- AC-38: With no WebGPU, a banner with role alert reads "WebGPU required", the canvas is not created, and the roster, code panel, lane, gate and editor all still work (checked by test with `navigator.gpu` absent).
- AC-39: With no `docs/plan/`, a banner says so, the gate and editor link are absent, the lane shows an empty-state message, and agents and diffs still update.
- AC-40: When the live connection drops, the header shows "Reconnecting" with the attempt number, a banner with the last-data time appears, crabs and tabs are marked "last known", and the gate and Save are disabled (checked by test with a dropped socket).
- AC-41: When the connection returns, the banner clears, state is replaced from the server, and controls re-enable without reload.
- AC-42: Reconnect uses a capped back-off and never sends an approval or save on its own after reconnecting.

### Crab activity (owner request 29/12/2026)

Mockup: `mockups/crab-activity.html`. Owner answers (29/12/2026): direction A, pose and prop (the crab acts the activity out; no words in the scene art); forward the activity detail for Read file paths, Grep and Glob patterns and Bash command text, redacted and capped (see `security.md`); a finished turn keeps today's rule and falls asleep after the active window. The earlier accessibility, native controls and layout answers stand. AC-43 to AC-49 are taken by plan rows, so these start at AC-101.

- AC-101: Every awake crab runs a looping idle animation: a breathing bob of at most 6px with a period of 3 to 5 s, plus an occasional blink and claw tap. A sleeping crab loops only a slower breath and its "z" (checked by test on the pure per-frame curves for awake and asleep, and by screenshot).
- AC-102: The server derives exactly one activity kind per awake agent from the fixed set idle, thinking, reading, searching, running, editing, delegating, error and waiting, by a pure function with one table test per signal row of the mockup and a property test that any line sequence yields exactly one kind. Priority when several apply: error, delegating, editing, running, searching, reading, thinking, idle. Waiting is the main agent after a line with `stop_reason` `end_turn` and nothing since.
- AC-103: Activity detail reaches the browser only for these kinds and fields: reading, the Read `file_path` after the existing denied-path check and redactor (a denied path shows "a protected file"); searching, the Grep or Glob `pattern`; running, the Bash `command`, first line only. Pattern and command are redacted before serialisation and capped at 80 characters after redaction. No other tool input or result field is forwarded: not `description`, `prompt`, Bash output, tool results or thinking text (checked by a protocol test with a planted fake secret in every field, asserting none appears in any message or the DOM).
- AC-104: Thinking is shown only from the presence of a `thinking` block; its text never leaves the server (checked by test with a planted secret in thinking text).
- AC-105: Each crab's DOM label gives the name and the activity in words, plus the detail where AC-103 allows it, for example "Developer: running cargo test" or "Code reviewer: reading src/parser.rs", as real text, not canvas-only (extends AC-3; checked by DOM test for each kind).
- AC-106: Direction A poses, one per kind, as in the mockup: thinking, eyes up with thought dots; reading and searching, an open book with scanning eyes (searching adds a magnifier sweep); running, typing on a tiny terminal with no text on it; editing, a pencil over a page plus the existing beam; delegating, pointing as a small crab appears; error, a shake under a warning triangle; waiting, a raised claw with a bell. Props never hide the persona accessory, and each stays recognisable at the smallest scene crab size (checked by screenshot at 390px and 1440px against the mockup).
- AC-107: Each activity shows for at least 1.5 s even when its tool result arrives sooner; error shows for 4 s and then returns to the agent's current kind (checked by test with a fake clock).
- AC-108: When an agent spawns a subagent, the child's crab hops in and a dashed link joins it to its parent while the spawn is under 6 s old (checked by test on the existing spawn fixture and by screenshot).
- AC-109: Silence longer than the active window always ends in asleep, whatever the last kind, including waiting (extends AC-4; checked by test with a fake clock).
- AC-110: The polite live region announces only changes into editing, delegating, error and waiting, at most one per agent per 2 s, and its text carries no command, pattern or read path (checked by test with a rapid fake event stream).
- AC-111: No activity is conveyed by colour alone: each kind has its own prop or pose and its own words in the label (checked by a greyscale screenshot and a DOM test).
- AC-112: Under `prefers-reduced-motion: reduce`, no idle loop, prop animation, hop-in, shake or beam flow runs; the resting pose and prop still show each kind (extends AC-29; checked by test with the media query emulated and a screenshot).
- AC-113: Label text is at least 4.5:1 and prop outlines at least 3:1 against their background (checked by the contrast script over the new tokens).
- AC-114: The beam to the code panel still shows only while editing (extends AC-5; checked by test on the scene mapping).
- AC-115: With six crabs animating, scene frame time stays within the existing budget on the owner's machine (checked by a recorded perf note in `docs/proof/`, because this is shader and WASM behaviour).
- AC-116: A real-app screenshot of a live session shows at least three different activity kinds at once with matching DOM labels (checked by screenshot in `docs/proof/`).

## Questions for the owner
- Wide view: confirm the 840px stacking breakpoint, and that 900px stays two columns with a wrapping lane.
- Approval date format: dd/mm/yyyy as in the concept, or ISO (2026-12-02)?
- Dialog initial focus is on Cancel (safe default). Confirm, or put it on the plan text for reading first.
