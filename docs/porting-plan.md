# rgspice — porting plan

Staged plan for porting the ngspice core to Rust. **This file is the single
source of truth for stage scope and status.** Stage-by-stage contracts
(syntax, semantics, output) live in `netlist-subset.md`.

## Goal

A Rust **library** re-creating the ngspice core (netlist parse → MNA
assembly → solve → analyses), with two consumption paths:

1. **Direct crate dependency** — `rgspice-sim` is depended on from other
   Rust projects (the companion project: data-source parser + web frontend).
   Local development uses a **path dependency** in the consumer's
   `Cargo.toml`; no crates.io publication for now. Verified 2026-12-01 by
   building and running an external test crate against `rgspice-sim`.
2. **WASM black box** — a self-contained `dist/` WASM package consumable
   from the browser or a host without a Rust toolchain.

Every stage must ship something usable on its own.

Committed end goal: **analog audio / vacuum-tube circuit simulation**.
ngspice has no vacuum-tube primitive (verified: no `tubetype`/`tube` device
exists), so tubes are modeled as user subcircuits — making **T1 (subcircuits)
mandatory**. The tube goal is scheduled after the MVP, not dropped from it.

The companion project needs controlled sources and `.param` for its
tube-stage `.op` models **before S3**, so **T1a** is pulled ahead of the
MVP-tail ordering (T1a → T1b → S3 → …); see the tail table below.

## Deliverable architecture (crates)

Introduce crates only when a stage needs them (no speculative dependencies):

| Crate | Contents | Introduced |
| --- | --- | --- |
| `rgspice-core` | parser, circuit model, MNA assembly, dense LU solver, analysis drivers. **Zero external dependencies.** | S1 |
| `rgspice-sim` | public API: `simulate()` → structured `Waveform`s (never ngspice log text). **The crate external Rust projects depend on** (path dependency). | S1 |
| `rgspice-api` / `rgspice-wasm` | serde_json + wasm-bindgen bindings. | S5/S6 |
| `dist/` | generated artifact: pack script output with self-contained docs (`README.md`, `API.md`, `NETLIST.md`) and `examples/`. Sources: `docs/dist/`. **Never hand-edited** (rule in `AGENTS.md`). | S6 |

## Output contract

```
simulate(netlist, {analysis}) →
  { title?: string,
    waveforms: [{ name: string, points: number[], values: number[] }],
    warnings: string[] }
```

- Waveforms are structured numbers; exact ngspice log-text matching is a
  **documented non-goal**.
- Naming/sign rules per waveform: `netlist-subset.md` ("Waveforms" section).
- S1–S4 (Rust): analysis is declared in the netlist; `simulate(netlist)`.
- S6 (WASM): the optional `analysis` argument appears
  (`analysis: "op" | "tran" | ...`), so a netlist may omit the analysis line.

## Stages

Status legend: `pending` → `in progress` → `done` (flipped in the same task
as the code landing).

| Stage | Scope | C reference size (main files, lines, measured 2026-11-14) | Status |
| --- | --- | --- | --- |
| **S1** | Linear `.op`: elements R, C, L, V, I; `.options` subset; dense-LU solve; exact linear result; structured output | `resload.c`, `capload.c`, `indload.c`, `vsrcload.c`, `isrcload.c`, `cktop.c`, `niiter.c` | done |
| **S2** | Nonlinear `.op`: diode level 1, BJT level 1 (npn/pnp), voltage-controlled switch — proves Newton + gmin/source stepping (order from `cktop.c`: Newton → gmin → source-stepping, `niiter.c`) | `dioload.c`/`diotemp.c`, `bjtload.c`/`bjttemp.c`, `swload.c` + `cktop.c` Newton/gmin paths | done |
| **S3** | `.tran`: trapezoidal integration (order 2) and backward Euler (= trapezoidal order 1 — ngspice has no separate BE method), or the BDF corrector via `.options method=gear` (R20), auto step control with truncation estimation (`chgtol`/`trtol` live), `.ic` support, source functions at the current time, C/L state integration | `dctran.c` (main loop), `traninit.c`, `transetp.c`, `cktterr.c`/`ckttrunc.c` (truncation), `niinteg.c`/`nicomcof.c` (companion), `capload.c`/`indload.c` MODETRAN paths | done |
| **S4** | `.dc` sweep (source stepping, `dcop.c`) + MOSFET level 3 (`mos3.c`, `spice2.c`) — the canonical tube-era driver stage | `dcop.c`, `mos3load.c`, `mos3dset.c` | pending |
| **S5** | Small-signal: `.ac`, `.tf`, `.pz` | `cktac.c`, `cktmeas.c`-adjacent, `cktpzstr.c` | pending |
| **S6** | `dist/` ships: pack script, `README.md`/`API.md`/`NETLIST.md` (from `docs/dist/`), `examples/basic.mjs`, browser smoke harness | — | pending |

### Post-MVP tail (tube goal)

Ordered; sizes are the main implementation files (measured 2026-11-14,
T1a files re-measured 2026-12-03). **T1a is pulled before S3** (companion
project need, see "Goal"); T1b follows it.

