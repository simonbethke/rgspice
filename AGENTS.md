# AGENTS.md

Working directory: `D:\rust\rgspice`. Project name: `rgspice` (exact spelling).
Use paths relative to the working directory, never absolute paths.

`rgspice` is a Rust port of **ngspice**, the SPICE analog circuit simulator
(derived from SPICE3). The C source of ngspice is the reference we are
re-creating: it lives in `ngspice-ngspice/` and is **read-only** (see below).

All project knowledge (purpose, notes on the ngspice codebase, data model,
porting decisions, test cases) lives in `docs/`. `docs/documentation.md` is the
single source of truth for the current state.

## Documentation protocol (highest priority)
1. At the start of a session, read `docs/documentation.md` fully, once. Do not
   re-read it later in the same session; before changing a section, re-read
   only that section. (Until `docs/` exists, creating it is part of the
   current task.)
2. For every new requirement, changed behavior, new flag, or new constraint:
   update the docs in `docs/` in the same task as the code change.
3. Write the docs change first, then implement against it.
4. If a request contradicts the docs, stop and ask one specific question. Do
   not silently override the docs and do not silently ignore the request.
5. Docs describe the current state only. Record changes in the "Changelog"
   section (one entry per change, concise, newest first), not as history
   inside other sections.
6. Put project facts only in the docs. Put agent rules only in this file.
   Never duplicate content between the two; link by section name instead.
7. A task is not done until the docs match the code. Compare the sections you
   touched with the code before finishing.
8. Do not edit a README unless asked. If a change makes one outdated, say so
   in your summary.
9. `docs/spec.md` is the consumer-facing integration spec for external
   projects depending on `rgspice-sim`. Keep it in sync in the same task as
   any change to: the public API (`rgspice-sim` exports), the supported
   netlist subset (statements, devices, options, units), the result/waveform
   shape or naming, the error model/messages, or the dependency/consumption
   setup. When in doubt, re-read `netlist-subset.md` and the code, then
   update the spec.

## The C reference (`ngspice-ngspice/`)
- Read-only corpus: no editing, formatting, deleting, or restructuring of anything under it.
- It is the ground truth for semantics. When Rust behavior and C behavior
  disagree, the C code wins unless the docs explicitly record a divergence —
  proposing one requires asking first.
- Consult it for: netlist syntax and CLI behavior (`src/ngspice.c`, `src/tclspice.c`),
  device models (`src/spicelib/`), circuit solver and analyses
  (`src/frontend/`, `src/maths/`), shared/parallel infrastructure
  (`src/sharedspice.c`, `src/xspice/`), and the help text (`src/ngspice.txt`).
- `ngspice-ngspice/examples/` and `ngspice-ngspice/tests/` may be used as
  read-only test fixtures for the Rust port.

## Commands (from the repo root)
- Check + lint (includes type checking, use this instead of `cargo check`):
  `cargo clippy --all-targets --message-format=short -q -- -D warnings`
- Build: `cargo build -q`
- Test: `cargo test -q`
- Single test: `cargo test -q <name> -- --nocapture`
- Format: `cargo fmt --all`
- Output rules:
  - Always use the `-q` and `--message-format=short` flags shown above.
  - Fix the first reported error only, then run the command again.
  - Never run the same failing command again without changing something first.

## Workflow
1. Read the docs (once), then the relevant code — Rust first, the C reference
   for semantics. Do not guess APIs. Locate with search first, then read only
   the needed range. Do not re-read unchanged files.
2. Update the docs (see protocol), then make the smallest code change that
   satisfies them.
3. After every change: run the clippy command, and only the tests related to
   the change.
4. Before finishing: full `cargo test -q`, `cargo fmt --all`, clippy clean,
   docs in sync.
5. If a command fails, fix the cause. Never weaken tests or lints.
6. If tools disagree about what exists (read vs. glob vs. shell), verify with
   the shell (`Get-ChildItem`) before concluding a file is missing.
7. No parallel subagents. At most one subagent at a time, used only when it
   helps to keep the main context clean; otherwise do the work directly.

## Todo list
The todo list shown in the UI (`todowrite`) shows the milestones of the current request.
It is a display only; it never replaces the docs or the code state.
1. Create a todo list only for requests with three or more distinct deliverables
   (for example a new module, its docs, and its tests). For questions and small fixes
   do not create one.
2. Create it with `todowrite` before touching any code. At most 3 to 5 entries,
   each a finished milestone.
3. Never add entries for files, functions, edits, single tests, or docs updates.
   Those are sub-steps of a milestone and stay out of the list.
4. Exactly one entry is `in_progress`; all others stay `pending` until it is done.
5. Update the list with `todowrite` only when a milestone starts or is finished
   (code done, docs in sync, clippy clean). Not in between.
6. Call `todowrite` once more before the final answer so every finished entry is
   `completed`.
7. If the plan changes, update the list before continuing.

## Editing
- Change files with targeted edits (replace only the changed lines).
- Never rewrite a whole file to change a few lines. This applies to code and
  to the docs.

## Language
- All repository content is English: code, comments, docs, commit messages,
  user-facing strings. The only exception is localization, which may include
  other languages (e.g. German) where the feature intentionally supports them.
- Talk to the user in the user's language (e.g. German if the user writes in
  German), regardless of the repository language.

## Code rules
Rust:
- No `unsafe`. No `unwrap()` / `expect()` outside tests. Use `?` with the
  crate's `Error` type.
- Code reflects the current state only: never reference development history
  (past tasks, sessions, migrations, or "we changed X from Y" notes) in code,
  comments, or doc comments.
- Validate input before indexing. Return a clear error on bad netlists or
  files; never panic on user input.
- `#[allow(...)]` requires a comment with the reason.
- Public items get `///` doc comments.
- Non-obvious numerics (units, tolerances, convergence rules) that mirror a
  C decision are recorded in the docs, not left to code comments alone.

## Testing
- Rust unit tests next to code in `#[cfg(test)] mod tests`; integration tests
  in `tests/` (Rust side, distinct from the C `ngspice-ngspice/tests/`).
- Prefer small synthetic netlists generated in the test; use the C `examples/`
  and `tests/` nets as read-only fixtures where realistic cases are needed.
- Cover every case listed in the docs section "Required test cases" when
  touching related logic.
- New behavior and bug fixes require a test. For bugs: write the failing test
  first.

## Dependencies
- No new crate dependencies without asking.

## Git and files
- Never commit, push, or switch branches unless asked.
- Do not touch: `target/`, `.git/`, and anything under `ngspice-ngspice/`
  (read-only reference).
- `dist/` is a generated artifact (pack script output, stage S6): never
  hand-edit it; its sources are the pack script plus `docs/dist/` and
  `examples/` (see "Deliverable architecture" in `docs/porting-plan.md`).

## Boundaries
- Ask before: adding dependencies, changing the public API, changing
  documented semantics, or diverging deliberately from the C reference.
- No unrelated refactoring.

## Communication
- Concise: what changed, why, which doc sections were updated.
- If ambiguous, ask one specific question instead of guessing.
- If you could not run or verify something, say so explicitly.
