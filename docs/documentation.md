# rgspice — documentation

`rgspice` is a Rust port of **ngspice**, the SPICE analog circuit simulator.
The C reference implementation (ngspice **version 47+**) lives in
`ngspice-ngspice/` and is **read-only**. All project knowledge lives in this
directory; facts about the simulation core are split across `reference/`, not
held here.

## Current state

- The port plan is committed: staged S1–S6 (MVP) + T1–T5 (tube tail),
  crate split, solver and ground decisions — see `porting-plan.md`.
- S1 (linear `.op`, R/C/L/V/I) is done: spec in
  `netlist-subset.md`, implementation in `rgspice-core` + `rgspice-sim`
  (workspace at repo root); the full S1 test suite passes (64 tests green).
- S2 (nonlinear `.op`: diode level 1, BJT npn/pnp, voltage-controlled
  switch, Newton + gmin/source-stepping ladder) is done: the contract is
  fully specified in `netlist-subset.md` ("S2 — …"), mirrored in `spec.md`
  and `porting-plan.md` (status `done`).
- T1a (controlled sources `H`/`E`/`G`/`F` + `.param` simple form) is done,
  pulled before S3 (companion-project need — tube-stage `.op` models): the
  contract is specified in `netlist-subset.md` ("T1a — …"), mirrored in
  `spec.md` and `porting-plan.md` (status `done`).
- T1b (subcircuits: `.subckt`/`.ends`, `X` instances, formal/instance
  parameters, parse-time flattening with refdes-chain naming and
  per-instance model rename) is done: the contract is specified in
  `netlist-subset.md` ("T1b — subcircuits"), mirrored in `spec.md` and
  `porting-plan.md` (status `done`); all 30 required test cases pass.
- R8 (JFET support: `J` lines, `.model njf`/`pjf`, level 1 only) is done:
  the contract is specified in `netlist-subset.md` ("R8 — …"); the
  Sydney-University channel equations, gate diodes, rd/rs prime nodes,
  temperature resolution and the C init protocol are ported; all 22
  required test cases pass.
- R10 (multi-error collection at the parse level) is done: the opt-in
  `simulate_collect` collects all parse errors (deck line order, dedup by
  `(message, line)`, cap 50) instead of failing fast; the fail-fast
  `simulate` is unchanged; solver errors stay single-error. Contract:
  `netlist-subset.md` "R10 — Multi-error collection at the parse level".
- R22 (`.tran` progress callback) is done: the opt-in
  `simulate_with_progress(input, &mut dyn FnMut(TranProgress))` emits a
  first sample at t = 0 and then one per ≥1 % of `Tstop` simulated-time
  advance (≤101 samples; `.op` never fires; no cancellation by design —
  R23, open). Contract: `netlist-subset.md` "R22 — `.tran` progress
  callback"; mirrored in `spec.md` (Public API).
- S3 (`.tran` transient analysis) is **specified, implementation pending**:
  the full contract is in `netlist-subset.md` ("S3 — …" sections) —
  trapezoidal integration order 1/2 (order 1 = backward Euler, no separate
  BE method in C) or BDF corrector via `.options method=gear` (R20; the
  damping scheme for stiff inductive kickback), automatic step control with
  truncation-error estimation (`chgtol`/`trtol` live, `itl4`/`maxord`
  added), `.ic` initial conditions,
  source functions evaluated at the current time, C/L companion models with
  first-step history from the op solution (without `uic`) or `ic=`/`.ic`
  (with `uic`), shared time axis in `SimulationResult`, and the divergences
  D1–D8. Mirrored in `spec.md` and `porting-plan.md` (S3 status `pending`
  until the code lands). The stale PULSE argument label (7th arg is the
  period `Per`, 8th the pulse count `N` — verified via `vsrcload.c:130-132`
  and `ngspice.txt:1252`) is corrected in "Functional sources (t=0
  evaluation)" without changing any t=0 result.

## Documentation map

| File | Content |
| --- | --- |
| `porting-plan.md` | Stage plan (S1–S6, T1–T5), crate split, divergences, status — the source of truth for stage scope |
| `netlist-subset.md` | Per-stage netlist contract: S1 + S2 grammar, model/device semantics, solver protocol, stamp/sign conventions, options, output, errors, required test cases |
| `spec.md` | **Consumer-facing integration spec** for external projects using `rgspice-sim`: dependency, public API, netlist language (S1–S2), output, errors, WASM plan. Always kept in sync (rule in `AGENTS.md`) |
| `reference/overview.md` | What ngspice is, lineage, capability summary |
| `reference/repository-layout.md` | Directory and file map of the C reference with roles |
| `reference/architecture.md` | Layering, core abstractions, per-run pipeline, analysis contract |
| `reference/devicemodels.md` | Device model families and where their code lives |
| `reference/analyses.md` | Catalog of analyses and the files implementing them |
| `reference/extensions.md` | CIDER, X-SPICE, OSDI — optional extensions in the reference |

## Required test cases

- **S1 (linear `.op`)**: table in `netlist-subset.md`, section
  "S1 — required test cases" (25 hand-computed cases).
- **S2 (nonlinear `.op`)**: table in `netlist-subset.md`, section
  "S2 — required test cases" (5 hand-computed cases; all 66 S1 tests stay
  green).
- **T1a (controlled sources + `.param`)**: table in `netlist-subset.md`,
  section "T1a — required test cases" (25 hand-computed cases).
- **T1b (subcircuits)**: table in `netlist-subset.md`, section
  "T1b — required test cases" (30 hand-computed cases).
- **Includes (`.include`/`.inc`/`.lib`)**: table in `netlist-subset.md`,
  section "Includes — required test cases" (5 cases, R4).
- **Built-in expression parameters (R6 addendum)**: cases 9–12 in
  `netlist-subset.md`, section "R6 — required test cases".
- **R8 (JFET)**: table in `netlist-subset.md`, section
  "R8 — required test cases" (22 hand-computed cases).
- **R10 (multi-error collection)**: table in `netlist-subset.md`, section
  "R10 — required test cases" (7 cases, `collect_*`).
- **R11 (`K` mutual inductances)**: table in `netlist-subset.md`, section
  "R11 — required test cases" (11 cases, `mutual_*`).
- **S3 (`.tran` transient)**: table in `netlist-subset.md`, section
  "S3 — required test cases" (20 cases, `tran_*`; tests land with the S3
  implementation).
- Later stages: added to `netlist-subset.md` as each stage is specified.

The C reference's own regression suite (`ngspice-ngspice/tests/`, read-only)
is the catalog of expected behavior per device family, plus netlists under
`ngspice-ngspice/examples/` as realistic fixtures. Rust tests live in
`tests/` (Rust side) and in `#[cfg(test)]` modules; see "Testing" in
`AGENTS.md`.

## Changelog

- 2026-12-11 — R24 verdict (docs only, no code change): the corrected
  C baseline (nine mid-number resistors normalized: 1k5→1500, 2k7→2700,
  4k7→4700) **completes** the Lumex deck: Tstop=0.29 in 8.79 s,
  Tstop=5 in 64.33 s wall — at/below the LTspice band (~68–85 s). Op
  point matches rgspice exactly (90 nodes, max |diff| 0.000482 V);
  trajectories are on the **same limit-cycle attractor** (v9_p
  13.45↔627.40 C vs 13.99↔627.12 R, both 1 kHz drive-locked; point-wise
  diffs are phase drift, RMS 0.35–0.86 % of swing). Per the R24 decision
  rule → the fix is C-faithful transient-robustness work (step control /
  rejection / overflow: C `cktterr.c`/`dctran.c`/`niiter.c` vs rgspice
  `tran.rs`/`solver.rs`); candidate approach 5 (automatic gear/BE
  fallback) is not needed. `open-tasks.md` R24: new "Verdict" section,
  "First cheap step" marked done.
- 2026-12-11 — R24 baseline investigation (docs only, no code change):
  root cause of the C-vs-rgspice divergence confirmed in
  `open-tasks.md` R24 (new "C-baseline status" section + repro pitfall):
  ngspice's default parser drops the trailing digit of mid-number
  suffixes (`1k5` = 1000 — `INPevaluate` has no post-multiplier digit
  handling; only `newcompat.lt` selects `INPevaluateRKM_R` = 1500,
  `inp2r.c:81-85`, `inpeval.c:209`), while rgspice/LTspice parse
  `1k5` = 1500. The fixture's nine mid-number resistors (supply chain +
  cathode biases) → the earlier ngspice runs simulated a different
  circuit (op: 19/90 nodes |diff| > 0.5 V, KCL-verified) → those
  "ngspice completes" baselines are invalid. No rgspice change (the
  semantics are the documented R13/R14 user decisions). The C baseline
  deck must normalize the nine values (1k5→1500, 2k7→2700, 4k7→4700)
  before comparison; R20's LTspice baselines stay valid (correct
  circuit).
- 2026-12-11 — R24 recorded (open): the Lumex deck must complete
  `.tran` with default options like LTspice (user request via
  webspice). New fixture `rgspice-core/tests/fixtures/lumex-bench.net`
  (Lumex deck with models inlined, driven layout, no `.tran` line —
  consumers append it). `open-tasks.md`: R24 entry + suggested-ordering
  item 18.
