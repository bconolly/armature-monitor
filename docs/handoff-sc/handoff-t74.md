# T74 agent report, condensed 30/12/2026. Agent output, not owner words or approval.

Update after the report: the main session committed everything on sc-t74, with the owner's yes, as 02d7d1a, 3549783, 9f6734d and 9900a1f (HEAD, clean tree, not pushed). web/dist untouched. "Uncommitted" below is out of date.

## Finished
1. Core rules (props.rs): kind shown, one prop per kind, placement, link timing, parent choice. Layout limits crab size by cell_w / FIGURE_SPAN (scene.rs). 17 tests passed.
2. Beam only while editing: a_beam_follows_the_editing_kind_and_nothing_else.
3. T73 poses drawn (bob, squash, shake, blink, gaze, claws), sleepers included, 30 fps cap.
4. Prop pass for all nine shapes: gpu::prop::tests, shader validation, contrast pairs in contrast_tokens.rs.

## Half done: spawn link (AC-57)
Only tests, the LinkAnim struct and the FrameAnim.links field exist. 4 red tests:
- gpu::anim::tests::a_crab_that_wakes_while_another_delegates_is_linked_to_it_for_six_seconds
- gpu::anim::tests::a_parent_that_shows_delegating_late_is_still_linked
- gpu::beam::tests::a_link_is_a_dashed_line_between_the_two_crabs_even_when_still
- gpu::tests::a_spawn_seen_in_the_event_stream_is_linked_to_its_parent_until_it_is_six_seconds_old

Next step:
- gpu/anim.rs: give Clock a `spawn: Option<{at, parent: Option<u64>}>`. In Tracker::update a spawn is a crab that is awake, had no awake_since, is not on the first look (updated_ms was None) and is not key_of(monitor_core::ingest::extract::MAIN_AGENT). Fill the parent from props::parent_of(n, &delegating), retrying on later updates while None. Keep it only while props::link_visible(now - at). sample returns links even under reduced motion, with phase = flow_phase(now, still). The existing doc comment there reads "that has just begun writing starts its beam" (an edit aborted on that mismatch).
- gpu/beam.rs: add pub const MAX_SEGMENTS = 2 * MAX_AGENTS. Share segment building between beams and links. Links use props::link, are always dashed, coloured SPAWN_LINK.
- palette.rs: add pub const SPAWN_LINK and use it in PROP_TOKENS.
- gpu/device.rs: size the beam buffer and cap beam_count with MAX_SEGMENTS, not MAX_AGENTS.

## Not started
Local web rebuild, any look in a real browser (shaders checked only by naga), screenshots (390px, 1440px, reduced motion, greyscale) to target/wt/t74/target/t74-proof/, "How to run it" flow, final full core and client run, /simplify.

## Tests last run
Baseline 828 passed. Before the spawn tests, core and client: 847 run, 846 passed, 1 failed (style_css_holds_no_literal_of_a_token_value), fixed, then only contrast_tokens and style_palette rerun: 17 passed. After the spawn tests, client: 176 run, 172 passed, the 4 above failed. monitor-server never run. fmt, clippy and wasm32 clippy passed before the spawn tests, not rerun.
RED seen: props::tests 7 of 8 failed on stubs, then layout property minimal input w = 100.0, aspect = 3.7199461; beam test Idle left 1 right 0; pose, frame-cap, prop and contrast tests each failed before their code. T31, T73-code-3 and finite-pose property additions passed at once.
Flaky, once each under load: gate::tick linear-time test (3.7 s), redact::visible::tests::many_removals_stay_fast (13.7 s).

## Carried rows (all uncommitted)
Fixed: T31-code-1 (stage bound, scene.rs), T31-sec-1 (endpoints finite), T33-code-4 (shown_kind, EDIT_WINDOW_MS in props.rs), T45-code-1 (accessory::id uses accessory_extra::spec), T73-sec-2 (poses read), T73-sec-3 (drawable falls back to rest pose), T73-code-3 (crabs_with_different_keys_do_not_bob_as_one), T73-sec-1 (frame_due caps the loop; device.rs checked by wasm clippy only). T33-sec-3: satisfied, gpu/beam.txt tracked and unchanged.

## AC-57 finding
Production emits neither a spawn's parent nor its start time. AgentState.parent exists (monitor-core/src/event.rs:31) but Event::Agent, its only carrier, has no emitter in ingest or monitor-server. The extractor only names the subagent from the spawn result (ingest/extract.rs:446-450, name_agent at :335; lines as of c22e795).

## Design decisions to keep
- shown_kind: the activity signal decides the kind; a fresh edit (5 s) counts as editing only when there is no signal.
- Beam shows if and only if the kind is Editing.
- Props sit outside the crab's art square (right; the "z" above), so they cannot cover an accessory.
- Prop colours live once in palette.rs (PROP_TOKENS), generated into the prop shader, mirrored in tokens.css.
- No --stage-bg token: web/style.css writes that colour as a literal and style_palette would fail. Contrast test uses STAGE_BG.
- In tokens.css, no comment directly before a declaration (the test parser drops that token).
- Shared shader helpers are in common.wgsl.

## Owner decisions needed
1. Settled: the work is committed.
2. AC-57: link is inferred (a newly woken non-main crab while exactly one other crab delegates). No link with two delegators or if the child was still awake from an earlier spawn; a resumed agent could be linked wrongly. Alternative: ingest records the Agent tool use to agentId link and sends parent and spawn time on the wire.
3. Mockup departures: searching is a book under a large glass (no art in the mockup); idle has no prop; props have a light rim, since the mockup's ink outline misses 3:1 on the stage (AC-62); link is straight, not curved.
4. web/tokens.css changed, outside the T74 row.