| Stage | Scope | C size | Status |
| --- | --- | --- | --- |
| **T1a** | Controlled sources (`H` ccvs, `E` vcvs, `G` vccs, `F` cccs) + `.param` (simple form: `name=value`, numeric + unit suffix, no expressions) | `ccvsload.c` 43 / `vcvsload.c` 43 / `vccsload.c` 41 / `cccsload.c` 40 (+ `*set.c`/`*ask.c`), `inp2e.c`/`inp2f.c`/`inp2g.c`/`inp2h.c`, `inpdpar.c` 143; numparam simple form only | done |
| **T1b** | Subcircuits (`.subckt`/`.ends`, `X` instances; parse-time flattening, refdes-chain naming, per-instance model rename, named parameter passing) | `subckt.c` 1892 | done |
| **T2** | `.measure` (505) + `.fourier` (322) — required for gain/thd/bias reporting | `measure.c`, `fourier.c` | pending |
| **T3** | `.tran` options: `.tran` setp/init/step control refinements | `transetp.c` 76, `traninit.c` 33, `nininteg.c` 40, `cktdlc.c`-family 107 | pending |
| **T4** | `.noise` analysis | `noisean.c` 450, `noisesp.c` 303, `nsetparm.c` 88 | pending |
| **T5** | Harmonic distortion `.disto` (ngspice REPL "noise"-style distortion command) | `distoan.c` 598, `cktdisto.c` 159 | pending |

## Permanently excluded

RF/MW (quasi-periodic, harmonic balance, load-pull), CIDER, X-SPICE, OSDI,
Tcl/GUI/X11-plotting frontends, modern-MOS zoo (BSIM3/4, HiSIM, bsimsoi) and
legacy MOS generations other than level 3. Revisit only on request.

## Numerics and documented divergences

- **Solver**: dense LU with full partial pivoting. Divergence (allowed by
  scope): ngspice uses KLU sparse factorization (`SMPsolve`, `niiter.c:273`;
  order/`SMPluFac` at `niiter.c:141-192`; KLU declares a step singular on a
  zero pivot, `klu_kernel.c:499`). `pivtol` = "Minimum acceptable pivot",
  `pivrel` = "Minimum acceptable ratio of pivot" (`cktdefs.h:218-219`),
  both passed to KLU. In S1 `pivtol` is the LU singularity threshold
  (`pivot < pivtol` ⇒ singular); `pivrel` is stored but unused by
  full-column-pivoting LU, where it is vacuous (see `netlist-subset.md`).
- **Solver tolerances/Newton**: C defaults verified in `cktntask.c:95-131`
  and `cktinit.c:47-70` — see the options table in `netlist-subset.md`.
- **Ground**: S1 requires a reference node — `0` or the exact lowercase
  alias `gnd` (ngspice auto-replaces `gnd`→`0`, `inpcom.c:2406`, disableable
  via `no_auto_gnd`; rgspice keeps the alias always on). Missing reference →
  clear error (divergence: ngspice can solve against an auto-chosen
  reference).
- **S2 (nonlinear `.op`)**: device semantics and solver are C-verbatim per
  `netlist-subset.md` ("S2 — device semantics", "S2 — solver"); the
  deliberate divergences (eager `.model` validation and hard errors instead
  of warn-and-continue, eager value evaluation, no default D/S model
  fallback, 4-node S grammar with required model, case-sensitive
  type/parameter tokens, `level`/`m` discard on model lines, flag quirk not
  replicated, no numeric-silent branch, diode level ≠ 1 and BJT level 4/9
  (VBIC) / `tlev`/`tlevc ≠ 0` rejected, `m=` on R/C/L/V/I still rejected,
  exact-zero singularity on the nonlinear path, prime-node ordering,
  bypass/OPtran/damping/linesearch/dyngmin not implemented, `ic=` initial
  states ignored in plain `.op`, switch `state1 = 0` artifact in `.op`) are
  listed in `netlist-subset.md`, "S2 — divergences from C".
- **T1a (controlled sources + `.param`)**: stamps and semantics are
  C-verbatim per `netlist-subset.md` ("T1a — …"); the deliberate
  divergences (H-only CCVS, hard error on missing gain, `.param` simple
  form with bare-name substitution, pair-separator leniency, error
  ordering of the two-pass design) are listed there under
  "T1a — divergences from C".
- **S3 (`.tran`)**: the transient kernel follows C (`dctran.c`,
  `niiter.c`, `niinteg.c`, `cktterr.c`/`ckttrunc.c`, C/L companion
  loads) per `netlist-subset.md` ("S3 — …"); the deliberate divergences
  (D1–D9: no nonlinear-device truncation, no PWL repeat, `.tran`
  parameter strictness, per-occurrence SFFM/AM warnings, one analysis
  per netlist, PULSE label fix, validate-only `K`, own
  `Timestep too small` message, deferred source breakpoints) are listed
  there under "S3 — divergences".
- **Divergence rule**: any further deliberate divergence from the C
  reference requires a `docs/` entry first (protocol in `AGENTS.md`).

## Verification strategy

- Linear stages (S1): hand-computed closed-form values in Rust tests
  (list in `netlist-subset.md`, "Required test cases").
- No C toolchain is available in the dev environment; C cross-checks with
  `ngspice-ngspice/tests/` + `examples/` netlists are a **follow-up** and
  must be stated explicitly while unverified.
- "New behavior and bug fixes require tests" applies throughout (`AGENTS.md`).