- 2026-12-11 — Title line: the first deck line is the title (LTspice/ngspice
  convention, `inpcom.c` "skip title line"). `logical_lines` skips line 1
  unless it starts with `.`: a plain-text or `*`-comment title is dropped,
  and a device on line 1 is **not simulated** (verified against LTspice:
  `V1 1 0 5` on line 1 → `Circuit: V1 1 0 5`, v(1)=0). A dot-first deck
  keeps working (lenient rgspice extension — LTspice drops `.op` on line 1
  and reports "No analysis request found"). The first line does not set
  `title` (only the `.title` directive does). 12 tests updated for
  device-first decks; new test `title_line_first_line`.
  `netlist-subset.md`: grammar bullet + `.title` row + test row 26;
  `spec.md`: grammar bullet + `.title` row.
- 2026-12-11 — R20 resolution corrected: the Lumex trap collapse is a
  solver limitation on a **physical, drive-locked limit cycle**, not
  numerical drift. The earlier „LTspice shows the circuit static"
  reference ran the reconstruction deck with V1 on line 1 — LTspice
  treats line 1 as the title, so that run was **undriven** while rgspice
  simulated it driven (invalid comparison; the title-line fix above
  removes the class of mismatch). On a properly driven deck (title line
  1, `V1 IN 0 SINE(0 50m 1k)` line 2 — the real webspice layout) LTspice
  shows the same limit cycle: v(50) 10.2 ↔ 631.4 V, AVG 316.9, full 1.0 s
  in 14.6 s with 31 % step rejections. `method=gear trtol=1` and
  `maxord=1` (BE) complete in the LTspice range; plain trap collapses —
  including `trtol=1` post-fix (367 s wall) and `xmu` theta damping —
  and so does every tested step-control lever. `open-tasks.md` R20:
  Resolution, trajectory check and trap-robustness bullets corrected;
  `netlist-subset.md`: test row 27 corrected.
- 2026-12-11 — R20: `.options xmu` (trapezoidal damping coefficient,
  default 0.5) — trap order 2 becomes the theta method
  `q_k − q_{k−1} = h·[(1−xmu)·i_k + xmu·i_{k−1}]`
  (`ag = [1/(h·(1−xmu)), xmu/(1−xmu)]`, `nicomcof.c:42-45`): `xmu = 0`
  is backward Euler, `xmu < 0.5` damps the stiff current ringing the
  non-dissipative trapezoid preserves (C comment `cktntask.c:116-121`).
  Trap order 2 only — GEAR and order 1 ignore `xmu`. Recorded divergence:
  C accepts any real value but `xmu >= 1` divides by zero
  (`nicomcof.c:43-44`); rgspice rejects it with `xmu must be < 1`.
  `netlist-subset.md`: options row + `xmu` bullet + coefficients + test
  row 28; `spec.md`: `.tran` options paragraph. New tests
  `tran_xmu_damps_stiff_ringing`, `xmu_rejects_values_at_or_above_one`.
- 2026-12-11 — R20 (stiff-deck half): `Rser` on `L` lines now applies in
  `.tran` — the companion conductance becomes `ag[0]·L + Rser` (`veq`
  unchanged), identical to an explicit series resistor (the LTspice
  model; extends the R15 `.op`-only handling). Root cause of the Lumex
  `.tran` collapse: at k=1 the push-pull differential mode (i1 = −i2)
  sees `L − M = 0` inductance; without the winding resistance the MNA
  matrix is near-singular → growing error → two-strikes `timestep too
  small`. Bisection on the reduced pair deck: k=1 with `Rser` ignored
  collapses in rgspice but is stable in LTspice; k=1 with explicit 10 Ω
  series resistors is stable in rgspice; k=0.999 is stable either way.
  The K-stamp itself was audited C-faithful (no change needed).
  `netlist-subset.md`: R15 scope extension + "S1 — MNA stamps" +
  "S3 — integration" + test row 9; `spec.md`: `L` row synced;
  `open-tasks.md`: R20 → done. New test
  `rser_tran_matches_explicit_series`.
- 2026-12-11 — R20: `.options method=gear` (GEAR/BDF integration) for
  `.tran` — the damping scheme for the stiff Lumex tube-amp deck (plain
  trap rings on the 1600 H output-transformer windings → ~1.6 kV
  kickback → Newton fails at every step → two-strikes `timestep too
  small`; LTspice's "modified trap" turned out to be pure output
  post-processing and cannot fix a simulation-level collapse — research
  recorded in `open-tasks.md` R20). Native verification: gear alone
  delays the Lumex collapse (0.2924 → 0.4839 s); `method=gear trtol=1`
  completes the run (the contemporaneous „diverges from the physical
  reference" verdict is retracted — its LTspice reference was undriven,
  see the R20-correction entry above). C-faithful port:
  `method` option
  (`cktsopt.c:141-146`, default trap), GEAR corrector coefficients
  (`NIcomCof` BDF matrix build + LU, `nicomcof.c:52-116`), GEAR
  integration `ccap = Σ ag[i]·states[i][q]` (`niinteg.c:42-64`), GEAR
  truncation `gearCoeff[order−1]` + order roots (`cktterr.c:60-76`).
  Order 1 reduces to backward Euler (= trap order 1); the order-raise
  path reaches order 2 at most (BDF2, L-stable). `netlist-subset.md`:
  `method` option row + GEAR design in "S3 — `.options` additions",
  "S3 — integration", "S3 — truncation error control" + test rows 26–27;
  `spec.md` synced; `open-tasks.md`: R20 → done. New tests
  `tran_gear_order2_matches_bdf2`, `tran_gear_damps_stiff_ringing`.
- 2026-12-11 — R22: `.tran` progress callback. New public API
  `simulate_with_progress(input, progress: &mut dyn FnMut(TranProgress))`
  (rgspice-core + rgspice-sim re-export): the callback fires once at
  t = 0 (so the consumer learns `Tstop` before the first step) and then
  throttled to ≥1 % of `Tstop` simulated-time advance; `TranProgress`
  carries `time`/`tstop`/`points` (dumps so far). `.op` runs never fire;
  the callback cannot cancel the run (step-driven cancellation API
  recorded as R23, open). `netlist-subset.md`: new "R22 — `.tran`
  progress callback" section + 4 required test cases; `spec.md`: Public
  API synced; `open-tasks.md`: R22 (done) + R23 (open). New tests
  `tran_progress_monotonic_bounded`, `tran_progress_op_never_fires`,
  `tran_progress_parse_error_no_call`, `tran_progress_error_mid_run`.
