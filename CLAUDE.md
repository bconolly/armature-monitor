# Harness rules

Built with the "Beyond vibe coding" workflow. The build plan for this project is the source of truth for scope.

## Always
- Quality and security of the code come ahead of prose. Be efficient.
- Interview first, then an approved plan, then code. Write no code until the owner approves the plan.
- Red/green TDD: write a failing test, make it pass, then refactor.
- Write property tests for pure logic, parsers, serialisation and state transitions, beside the example tests: Rust `proptest`, TypeScript and JavaScript `fast-check`. Details are in the `tdd` skill. Skip with a stated reason when a task has no such logic.
- Commits of 400 lines or fewer. Methods under 100 lines.
- Linter on every edit, task tests on every task, all tests when a slice is done. Default Rust stack:
  `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo nextest run --workspace`.
- Logic lives in the domain crate. The API layer only validates and maps.
- Platform, storage and scheduler code sit behind traits (ports and adapters).
- Show proof at each step: test summaries, and screenshots for UI.
- Comment why, not what. No build-process history (review turns, slice ids) in comments.
- DRY: keep one source of truth for each piece of knowledge (a rule, a constant, a check, a parsing or guard step). Do not repeat code: search for an existing helper before writing one and call it, and when the same logic is needed a second time, extract it and call it from both places instead of copying it. Code that is only similar in shape, not in meaning, is not a copy. This covers tests, scripts, prompts and docs too.

## Never (rules, because these can't be taken back)
- Never commit secrets, tokens or `.dev.vars`. Secrets live in platform secrets and CI secrets.
- Never log tokens, API keys or presigned URLs.
- Never post to a real external account from tests. Use fakes.
- Never add a dependency without checking it exists, is maintained and is the intended package.

## Agents (see .claude/agents)
Models are set in each agent's frontmatter.
- `developer` writes all code, test first.
- `code-reviewer` reviews every change. A different model from the developer, capped at three turns.
- `security-reviewer` reviews every change with Cloudflare's security-audit skill (`.claude/skills/security-audit`) in guidance mode.
- `reader` (cheaper model, read-only) reads a long document and returns quoted answers. Never use it for code review or security review.
- `judge` (optional) scores a finished slice against the acceptance criteria.
- Any failed check goes back to the developer. After three review turns, stop and ask the owner before continuing.

## Project
- Name: armature-monitor
- Purpose: Localhost web app that shows a live Claude Code session under the Armature harness: agents, task progress and code edits, for the owner
- Stack: Rust
- Test command: cargo nextest run --workspace
- Lint command: cargo clippy --workspace --all-targets -- -D warnings
- Deploy: local only (localhost tool, not deployed)
- The commands above override the default Rust commands in "Always".

## Review loop
- Any failed check goes back to the techmarine. After three review turns, stop and ask the owner before continuing.