- 2026-12-11 — R21: `K` mutual inductances are now stamped in `.tran`.
  Multi-inductor `K` lines expand pairwise at `.tran` run build (C
  `inpcom.c:7124-7161`), each pair getting `M = k·√(|Li·Lj|)` (C
  `muttemp.c:56`); every `.tran` load stamps the off-diagonals
  `A[br1][br2] −= M·ag[0]` (C `indload.c:80-81`) and seeds the fluxes with
  the partner's previous-iterate current, `flux_i += M·rhs_old[br_j]` (C
  `indload.c:71-77`). `.op` and the pre-tran op stay stamp-free (C
  `CKTag[0]` = 0 there). Transformer decks (Lumex `K1 L1 L2 L5 1`) no
  longer simulate decoupled. `netlist-subset.md`: new "S3 — mutual
  inductance (`K`) stamp" + R11/R16 updates + test-table rows 23–25;
  `open-tasks.md`: R21 entry; `spec.md`: the `K` row synced. New tests
  `tran_mutual_series_rl_analytic` (#23), `tran_mutual_multi_line_pairwise`
  (#24), `tran_mutual_couples_secondary` (#25).
- 2026-12-11 — R20 root-cause fix: expression-evaluation errors during
  `.tran` are no longer sticky. A failed `f`-evaluation (e.g. `LOG`
  leaving its domain on a Newton iterate) used to poison every later
  `niiter` of the run (instant `Singular`), so the trial loop shrank
  `delta` until the two-strikes rule fired the misleading `timestep too
  small`. C carries no such state (`niiter.c:74-84` returns the load
  error; `dctran.c:806-834` retries from the accepted state), so the
  `.tran` trial loop now clears `eval_error` before every trial —
  transient domain crossings recover with a smaller step; only a
  persistent breakdown reaches the two-strikes rule. The pre-tran op
  and the `.op` chain still report the evaluation error directly.
  `netlist-subset.md`: "S3 — step control" item 8 extended + test-table
  row 22; `open-tasks.md`: R20 root cause recorded (Lumex end-to-end
  verification pending — fixture not in the repo). New test
  `tran_expr_domain_error_recovers` (#22).
- 2026-12-11 — R19 option (a): `.tran` accepts `Tstep = 0` as
  „not specified" (LTspice compat), substituted with the internal
  default `Tstop/1000`; negative `Tstep` still errors with the unchanged
  message. `netlist-subset.md`: "S3 — grammar and validation" row split
  (`Tstep < 0` / `Tstep = 0`) + new divergence D10 + test-table rows
  11/21; `spec.md`: both `.tran` rows synced. New test
  `tran_tstep_zero_default` (#21); the zero case of
  `tran_validation_errors` replaced by a negative-Tstep case.
- 2026-12-10 — S3 implementation landed (`.tran` transient analysis):
  new `rgspice-core/src/nonlinear/tran.rs` — the C/L state ring with
  per-timepoint rotation, trapezoidal companion models (order 1/2),
  automatic step control with truncation estimation (`CKTterr`/
  `CKTtrunc`), `.ic` seeding (op pinning without `uic`, CAPgetic with
  `uic`), source functions evaluated at the current time, the
  nextTime/trial loop with the breakpoint path and the two-strikes
  `Timestep too small`, and the `niiter` protocol (per-trial FLOAT
  phase, `itl4` limit). `op.rs` refactored for the shared report:
  `SimulationResult::times` (shared time axis), the `PointData`
  per-snapshot payload and `build_waves` over the time axis; the `.op`
  results stay byte-identical. `nonlinear/circuit.rs`/`solver.rs`:
  `TranRun` run state and the shared `restamp_all` terminal re-stamp.
  `porting-plan.md`: S3 status → `done`, S3 divergence summary added.
  20 required tests in `rgspice-core/src/tests/tran.rs`.
- 2026-12-08 — S3 contract corrections after a deep C re-verification
  (no code change yet): `netlist-subset.md` "S3 — step control" — the
  equalising step is `time + 1.9·delta > breaks[0]` → `delta =
  (breaks[0] − time)/2` with no `breaks[1]`/`minBreak`/`saveDelta`
  guards (`dctran.c:622-628`; the XSPICE variant is dead); the stale
  breakpoint throwout happens after each accepted timepoint
  (`dctran.c:456-457`), not at `:651-662` (XSPICE-only); there is no
  separate tstop force — tstop is the last breakpoint, hit via the
  breakpoint cut. "S3 — truncation error control": `CKTterr` divided
  differences span `states[0]…states[order+1]` inclusive (order 1 → 3
  buffers, order 2 → 4, `cktterr.c:44-59`). New recorded simplification
  in "S3 — first-step history": every step after the first enters C in
  `MODEINITPRED` whose first iteration is only a Newton-start heuristic
  (`niiter.c:446-447` switches to FLOAT); rgspice runs pure FLOAT Newton
  per step and reproduces only the `MODEINITTRAN` first-step seeding via
  an `init_tran` flag. `.ic` sections: device `ic=` on `R`/`C`/`L` is not
  parsed by rgspice (parser rejects `=`-parameters) — under `uic` every
  capacitor takes the CAPgetic path, every inductor starts at 0 A.
- 2026-12-08 — S3 contract specified (`.tran` transient analysis; no code
  change yet): full "S3 — …" sections in `netlist-subset.md` — grammar +
  validation (`transetp.c` exact messages), `.ic` (op pinning without
  `uic`, CAPgetic/`ic=` seeding with `uic`, `cktload.c`/`cktic.c`),
  `.options` additions (`itl4` 100, `maxord` 2 clamp [1,6]; `chgtol`/
  `trtol` become live; `xmu` fixed 0.5, `method`/`newtrunc` out of scope),
  source functions at the current time (all six formulas from
  `vsrcload.c:97-378`, C simulation-constant defaults; in `.tran` the
  function wins over `DC`), companion models + state rotation
  (`dctran.c:742-746`, `niinteg.c`, `nicomcof.c`: order 1 = backward
  Euler `ag = {1/h, −1/h}`, order 2 = one-step trapezoidal — ngspice has
  no separate BE method), first-step history resolved (non-uic: op
  solution via `rhsOld`, seeded in the first `MODEINITTRAN` Newton
  iteration and frozen by `niiter.c:442-445`; uic: `CAPinitCond`/`ic=`),
  step control (constants from `dctran.c`/`traninit.c`), truncation
  control (`cktterr.c`/`ckttrunc.c`, `newdelta > 0.9·delta` accept,
  5 %-gain order raise, two-strikes `Timestep too small`), output (shared
  `times` axis, t=0 dump rule, `tstart` gates output only), divergences
  D1–D8, and 20 required test cases. **PULSE correction**: the 7th
  argument is the period `Per`, the 8th the pulse count `N` — verified via
  `vsrcload.c:130-132` (`coeffs[6]` → PER), `ngspice.txt:1252` and the
  fixture `tests/regression/model/bjt-qco-1.cir:12`; the stale C comment
  at `vsrcload.c:150` is not followed (divergence D6). The S2 doc label
  `PULSE(... [Pw] [N])` corrected to `[Pw] [Per] [N]` (t=0 results
  unaffected). Mirrored in `spec.md` (scope, `times` field, `.tran`/`.ic`
  statement rows, options, errors) and `porting-plan.md` (S3 row: wrong C
  refs `cktran.c`/`trantran.c` replaced by the real handlers; BE
  clarification). S3 status flips to `done` only when the code lands.
- 2026-12-08 — R14 `a`-suffix decision closed (user decision): status
  quo — `a`/`A` stay out of the suffix table, `1a` = 1 (LTspice-faithful,
  via the R13 letter-tail rule); the C behavior (`a` = 1e-18,
  `inpeval.c:172-175`) is accepted as a divergence and recorded in
  `netlist-subset.md` "Numeric values". No code change; `open-tasks.md`
  R14 "Related observation" and `netlist-subset.md` updated from open
  decision to recorded decision.
- 2026-12-08 — `off` audit for JFET and switch (R9 follow-up (b)).
  JFET `off` reworked to the diode/BJT pattern (user decision, variant
  B): `vgs = vgd = 0` is forced in the Jct/Fix phases only; FLOAT+off
  runs the normal rhsOld + `dev_pnjlim`/`dev_fetlim` path; the noncon
  guard is now `!(FIX && off)`. Consequence: an off JFET can conduct at
  the solved `.op` (test `jfet_off` updated first as the failing test:
  `i(J1) = 1e-4`). Deliberate divergence from C recorded in
  `netlist-subset.md` "R8 — divergences from C": C's JFET noncon guard
  checks `MODEUIC` instead of `JFEToff` and its off-init never calls
  `DEVpnjlim`, so C's `.op` with an off JFET never converges. Switch
  audit clean (no code change); doc gaps closed: model-level `on`/`off`
  (`def_state`, rgspice superset, first occurrence wins), instance
  fallback to `def_state`, and the neither-flag default (= off branch,
  C calloc-zeroed `SWzero_stateGiven`). BJT audited clean. `open-tasks.md`
  R9 question (b) resolved.
- 2026-12-08 — Task-history references removed from all `.rs` code (comments
  and user-visible strings); history stays in the markdown docs only.
  Dropped `(Rx)`/`(Tx)` markers, "stage S1/S2" wording, decision dates, and
  `open-tasks.md`/`porting-plan.md` pointers from code comments; generic
  `docs/netlist-subset.md` pointers kept. Test functions renamed from
  task-prefixed to domain names (synced with the required-test tables in
  `netlist-subset.md`/`documentation.md`); error messages containing stage
  references renamed (synced with `spec.md`/`netlist-subset.md` and all test
  assertions). Kept intentionally: device names in netlists/waveforms,
  C file:line references, "Phase 1/2" solver comments, the internal
  stage-1/stage-2 grammar-attempt references in `params.rs`/`expressions.rs`,
  and "Row N" test-table row references. No behavior change.
- 2026-12-08 — Mechanical split of the two largest remaining parser files.
  `rgspice-core/src/parser/subcircuits.rs` (~880 lines) →
  `rgspice-core/src/parser/subcircuits/`: `mod.rs` (shared flattening types
  `FormalContext`/`FlatStatement`/`FlatDeck`/`SubcktDefinition`/`Formals`,
  `param_ctx_for`, re-exports — `is_inst_token`/`inst_rename`/`rename_node`
  only under `cfg(test)`, for the `parser/tests.rs` glob import),
  `collect.rs` (structural `.subckt` pass:
  `collect_subckts`, header/formal parsing), `expand.rs` (`Expander`:
  `run`/`expand_x`/`emit_body`, R6 two-phase formal resolution),
  `rename.rs` (T1b renames: `is_inst_token`, `inst_rename`, `rename_node`,
  `rename_device`, expression-node rename).
  `rgspice-core/src/parser/devices.rs` (~870 lines) →
  `rgspice-core/src/parser/devices/`: `mod.rs` (`device` dispatch,
  `value_expression_start`), `linear.rs` (S1 `R`/`C`/`L`/`V`/`I` + R15
  `Rser` + R11/R16 `K`), `nonlinear.rs` (S2/R8 `D`/`Q`/`J`/`S` +
  `inst_rule45`), `controlled.rs` (T1a/R3 `H`/`E`/`G`/`F` +
  `VALUE={expr}`). No behavior, public-API (`parser::parse`/
  `parser::parse_collect` unchanged), netlist-syntax or output change;
  items crossing module boundaries became `pub(crate)`/`pub(super)`
  (`SubcktDefinition`/`FormalContext` fields, `rename_device`, the
  per-family device builders, the `*_INST_RULE4` imports). Full suite
  green, clippy clean.
- 2026-12-08 — Mechanical split of `rgspice-core/src/expression.rs` (~1545
  lines) into `rgspice-core/src/expression/`: `mod.rs` (module doc,
  `PT_FUDGE`/`NEG_INF` constants, `ExpressionError`, shared `error` helper,
  re-exports), `tokenize.rs` (`Token` + `tokenize`), `ast.rs` (`Node`,
  `CmpOp`), `parser.rs` (recursive-descent `Parser` + `parse` entry),
  `funcs.rs` (the C-verified function semantics `pt_divide`…`ustep`,
  `almost_equal_ulps`, `cmp0`, `check_range`), `eval.rs` (`Env`, `eval`,
  `builtin_param`), `differentiate.rs` (`DiffVar`, `differentiate`,
  `differentiate_pow`, `collect_node_refs`) and `tests.rs` (the former inline
  `mod tests`). No behavior, netlist-syntax or output change; the
  crate-internal `expression::…` surface used by `parser`/`nonlinear`/
  `netlist` is unchanged (re-exported from `mod.rs`); items crossing module
  boundaries became `pub(crate)`. Full suite green, clippy clean.
- 2026-12-08 — Mechanical split of `rgspice-core/src/nonlinear.rs` (~2950
  lines) into `rgspice-core/src/nonlinear/`: `mod.rs` (constants, `Phase`,
  `NiResult`, `ExpressionState`/`eval_expression`, `BenchCounters`,
  re-exports), `circuit.rs` (`NonlinearCircuit` struct, `new`,
  `load`/`load_expressions`, state0 helpers), `solver.rs` (Newton iteration:
  `conv_test`, `factorize_and_solve`, `niiter`, gmin/source ladders,
  `solve`, `NonlinearSolution`, `restamped_terminals`), `diode.rs` /
  `bjt.rs` / `jfet.rs` / `switch.rs` (per-device state + stamping, mirroring
  C `dioload.c`/`bjtload.c`/`jfetload.c`/`swload.c`), `limits.rs`
  (`dev_pnjlim`/`dev_fetlim`, C `devsup.c`), `tests.rs` (the former inline
  `mod tests`). No behavior, public-API (`nonlinear::solve` unchanged),
  netlist-syntax or output change; items crossing module boundaries became
  `pub(crate)`/`pub(super)`. Full suite green, clippy clean.
- 2026-12-08 — Mechanical split of `rgspice-core/src/tests.rs` (~3900 lines,
  222 tests) into domain modules under `rgspice-core/src/tests/` — the
  modules follow the circuit-simulators domains, not the historical task
  prefixes (S/T/R): `common.rs` (shared helpers: `close`, `waveform_value`,
  `detail`, `expect_err`, `parsed`, `expect_parse_err`, the `*_of` device/
  model accessors, `nl`, `expect_collect_errs`), `passive.rs` (R/C/L, `K`
  mutual inductances, `Rser`), `sources.rs` (independent, functional and
  controlled sources), `diode.rs`/`bjt.rs`/`jfet.rs`/`switch.rs` (per-device
  parse + solver + error tests), `models.rs` (cross-device `.model` grammar
  tests), `subcircuit.rs` (`.subckt`/`X`, includes, pin currents),
  `parameters.rs` (simple `.param`), `expressions.rs` (`.param` expression
  values, `{param}` substitution, `VALUE={expr}` sources), `linear.rs`
  (linear `.op` path, MNA singularities), `deck.rs` (deck-level statements,
  `.options`, error table, multi-error collection) and `values.rs`
  (numeric/unit tokens). No behavior, public-API, netlist-syntax or output
  change; shared helpers became `pub(super)`, test names gain a module path
  (`tests::<domain>::<name>`, substring filters keep working). Full suite
  green, clippy clean.
- 2026-12-08 — Mechanical module split of `rgspice-core/src/parser.rs`
  (~4700 lines) into `rgspice-core/src/parser/`: `mod.rs` (entry points
  `parse`/`parse_collect`/`parse_impl`, error `Collector`, `Statement`,
  `DevicePrefix`, `ModelLine`, `DotKind`/`LineKind`, the `Tokens` cursor and
  shared helpers), `includes.rs` (text-level `.include`/`.lib` splice),
  `params.rs` (`.param` grammar, value resolution, expression fallback),
  `subcircuits.rs` (structural `.subckt` pass, `X` expansion),
  `models.rs` (`.model` lines, `C_TO_K`), `devices.rs` (device-line dispatch
  and per-type builders), `sources.rs` (source value specs, functional
  sources), `postpass.rs` (`H`/`F` control resolution, mutual inductances),
  `tests.rs` (the former inline `mod tests`). No behavior, public-API
  (`parser::parse`/`parser::parse_collect` unchanged), netlist-syntax or
  output change; items crossing module boundaries became `pub(crate)`. Full
  suite green, clippy clean.
- 2026-12-08 — Mechanical rename of cryptic identifiers (no behavior,
  public-API, netlist-syntax or output change): `expr` → `expression`
  (module/file, `ExprError`→`ExpressionError`, `ExpressionSource`, `ExprState`→
  `ExpressionState`, `Device::Expr`→`Device::Expression`, `eval_expr`→`eval_expression`,
  `load_exprs`→`load_expressions`, `fold_expr_params`→
  `fold_expression_params`, `device_expr`→`device_expression`,
  `rename_expr_nodes`→`rename_expression_nodes`,
  `value_expr_start`→`value_expression_start`, `split_tok`→`split_token`);
  `nlin` → `nonlinear` (module/file, `NlinCircuit`→`NonlinearCircuit`,
  `NlinSolution`→`NonlinearSolution`, `expr_currents`/`expr_terminals`→
  `expression_currents`/`expression_terminals`); `Tok`→`Token`,
  `DevPrefix`→`DevicePrefix`, `Pm`→`ParamContext`, `Stmt`→`Statement`,
  `FlatStmt`→`FlatStatement`, `SubDef`→`SubcktDefinition`,
  `FormalCtx`→`FormalContext`, `lu::solve_u`→`solve_factorized`,
  `diff_pow2`→`differentiate_pow`, `chk`→`check_range`, `err`→`error`,
  `tok`→`token`, `pm`→`param_ctx`, `col`→`collector` (parser.rs only), and
  local `s`→`stmt`/`sol`, `c`→`circuit`, `ex`/`xs`→expression-source/
  state names. C-mirroring names (`dev_pnjlim`, `pt_*`, `gillespie_src`,
  `PT_FUDGE`, …), single-letter matrix variables, the `VALUE={expr}`
  syntax, `<tok>` placeholders and the bench label `expr:` are kept.
- 2026-12-08 — R18 finished: real-Lumex re-measure (the open step from
  the sparse investigation) via `RGSPICE_BENCH_NETLIST` on the 59.5 KB
  `lumex-bench.net` from the webspice generator: wall min **44.9 ms**
  (n = 123, 144 linear solves, load 5 % / expr 45 % / factor 51 %),
  ~97× faster than the pre-optimization 4.34 s baseline and ~20× under
  the "< 1 s" target. Decision recorded: keep dense; KLU stays a future
  option gated on `.tran`/larger circuits hitting the cubic wall.
  No production-code change; `open-tasks.md` R18 marked done.
- 2026-12-08 — R17 follow-up (user decision): the subcircuit pin
  current switches to the exact internal-device-sum formula
  `i(<chain>:<port>) = Σ { I_into_D(n) : D internal to <chain>,
  terminal at the pin net n }` (true in all cases, LTspice semantics;
  identical values wherever each pin net belongs to at most one
  instance). Fixes the shared-pin-net over-attribution (two grounded
  instances previously each got the full net current, pin sum ≠ 0).
  `op.rs` flips the device filter (internal instead of external, no
  sign flip); docs updated (`netlist-subset.md` § "R17" definition +
  caveats, `spec.md`, `open-tasks.md`); `t17_*` values unchanged.
- 2026-12-08 — R17 (subcircuit pin currents, `docs/open-tasks.md` R17):
  `.op` results now append one `i(<chain>:<port>)` waveform per pin of
  every expanded `X` instance (1-based port number, positive **into** the
  subcircuit, after the device currents). Pin current = KCL complement of
  the external-device terminal currents at the pin net; nonlinear (`D`/
  `Q`/`J`) terminal currents come from a re-stamp of the converged state
  (`NonlinearSolution` terminal vectors, gated on `Circuit.instances` so decks
  without subckts keep the previous cost). `Circuit.instances` recorded in
  `expand_x`. Contract in `netlist-subset.md` § "R17" and `spec.md`;
  tests `t17_*` (5). Known limitation (question pending, see § "R17 —
  caveats"): when ≥ 2 instances share a pin net, each instance is
  attributed the full external net current — the per-instance pin sum
  then does not vanish; single-instance-per-net decks are exact.
  Bug fix found by the new tests: `J` lines inside a subckt body were
  never renamed by the expander (`rename_device` lacked the `'j'` case —
  formal node names became fresh floating nodes, the JFET solved as
  off); now renamed like `D`/`Q` (C `translate` default branch +
  `devmodtranslate` `'j'`), incl. body-model references.
- 2026-12-08 — R18 (`.op` solver performance) second step
  (`docs/open-tasks.md` R18): (1) wall-clock regression test
  `bench_regression_synth` in `rgspice-core/src/bench.rs` — ignored like
  the rest of the harness, release-only; asserts the synthetic 48-tube
  wall min stays under a generous budget (default 250 ms, measured
  ~14 ms; override `RGSPICE_BENCH_BUDGET_MS`). Numerical identity stays
  guarded by the exact-value `t3_expr_*`/LU/MNA tests. (2) Reordering/
  sparse-solve investigation (analysis, no code change): scaling
  measurement 12→256 synthetic tubes (n 84→1792) confirms cubic-dominated
  dense LU (wall 0.9 ms → 1979 ms, factor share 74 % → 99 %); reordering
  alone cannot help because `factor` uses full pivoting (fill regardless
  of bandwidth); KLU + fill-reducing ordering is the C-faithful sparse
  path but needs a dependency decision. Recommendation recorded: keep
  dense, re-measure the real Lumex netlist via `RGSPICE_BENCH_NETLIST`
  first. No production-code change.
- 2026-12-07 — R18 (`.op` solver performance, tube circuits) first step
  (`docs/open-tasks.md` R18): profiling of a synthetic 48-tube
  MaxTubes-style circuit (n = 336, release) showed 92 % of the solve in
  `load_expressions` (per-iteration `differentiate` + eval) and 8 % in LU.
  Two per-iteration optimizations, results bit-identical (the exact-value
  `t3_expr_*`/LU/MNA tests guard this): (1) Jacobian cache — derivative
  ASTs are structural, so they are precomputed once per expression in
  `NonlinearCircuit::new` (`ExpressionState::jacs`, `expression::collect_node_refs`);
  skipped unreferenced-node stamps are ±0.0 no-ops. (2) Flat matrix —
  `lu::Dense` (row-major `Vec<f64>`) replaces `Vec<Vec<f64>>` in
  `solve`/`factor`/`refactor`/`solve_factorized`, `mna::System.a` and the `nonlinear`
  matrix fields; `eliminate_step` no longer copies the pivot row
  (`split_at_mut`). New bench harness `rgspice-core/src/bench.rs`
  (ignored tests; `RGSPICE_BENCH_NETLIST` fixture protocol for the
  companion, `RGSPICE_BENCH_TUBES` synthetic generator, `#[cfg(test)]`-only
  `BenchCounters` breakdown). Synthetic 48-tube wall: 182.5 ms → 17.4 ms;
  breakdown now ~93 % LU factor, ~3 % expr, ~4 % load. Dense solver and
  C-faithful convergence defaults unchanged; no public API change.
- 2026-12-07 — GitHub packaging: added `README.md` (English; includes the
  "Based on ngspice" section with the upstream clone instruction) and
  `LICENSE` (BSD-3-Clause, upstream ngspice copyright retained);
  `.gitignore` now excludes `/ngspice-ngspice/` (the read-only C reference
  clone stays local) and `/.idea/`; crate metadata (`license`,
  `repository`, `license-file`) added via `[workspace.package]`;
  `spec.md` "Adding the dependency" now lists the git-dependency mode.
  No code change. Consumption stays GitHub-only (git dependency) for now;
  a future crates.io publish would ship both crates (`rgspice-sim`'s path
  dependency must resolve on the registry) — recorded in `spec.md`.
- 2026-12-06 — R9 done (`docs/open-tasks.md`): `off` diode in `.op` never
  converged (FLOAT phase forced `vd = 0` without `dev_pnjlim`, so `check`
  stayed 1 and the noncon guard fired every pass). C-faithful fix
  (decision (a)): `load_diode` forces `vd = 0` for `off` in Fix only;
  FLOAT+off takes the rhsOld + `dev_pnjlim` path like a normal diode
  (`dioload.c:173-230`); the noncon guard `!(FIX && off)` is unchanged.
  Consequence (C semantics, confirmed by test `diode_off_op`): an off
  diode may conduct at the solved operating point. Off audit for
  JFET/switch (`off=1` divergences) remains a follow-up. Docs:
  `netlist-subset.md` diode sections, S2 test row 7.
- 2026-12-06 — R16 done (`docs/open-tasks.md`): `K` lines with multiple
  inductors (LTspice variable-length syntax). Grammar becomes
  `K<name> <ind1> <ind2> [<ind3> …] <k>` — at least 3 tokens, last token is
  `k` at a value position; `Mutual` stores `inds: Vec<String>` as-is (no
  pairwise expansion — K is validation-only in `.op`, expansion deferred
  with transient); every name validated in the post-pass. Duplicate inductor
  names within one K line rejected (`<name>: duplicate inductor reference
  '<ind>'`), checked after the `k` range check. Unblocks the webspice
  Lumex lines `K1 L1 L2 L5 1` / `K2 L3 L4 L6 1`. Behavior changes vs. R11:
  `K1 L1 L2` → `invalid value 'L2'`, `K1 L1 L2 0.5 extra` →
  `invalid value 'extra'` (last-token rule, `k` parsed before the inductor-count check); fewer than two
   ind names still `not a valid
  device line`. Tests `t16_*` (9), `t11_wrong_token_count` updated. Docs:
  `netlist-subset.md` "R11"/"R16", `spec.md`.
- 2026-12-06 — R15 done (`docs/open-tasks.md`): `Rser=<R>` on `L` lines
  (LTspice ESR). `Element` gains `rser: Option<f64>` (L only); the parser
  accepts `Ln a b <L> Rser=<R>` — key case-insensitive, exactly one
  `=`-token, only as the 4th trailing token, value at a value position
  (T1a substitution), finite and ≥ 0 (`'<name>: Rser value must be >= 0'`;
  `Rser=0` is a no-op). `.op`: stamp variant (user decision, replacing the
  literal split-node mechanism) — one `L` element, branch row
  `v(a) − v(b) = Rser·i` via extra stamp `A[j][j] -= Rser`; mathematically
  identical to L + series R, no generated node. `i(Ln)` unchanged (branch
  current, positive a→b). R/C lines and other `=`-params on `L` keep the
  S1 `unsupported parameter` error; malformed positions → `not a valid
  device line`. No C reference (`ind.c:14-18` — ngspice has no such
  parameter); compatibility feature for the webspice Lumex netlist. Docs:
  `netlist-subset.md` (Devices table, MNA stamps, error table, R15 section
  with test table), `spec.md`. Tests `t15_*` (failing first).
- 2026-12-06 — R13 + R14 done (`docs/open-tasks.md`): value suffixes.
  `suffix_factor` accepts lowercase `g`/`t` (1e9/1e12, C-faithful
  `inpeval.c:144-151`). `parse_value` now ignores a trailing ASCII-letter
  run on values **without** an SI suffix (R13, scope (b): `320V` = 320,
  `5V` = 5, `-320V` = −320; digit tails `320V4` stay errors). Side effects,
  recorded in `netlist-subset.md` "Numeric values": `1e` = 1 (C-faithful,
  empty exponent) and `1a` = 1 (LTspice-faithful; C reads `a` = 1e-18 —
  open decision, R14 related observation). Tests in `value.rs` updated
  (`1e` moves from invalid to valid, `320V4` added); `.param`
  error-class test token `1abc` → `320V4` (`1abc` is now a valid value).
- 2026-12-06 — R12 fixed (`docs/open-tasks.md`): char-boundary-safe prefix
  checks. `is_multiplier` and `value_expression_start` in `parser.rs` sliced the
  token by byte index (`tok[..2]` / `tok[..6]`), which panicked when that
  index fell inside a multi-byte UTF-8 character — reachable because `µ`
  (U+00B5) is a valid value suffix, so LTspice-style `1µ` values crashed
  the parser (`RuntimeError: unreachable` in the webspice WASM build). Both
  now go through a new helper
  `starts_with_prefix_ignore_ascii_case` that compares over `chars()`;
  behavior for ASCII tokens is unchanged (`value=µ` still matches the
  `VALUE=` prefix, the expression body fails later). Tests
  `multiplier_token`/`value_expression_token` extended with non-ASCII cases
  (failing tests first, per repo convention). No contract change.
- 2026-12-05 — R11 done (`docs/open-tasks.md`): `K` mutual inductance
  lines. `netlist.rs` gains `Device::Mutual` (name + two inductor refs +
  `k`; no nodes, no branch); `parser.rs` gains `DevicePrefix::Mutual` +
  `device_mutual` (exactly 3 tokens — a missing `k` is rejected, a recorded
  divergence from C's default-0; `k` at a value position with T1a
  substitution) and the `resolve_mutual` post-pass (forward references
  valid; unknown or non-`L` reference → C wording `mutsetup.c:49-51`);
  `rename_device` gains a `k` arm (inductor refs via `inst_rename`, like
  the `H`/`F` control refs). `.op`: **no stamp** — C-faithful (`indload.c`
  DC shorts; the mutual stamp scales with `CKTag[0]` = 0 in `.op`), so a
  deck with and without `K` gives identical results and no `i(Kn)` waveform
  is emitted. User decision: accepted `k` range **−1 ≤ k ≤ 1, error
  outside** (deliberate divergence from C's warn-only, recorded in
  `netlist-subset.md` "R11 — `K` mutual inductances"). No public API
  change (`Circuit`/`Device` stay crate-internal). Contract:
  `netlist-subset.md` "R11 — …"; `spec.md` synced (device table, prefix
  list, output, errors); tests `t11_*` (11 required cases).
- 2026-12-05 — R10 done (`docs/open-tasks.md`): multi-error collection at
  the parse level via the new opt-in `simulate_collect(input) ->
  std::result::Result<SimulationResult, Vec<Error>>` (core + `rgspice-sim`
  re-export); the fail-fast `simulate` and all its messages/precedence are
  unchanged. `parser.rs` gains a `Collector` threaded through every pass
  (include splice, logical lines, subckt drafts, `.param` finalization,
  `.options`, model/device passes, control resolution): each error site
  returns fast as before or records and recovers (skip the offending line/
  instance; a failed include leaves a 1:1 comment placeholder so line
  numbers stay deck-based). Collected errors are sorted by deck line
  (`None` first), deduplicated by `(message, line)`, capped at 50;
  fail-fast error precedence is relaxed to deck order in collect mode.
  Solver errors stay single-error (one-element `Vec`); no partial circuit
  is exposed on `Err`. `op.rs` splits `simulate` into `parse` + shared
  `solve`. Contract: `netlist-subset.md` "R10 — Multi-error collection at
  the parse level" + `spec.md` ("Public API", "Errors"); tests `t10_*`
  (7 required cases).
- 2026-12-05 — Recorded task R9 in `docs/open-tasks.md` (no code change):
  an `off` diode in `.op` never converges — the FLOAT off path forces
  `vd = 0` without `dev_pnjlim`, so the noncon guard fires in every FLOAT
  pass, while C restricts `off` to the Jct/Fix init (`dioload.c:160-172`,
  FLOAT+off takes the rhsOld/pnjlim path `:206-230`). Latent (no test
  covers an off diode in `.op`); fix approach and the device-wide `off`
  audit recorded as open questions. "Suggested ordering" updated.
- 2026-12-05 — R8 done (`docs/open-tasks.md`): JFET support (`J` lines,
  `.model njf`/`pjf`). `netlist.rs` gains `Jfet`/`JfetModel` (with the
  rule-3 instance defaults `area`/`off`/`ic`/`ic-vds`/`ic-vgs`/`temp`/
  `dtemp`); `parser.rs` gains `parse_model_jfet` (level dispatch — only
  level 1 ported, everything else `jfet model level <n> not supported`)
  and `device_jfet` (leading value = instance area, overriding `area=`;
  instance params case-sensitive, model params case-insensitive); `nonlinear.rs`
  gains `JfetState` with the C-faithful Sydney-University channel
  equations (`jfetload.c:252-326`; the textbook variant is `#ifdef notdef`
  in C and not ported), the temperature formulas (`tSatCur`/`tThreshold`/
  `tBeta`), the gate-diode stamps, the rd/rs prime nodes (aliased to the
  main node when the resistance is 0, matching C pointer aliasing), the
  Jct→Fix→Float init protocol and the `fc > 0.95` clamp warning; `i(Jn) =
  m·cdrain` is reported. Divergences recorded in `netlist-subset.md`
  "R8 — divergences from C" (level dispatch, missing-model error vs C's
  default-model creation, off-device noncon suppression, off-init voltage
  form, Jct→Fix→Float chaining in `.op`, reported current). Contract:
  `netlist-subset.md` "R8 — …"; tests `t8_jfet_*` (22 required cases).
- 2026-12-05 — Functional sources (`SIN`/`SINE`, `PULSE`, `EXP`, `PWL`,
  `SFFM`, `AM`) are evaluated at **t = 0** for `.op` instead of being
  rejected (user decision): explicit `DC <v>` wins (C `vsrcload.c:75-83`),
  otherwise the transient function at `time = 0` (lines 85-91) — SINE →
  `Vo + Va·sin(Phase)` (degrees), PULSE/EXP → first value, SFFM/AM → 0,
  PWL → first value (interpolated for a negative first breakpoint).
  Function names case-insensitive (`vsrc.c:17-23`), ≥ 2 arguments
  (`vsrcpar.c:86-184`), arguments may use `.param`/`{param}` substitution;
  paren-aware token regrouping (`SINE(0 50m 1k)` arrives whitespace-split).
  Divergences recorded in `netlist-subset.md` "Functional sources (t=0
  evaluation)" (defaults C derives from simulation constants). Errors:
  `unknown source function '<name>'`, `source function '<name>' requires
  at least 2 arguments`, `unbalanced parentheses in source value
  '<text>'`. Unblocks LTspice decks with `SINE(...)` source values
  (webspice `Lumex.asc` `V1 SINE(0 50m 1k)` → 0 V in `.op`, as in LTspice).
  Contract: `netlist-subset.md` "Functional sources (t=0 evaluation)" +
  required solver test cases 24–25 (`func_source_t0`, `func_source_dc_wins`)
  + "S1 — errors"; `spec.md` "Functional sources"; parser unit tests
  (`source_value_forms`, `func_*`), `err_functional_source` replaced by
  `err_unknown_source_function`.
- 2026-12-05 — Value tokens: trailing **letters** after a single-character
  SI suffix are ignored as a redundant unit spelling (`10PF` = 10p = 1e-11,
  `100nF` = 100n, `5mA` = 5m) — C-faithful via `INPevaluate`'s scale switch
  `default: break` (`inpeval.c:143-193`), restricted to letters so
  digit/operator/dot tails (`1k*2`, `5k.`, `1k5m`) stay errors; mid-number
  form still wins where it matches (`1k5` = 1.5e3). Multi-character
  `Meg`/`Mil` still must terminate the token; `1Me`/`1Mi` = 1e6 (bare `M` +
  ignored letter tail). Unblocks LTspice decks whose `.model`/`.lib` values
  carry a redundant unit letter (webspice `Lumex.asc` + `MaxTubes.lib`:
  `invalid value '10PF'`). Contract: `netlist-subset.md` "Numeric values"
  + required solver test case 23 (`suffix_trailing_junk`); `spec.md`
  "Numeric values and units"; `value.rs` unit tests (`trailing_suffix`,
  `multi_char_suffix`, `invalid_values`).
- 2026-12-05 — `.model` lines accept the LTspice writing style (R7):
  case-insensitive type tokens (`D`/`NPN`/`PNP`/`SW`) and case-insensitive
  parameter names (rule-4 membership on the lowercased bare name; errors
  still quote the token as written), and `(`/`)` separate tokens on `.model`
  lines only (`D(IS=1N)` → `D`, `IS=1N`; C-faithful via `INPgetTok`,
  `inpgtok.c:28-90`). Values keep their case (`1M` = 1e6); model names,
  instance parameters and instance-line parameter matching stay
  case-sensitive. `global_bjt_models` type check case-insensitive.
  Divergence from C's `strcmp` type matching (user decision, option (a));
  recorded in `netlist-subset.md` "S2 — divergences from C" / `spec.md`;
  required solver test case 6 added.
- 2026-12-05 — Built-in expression parameters (R6 addendum): `gmin`/`temp`/
  `time`/`tnom` resolve to the LTspice defaults (1e-12/27/0/27) as a
  case-insensitive fallback **after** the scope lookup — a user `.param`,
  instance value, or formal default of the same name wins. Applied at both
  resolution points (`expression::eval_inner` `Node::Param` and
  `parser::fold_expression_params`), so `.param` expressions, `VALUE={expr}`
  sources, and solver re-evaluations see them; unknown names keep
  `unknown parameter '<p>' in expression`. Not applied at plain value
  positions (`R1 1 0 {gmin}` stays `invalid value '{gmin}'`). Unblocks the
  webspice `pot`/`pot_log` block bodies (`.param Ra=R*((Val+gmin)/100)`);
  `.options`/`.temp` do not feed the constants (recorded divergence — ngspice's
  built-in identifiers are `time`/`temper`/`hertz` + `e`/`pi`,
  `inpptree.c:1341–1357`/`:187–191`). Contract: `netlist-subset.md`
  "R6 — built-in expression parameters"; tests `t6_builtin_*` (required
  cases 9–12) + `expression.rs` unit tests.
- 2026-12-05 — R6 done (`docs/open-tasks.md`): `.param` expression values.
  Shared helper `param_value(raw, scope, line)`: plain `value_with_params`
  first (unit suffixes stay backward compatible), else `expression::parse` +
  `expression::eval` with a voltage closure that always errors (`V(...)` has no
  circuit context in a `.param`); a parse failure keeps the stage-1
  `invalid value '<tok>'` error, so `1k*2` (no implicit multiplication) is
  rejected rather than mis-reported as an unknown parameter. Top-level
  `.param` table now resolves to a fixed point (any declaration order) with
  `parametric cycle involving '<names>'` (alphabetical, quoted, at the line of
  the first cycle member in deck order); cycles win over value errors.
  `expand_x` formals resolve in two phases — instance overrides/injections
  first, then pending defaults iteratively against globals + overrides +
  resolved formals — so a formal default may reference an instance override or
  a global `.param`. Unknown ref → `unknown parameter '<p>' in expression`.
  S1 grammar extended with the multi-character suffixes `Meg`/`Mil`
  (`inpeval.c:176–190`: `Meg` = 1e6, `Mil` = milli-inches = 2.54e-5), so
  `.param p=1Meg` and the webspice `pot_log` `params: R=1Meg` examples are
  valid; the suffix must directly follow the number and terminate the token
  (`1Meg5`, `1Me`, `1Mi` rejected — stricter than C's lenient gobble). Unit
  suffixes remain unsupported inside expression values (recorded divergence).
  Fixed a cycle-detection bug: the reachability BFS now seeds from an item's
  neighbors (cycle length ≥ 1), so a value error is no longer mis-reported as
  a self-cycle. Contract: `netlist-subset.md` "R6 — `.param` expressions" +
  S1 "Numeric values"; mirrored in `spec.md`; tests `t6_*` (8 required cases
  + the `pot_log` integration case).
- 2026-12-04 — R3 done (`docs/open-tasks.md`): LTspice MaxTubes support —
  `{param}` brace substitution at value positions (same scope order as bare
  names; braces are the only form that can reference a digit-start name;
  unterminated `{` → its own error), plus behavioral `VALUE={expr}` E/G
  sources in the `.op` solver (deliberate LTspice/C divergences, approved).
  Grammar and function semantics C-verified (`inpptree-parser.y`,
  `ptfuncs.c`, `inpptree.c`): ternary loosest, comparisons tighter than
  `==`/`!=`, `^`/`**` = PTpowerH, MaxTubes set (`LOG`/`LN`, `EXP`, `SQRT`,
  `PWR`/`PWRS`/`pow`, `IF`, `V(n)`, `V(n1,n2)`, `pi`/`e`); parameters folded
  at parse time (valueless formal → has-no-value error at the `X` line;
  unknown → `unknown parameter '<p>' in expression`); node references bound
  against the global node set at evaluation; dotted chain names (`x1.e`) are
  a single token (C lexer). MNA: E expr = branch-current unknown with the
  linearized branch row; G expr adds no unknown, RHS `b[n+] −= i0`,
  `b[n−] += i0` (row = currents leaving the node); re-evaluated each NI
  iteration; reported currents: E → branch current (positive n+→n−),
  G → `f` at the solution. `.op` only. Contract: `netlist-subset.md`
  "R3 — ..." sections + `spec.md`; tests `t3_brace_*`, `t3_expr_*`
  (required cases 1–7).
- 2026-12-04 — R4 done (`docs/open-tasks.md`): `.include`/`.inc`/`.lib`
  support. Text-level splice pre-pass in `parse` ahead of `logical_lines`, so
  include errors precede all parse errors; keyword case-insensitive (first
  token lowercased); filename = unquoted token or double-quoted string
  (unterminated quote → `include filename missing`, C-faithful); tokens after
  the filename ignored; `.lib` = plain include without sections. Keep model:
  the include line stays as a one-line comment placeholder
  `* included: <name>`, content inserted after it; error lines refer to the
  combined post-splice deck. Resolution absolute → including-file dir → cwd;
  cycles are errors (C recurses — recorded divergence). Contract in
  `netlist-subset.md` ("Includes (`.include` / `.inc` / `.lib`)"), mirrored in
  `spec.md`; 5 required test cases added (`t1b_include_*`).
- 2026-12-04 — R5 done (`docs/open-tasks.md`): unmatched `X`-instance
  parameters are injected into the instance's parameter scope instead of
  erroring `unknown subcircuit parameter` (LTspice-style, approved divergence
  from C — C discards them silently, `inp_fix_inst_line`,
  `inpcom.c:4187-4231`). Injection is instance-local and beats a global
  `.param`; valueless unmatched tokens behave like valueless formals
  (global fallback, `has no value` error on body reference). Visible in the
  body only via bare-name substitution; `{param}` braces still need R3.
  Error row removed from `netlist-subset.md`/`spec.md`; test rows 16
  (replaced), 28–30 added (30 cases).
- 2026-12-04 — R2 done (`docs/open-tasks.md`): subcircuit-name and formal
  parameter-name rules relaxed to the C rules — any non-empty
  whitespace-free token, no character-class validation (`inp_fix_subckt`,
  `inpcom.c:3762`), so `6N2P-EV`, `12L8GT_180V`, `TR008-12AX7LOV` are valid.
  The `invalid subcircuit name` error is removed (unreachable; C has no such
  error); `invalid subcircuit parameter name` now fires only on an empty
  pname (defensive guard for a `=5` pair token; recorded as divergence).
  `netlist-subset.md` grammar/error/test tables and the `spec.md` error
  table updated; `t1b_bad_param_name` replaced by
  `t1b_digit_start_param_name`, `t1b_maxtubes_style_names` added (27 cases).
- 2026-12-04 — C-reference research for R2/R4/R5 recorded in
  `docs/open-tasks.md` (no code change). R2: ngspice accepts digit-start and
  hyphen subcircuit names (`gettok`, `string.c:391`; `inp_fix_subckt`,
  `inpcom.c:3762`) — rgspice's letter-start rule is stricter than C. R4:
  ngspice `.include` resolves absolute paths as-is and relative paths against
  the including file's directory first (`resolve_input_path`,
  `osdiregistry.c:108`). R5: ngspice silently discards X-instance params that
  match no formal (`inp_fix_inst_line`, `inpcom.c:4187-4231`) and does NOT
  inject them into the subcircuit scope — so MaxTubes.lib's `{MU}`-in-body
  pattern needs LTspice-style injection (a documented divergence) to work.
  Decisions on R2/R4/R5 still pending.
- 2026-12-04 — R1 fixed (`docs/open-tasks.md`): `expand_x` now checks
  subcircuit existence before validating the `X`-line parameter pairs, so an
  instance of an undefined subcircuit that also carries parameters reports
  `unknown subcircuit '<name>'` (root cause) instead of `unknown subcircuit
  parameter '<p>'`. Error messages unchanged; ordering recorded in
  `netlist-subset.md` ("T1b — errors"); new required test 26
  `t1b_unknown_subckt_before_param_error` (failing test first). Full suite
  green.
- 2026-12-04 — T1b implemented: parse-time subcircuit expansion in
  `rgspice-core/src/parser.rs` (single-pass recursion; duplicate-name check
  at the second `.subckt`, name-based parameter binding, instance overrides
  via `pname=value` on the `X` line, body `.model`/`.param` scoped per
  instance, ground never renamed). All 25 required test cases
  (`t1b_*` in `rgspice-core/src/tests.rs`) pass; the full suite (166 tests)
  is green. All expected values are hand-derived (no C toolchain on this
  host). Two contract corrections while writing the tests: row 4 expects
  `v(x9.m)=2.5` (the internal node lives in the `out` body, chain `x9`);
  row 6 uses a series body (`D1 a m md`, `R1 m b 1k`) so the diode actually
  clamps (a parallel `D1 a b md` would sit across the ideal source, no
  clamping); row 7 notes the body device keeps its token (`i(D.x2.D1)`, the
  chain distinguishes instances). Status flipped to `done` in
  `porting-plan.md` and above.
- 2026-12-03 — Specified the T1b contract (subcircuits: `.subckt`/`.ends`,
  `X` instances, formal parameters via inline `pname=value` or the
  `params:` keyword, named instance overrides, parse-time flattening with
  refdes-chain naming `<chain>.<name>`, per-instance model rename
  `<chain>:<name>`, ground never renamed) in `netlist-subset.md` ("T1b —
  subcircuits"), mirrored in `spec.md` and `porting-plan.md` (T1b status
  `in progress`). C semantics traced in `subckt.c` (`doit`/`translate`/
  `settrans`/`gettrans`/`translate_node_name`/`translate_inst_name`/
  `modtranslate`/`devmodtranslate`), `inpcom.c` (pipeline, `inp_fix_subckt`,
  `inp_get_subckt_name`, `inp_get_params`, `inp_fix_inst_line`,
  `subckt_params_to_param`, `inp_reorder_params`) and the numparam layer
  (`nupa_copy`/`nupa_eval`/`nupa_subcktcall`). Deliberate divergences
  recorded: duplicate subcircuit name is an error (C silent), binding is by
  name (C positional in numparams), body `.param` is subcircuit-local (C
  hoists globally), recursion detected directly (C burns `MAXNEST` 21
  passes). Implementation pending.
- 2026-12-03 — T1a complete: controlled dependent sources (`H` ccvs, `E`
  vcvs, `G` vccs, `F` cccs) and `.param` (simple form: `name=value`,
  numeric + unit suffix, `;` pair separator, bare-name substitution at
  value positions, last definition wins) per the `netlist-subset.md`
  "T1a — …" contract. `value.rs` gains `is_param_name`/
  `value_with_params`; the parser is two-pass with a `resolve_controls`
  post-pass (shorted `H`/`E` check, `H`/`F` branch-source lookup with
  forward references); `mna.rs` uses two-phase branch-slot assignment
  (`has_branch`) and the four C-verified stamps; `op.rs` reports the
  `H`/`E` branch currents and the derived `G`/`F` currents; `.param`
  substitution reaches `.options`, `.model`, and instance values. 25 new
  integration tests (138 core + 2 facade green, clippy clean). The
  hand-computed T1a test-table values were re-derived from the C stamps
  and corrected in `netlist-subset.md`: rows 2/3 (G/F sign — the G
  source absorbs its current, the F source injects into node 2), row 4/6
  (H chain — the old values used gain 2k instead of 2), row 24 (nlin H —
  off by a factor 1e3 in `v(3)` and `i(H1)`); row 7 uses `1` (no `H`
  suffix in the S1 value grammar); rows 20/22 netlists corrected
  `1M` → `1k` (the stated diode values only hold with 1k); row 5 now
  uses an `H` line so the forward-reference post-pass is actually
  exercised (an `E` line has node control and no lookup). C cross-checks
  against the ngspice reference remain a follow-up (no C toolchain on
  this host).
- 2026-12-02 — S2 complete: all five required S2 test cases pass
  (103 core + 2 facade tests green, clippy clean, `spec.md` unchanged —
  the public API was already the S2 surface); the S2 status in
  `porting-plan.md` is set to `done`. C cross-checks against the ngspice
  reference remain a follow-up (no C toolchain on this host).
- 2026-12-02 — Implemented S2.4 (voltage-controlled switch) against the
  `netlist-subset.md` contract: `nonlinear.rs` gains `SwitchState` and the
  faithful `.op` load per `swload.c` (JCT/FIX resolution from the
  `on`/`off` flag, FLOAT hysteresis-band state machine with the documented
  `state1 = 0` artifact, `noncon` on FLOAT state changes only, plain
  two-terminal conductance stamp — no rhs, no gmin, control nodes never
  stamped); `gon = 1/ron` else 1.0 S, `goff = 1/roff` else the setup-time
  `gmin` snapshot (model-level, immune to the `new_gmin` ladder); the
  interim switch rejection is removed — every D/Q/S circuit now uses the
  nonlinear solver; `i(Sn) = g·(v(n+) − v(n−))` is reported. Required test
  4 netlist corrected to a grounded control pair (a floating `Vc` makes
  the MNA singular; the gmin ladders would then leave a residual
  `diagGmin` that distorts v(2), C identically) and its off-case
  expectations fixed (v(2) ≈ 10 − 1e-8, |i(S1)| ≈ 1e-11; the previous
  1e-8 / 1e-19 values were a slip). Added the `switch_on_off` required
  test and switch state-machine unit tests. C cross-checks remain a
  follow-up (no C toolchain).
- 2026-12-02 — Implemented S2.3 (BJT npn/pnp) against the
  `netlist-subset.md` contract: `nonlinear.rs` gains `BjtState` (temperature
  setup per `bjttemp.c`: `CKTnomTemp`-based tnom, area/areab/areac scaling,
  SPICE2 leakage compat, `tVcrit`/`tSubVcrit`) and the faithful `.op` load
  per `bjtload.c` (JCT/FIX/FLOAT init protocol, `DEVpnjlim` limiting with
  the `VCRIT_DISABLED = 50` fallback, `CKTgmin` in the junction/leakage/
  substrate terms, junction and leakage currents, base charge with
  Early/roll-off and the `nkf` branches, `.op` currents `cc`/`cb`/`g*`, and
  the full stamp table with the C unguarded-pointer aliasing semantics);
  prime-node collection generalized from one per diode to up to three per
  BJT (`basePrime`/`emitPrime`/`collCX`, netlist order); `i(Qn) = m·cc`
  is reported; the interim rejection is now switch-only (`nonlinear devices
  are not yet supported — stage S2.4`). Added the `bjt_bias` required test
  (hand-computed), reworked the placeholder test, and BJT unit tests (all
  green). C cross-checks remain a follow-up (no C toolchain).
- 2026-12-02 — Implemented S2.2 (diode level 1 + nonlinear solver) against
  the `netlist-subset.md` contract: new `nonlinear.rs` with the faithful C
  `CKTop` ladder (plain `NIiter` pass, `dynamic_gmin` → `new_gmin` or
  `spice3_gmin`, `gillespie_src`/`spice3_src`, final `operating point did
  not converge`), the `NIiter` protocol (JCT→FIX→FLOAT, KLU-style full
  factorization + refactor along the stored permutation, exact-zero
  singularity rule, `CKTnoncon` guard, rhs/rhsOld swap) and the diode
  level-1 model (temperature formulas, breakdown fixed point, `DEVpnjlim`
  limiting with the shifted breakdown form, knee correction, `CKTgmin` in
  the load, `CKTdiagGmin` on every diagonal); `lu.rs` gains
  `Factor`/`factor`/`refactor`/`solve_factorized`; diodes are solved in `.op`, Q/S
  are rejected with the new interim error `nonlinear devices are not yet
  supported — stage S2.3`; diode model `ikf`/`ikr` < `1e-28` is a
  parse-time hard error (C warns on stderr and disables the knee
  correction — error model). Corrected the convergence-test contract after
  re-reading `niconv.c`: prime rows are `SP_VOLTAGE` rows and use `vntol`;
  only branch-current rows use `abstol`. Added the three S2.2 diode tests,
  an `ikf` parse test and LU factorization unit tests (all green). C
  cross-checks remain a follow-up (no C toolchain).
- 2026-12-01 — Implemented S2.1 (data model + two-pass parser) against the
  `netlist-subset.md` contract: S2 data model (`Diode`/`Bjt`/`Switch`
  instances; `DiodeModel`/`BjtModel`/`SwitchModel` with `s2_defaults`);
  two-pass parser (pass 1 collects statements in line order; pass 2a
  validates all `.model` lines — parameter rules 1–5, level dispatch,
  model-line instance defaults — before pass 2b resolves the D/Q/S device
  lines with leading values and instance parameters); all S2 parse error
  strings and the two warn-and-continue warnings. `op.rs` now counts branch
  slots over devices, reports `circuit.warnings`, and rejects nonlinear
  circuits with the interim error `nonlinear devices are not yet supported
  — stage S2.2` (replaced by the S2.2 solver; `spec.md` unchanged, public
  API stable). Added 17 parser tests (85 core + 2 facade, all green) and
  fixed three gate-time bugs: the parameter loops never advanced the token
  cursor (an inline `=value` token re-peeked forever), `not a valid model
  line` quotes missed the type token, and the final BJT `npn`/`pnp` type
  was never written back.
- 2026-12-01 — Corrected the S2 parsing contract in `netlist-subset.md`
  after C verification of the token/flag/integer readers (`inpgtok.c`,
  `inpgval.c`, `inpgmod.c`, `bjtsetup.c`): a numeric token in a D/Q/S node
  position is a node name (C's "ignore a number" applies to the leading
  value after the model); a model-line flag with an attached `=value` has
  the value parsed, validated and discarded (C leaves it as the next token
  — divergence recorded); integer parameters (`subs`, `tlev`, `tlevc`)
  round instead of integrality-checking; `subs` applies the rounded value
  only when exactly ±1, else the type default; new error rows `not a valid
  model line: '<line>'` and `invalid model name '<tok>'`.
- 2026-12-01 — Refined the S2 contract in `netlist-subset.md` after full C
  verification of `cktop.c`, `niiter.c`/`niconv.c`, `dioload.c`, `bjtload.c`,
  `bjtsetup.c`, `swload.c`, `devsup.c` and the DIO/BJT/SW parameter tables:
  `dynamic_gmin` also sets `factor = diagGmin/gtarget` before
  `diagGmin = gtarget` in the `< factor·gtarget` branch; `gillespie_src`
  details (raise cap 0.01, inner gmin ladder with `noncon = 1`, end
  `diagGmin = CKTgmin = gminstart`); diode noncon counts **every** diode in
  JCT iterations (`Check_dio` set before dispatch, `DEVpnjlim` never called
  there); BJT `icheck` starts at 1 so every non-off BJT counts noncon in
  JCT, and `vrci = vbc − vbcx` is recomputed after limiting; BJT `vsub`
  init sign corrected to `ttype·(rhsOld[subst] − rhsOld[substCon])`
  (`bjtload.c:330-332`); switch noncon++ restricted to the FLOAT branch
  (`swload.c:94-97`).
- 2026-12-01 — Specified the S2 contract (nonlinear `.op`: diode level 1,
  BJT npn/pnp, voltage-controlled switch; Newton + gmin/source-stepping
  convergence ladder): full "S2 — …" sections in `netlist-subset.md`
  (model statements, device lines, device semantics, solver protocol,
  options, output, errors, required test cases, divergences from C),
  mirrored in `spec.md` and `porting-plan.md` (S2 scope, handler files,
  status `in progress`); implementation pending.
- 2026-12-01 — Added `spec.md`, the consumer-facing integration spec for
  external projects using `rgspice-sim` (dependency, public API, S1 netlist
  language, output, errors, WASM plan). Added a maintenance rule to
  `AGENTS.md` ("Documentation protocol") that the spec must be kept in sync
  with any public-API / netlist-contract change.
- 2026-12-01 — Recorded the direct-crate consumption path in
  `porting-plan.md` ("Goal", crate table): `rgspice-sim` is depended on
  from the companion Rust project (data-source parser + web frontend) via
  a **path dependency** (local development; no crates.io publication for
  now). Verified by building and running an external test crate against
  `rgspice-sim` from outside the workspace.
- 2026-11-14 — S1 complete: `rgspice-core` + `rgspice-sim` implement the
  full S1 contract in `netlist-subset.md`; all 22 required test cases and
  the error table pass (64 tests green); S1 status set to `done` in
  `porting-plan.md`. The LU singularity test now mirrors the C reference
  — a step is singular when the pivot is below `pivtol` ("Minimum
  acceptable pivot", `cktsopt.c:279`; KLU itself declares a zero pivot
  singular, `klu_kernel.c:499`) — replacing the earlier global-matrix
  relative scale, which falsely flagged solvable small-conductance
  circuits; `pivrel` stays stored but is unused by the full-column-pivoting
  S1 solve (it only tunes KLU's acceptable-pivoting heuristic).
- 2026-11-14 — Committed the port plan (`porting-plan.md`: S1–S6 + T1–T5,
  crates, solver/ground decisions, exclusions) and the S1 contract
  (`netlist-subset.md`: grammar, C-verified stamp/sign conventions, options
  table, output/errors, required test cases). S1 implementation started in
  `rgspice-core` + `rgspice-sim`.
- 2026-11-14 — Initial documentation set: index plus high-level reference
  write-up of the ngspice C sources (overview, layout, architecture, device
  models, analyses, extensions).
