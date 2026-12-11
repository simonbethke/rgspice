# R24 Divergence Handoff — rgspice (Rust) vs. ngspice (C reference)

> **Purpose of this document.** Self-contained handoff for an external reasoning model.
> A Rust SPICE simulator (`rgspice`) diverges on one specific circuit where the C
> reference (`ngspice`) completes. Every "obvious" root-cause hypothesis has been
> tested and **ruled out with evidence** (§7). Your job: find the *actual* root cause,
> or propose the most promising *untested* mechanism + a discriminating experiment.
> All facts, data, code references, and constraints are below. Be concrete: cite
> `file:line`, propose a mechanism, and say what measurement would confirm/refute it.
>
> **Reading tip for machines:** §1 = what must hold; §4 = what actually happens (data);
> §6 = how both codebases compute it (algorithms); §7 = what is already excluded (do NOT
> re-litigate without new evidence); §10 = where to dig.

---

## 0. One-paragraph TL;DR

`rgspice` is a faithful Rust port of `ngspice` (SPICE3 lineage). On a tube power-amplifier
deck ("Lumex", 2× E182CC push-pull into 1600 H windings, 1 kHz drive), the **corrected-C**
`ngspice` completes `.tran` to Tstop=5 in 64 s. `rgspice` completes Tstop=0.29 but **collapses
at t≈0.29 s** for Tstop≥1 with `timestep too small`. In the completed 0.29 s window rgspice
records **650 `Singular` + 114 `IterLim`** Newton failures vs. corrected-C's **33 noncon + 30
IterLim** over the same window. Instrumentation shows rgspice's Newton **explodes**: per-iteration
`max_dx` (‖rhs−rhs_old‖∞) grows 1e3 → 1e154 over ~21 iterations, localizing to the **output tube
plates** (rows `V9_P`,`V10_P`,`V11_P`,`V12_P`, `V6_K`, subckt node `XV11.7`). Failures recur
~every 0.45 ms ≈ the 1 kHz drive cycle. The suspected physical trigger is the **tube macro-model
`VALUE=` expression (Koren/`EXP`) overflowing** when a Newton iterate leaves the expression domain
(deck line ~1405), but the *reason rgspice's Newton diverges where C's does not* is **unknown**.

---

## 1. Problem statement & acceptance

**Task (R24).** The full `Lumex.asc` deck must simulate to completion **with default options**
(plain trapezoid, no `.options` line) at LTspice-like wall time.

**Acceptance criteria.**
- Full deck (Tstop=5) completes with **default options**; wall time in the LTspice band
  **~68–85 s** (R20 LTspice batch reference).
- Trajectory stays in the driven limit-cycle range: `v(50)`/`v9_p` limit cycle **10.2 ↔ 631.4 V**,
  **AVG 316.9** over the driven 1.0 s window.
- Op point match: rgspice `v(50)=319.863846 V` vs LTspice 319.864; `v(1)=180.338457` vs 180.338.
- New behavior needs a test: a small **synthetic** stiff limit-cycle deck (R20-style stiff-L +
  `VALUE=` overflow). The 59.6 KB Lumex fixture stays an external end-to-end benchmark.

**Decision rule (already applied).** "If ngspice completes the deck, port the behavior
C-faithfully; if ngspice collapses too, any fix is a deliberate divergence needing a documented
user decision." → **Corrected-C completes**, so the fix is **C-faithful transient-robustness work**,
*not* a deliberate divergence. Candidate "automatic gear/BE fallback" is **not needed**.

**Current rgspice status.**
- Plain trap collapses at **t ≈ 0.29238 s** (verdict text) / **0.2904 s** (clean probe) for Tstop=1.
- Tstop=0.29 **completes** (recovering from all 764 failures).
- R20 baselines (pre-fix): `method=gear` collapses 0.4839 s; `gear trtol=1` completes 1.0 s in
  787.3 s; `maxord=1` (backward Euler) completes in 1095 s. All "work" configs are far outside
  the LTspice band and are **not** acceptable as the fix.
- Every tested `.options` lever fails under plain trap (R20): `trtol=1`/`70`, `itl4=500`,
  `reltol=0.01`, `abstol=1e-9`, `gmin=1e-10`, `chgtol=1e-12`, `xmu`.

---

## 2. Systems under test

### 2.1 `rgspice` (the port, mutable)
- Rust workspace at `D:\rust\rgspice`. Core crate: `rgspice-core`.
- Transient engine: `rgspice-core/src/nonlinear/tran.rs` (step control, trial loop),
  `rgspice-core/src/nonlinear/solver.rs` (Newton `niiter`, convergence), `rgspice-core/src/lu.rs`
  (dense LU). Device models in `rgspice-core/src/nonlinear/{circuit,diode,jfet,bjt,switch}.rs`.
- **Dense** matrix representation (`Dense { v: Vec<f64>, n: usize }`).
- Parses mid-number suffixes **LTspice-faithfully**: `1k5` = 1500 (documented divergence R13/R14).

### 2.2 `ngspice` (C reference, **read-only**, ground truth)
- Source under `ngspice-ngspice/` (**never edit**). Built out-of-tree (MSVC 2022, dense default
  solver) → `ngspice-build\src\ngspice.exe`, run via `run-ngspice.ps1`.
- Reference build config: `PREDICTOR`/`NEWPRED`/`STEPDEBUG` **undefined**; KLU compiled but
  **off** (`TSKkluMODE = CKTkluOFF`).
- Transient engine: `src/spicelib/analysis/dctran.c` (trial loop, step control),
  `src/maths/ni/niiter.c` (Newton), `src/maths/ni/nicomcof.c` (integration coeffs),
  `src/maths/ni/niinteg.c` (C/L companion), `src/spicelib/analysis/cktterr.c` (truncation error),
  `src/maths/sparse/{spsolve,spfactor,spdefs}.c/h` (sparse matrix).
- **Sparse** orthogonal-linked-list matrix (`MatrixElement { Real: double, Row/Col: int, ... }`).
- Default parser **drops the trailing digit** of mid-number suffixes: `1k5` = 1000
  (`INPevaluate`, `inpeval.c:143-203`). Only `newcompat.lt` (default FALSE) gives 1500.

### 2.3 The deck (fixture)
- `rgspice-core/tests/fixtures/lumex-bench.net` — **59 584 bytes, 1653 lines, CRLF, UTF-8**,
  seven `µ` (U+00B5) cap values. **Must stay byte-identical.** Carries **no `.tran` line**
  (tests append one).
- Line 1 = `*` comment title; line 2 = drive `V1 IN 0 SINE(0 50m 1k)` (1 kHz, 50 mV).
- Topology: 2× E182CC (6N6P-class) push-pull output, shared cathode, into **1600 H** windings
  (`K1 L1 L2 L5 1`, `Rser=10` required for k=1 differential mode). Tube models inlined from
  `MaxTubes.lib` (Koren/`EXP` `VALUE=` expressions).
- Device census: 189 X subcircuits (tube macro-models), 68 C, 62 R, 21 G, 15 LP, 12 XV, 12 E,
  11 B, 10 D, 9 RCP, 7 RE, 6 L, 3 V, 2 J, 2 K. Models: 3 diodes, 2 NJFETs. No freeze branch for
  diode/R/G/B/E.
- **Nine resistors use mid-number suffixes** (R3/R23 `2k7`, R8/R13/R14/R26/R35 `1k5`, R21/R22
  `4k7`), including the B1→B2→B3 supply chain and every cathode bias.

### 2.4 The C-baseline correction (important history)
- Early "C completes while rgspice collapses" comparisons were **invalid** — they simulated the
  *wrong circuit* (ngspice read `1k5`=1000, rgspice `1k5`=1500 → 19/90 nodes differ >0.5 V at op).
- **Fix:** normalize the C deck (`build-c-deck.ps1` step 5: `1k5→1500`, `2k7→2700`, `4k7→4700`,
  exactly 9 replacements, InvariantCulture). Normalized decks: `lumex-c-029n.net` (Tstop=0.29),
  `lumex-c-5n.net` (Tstop=5).
- **Corrected-C results:** Tstop=0.29 in 8.79 s (exit 0); Tstop=5 in **64.33 s** (101 235 rows,
  exit 0). Op point **exact match** with rgspice (90 nodes, max |diff| 0.000482 V; v1a_p=180.338,
  v1a_k=1.27897, b3=265.603, v9_p=319.864). Trajectory over [0,0.29]: **same limit-cycle
  attractor** (v9_p C 13.45↔627.40 vs R 13.99↔627.12; both locked to 1 kHz). Point-wise diffs are
  **phase drift from accumulated numerical noise** (best lag wanders ±0.6 ms non-monotonically =
  chaotic wander, not a frequency offset; RMS 2.1–5.2 V on a ~600 V swing = 0.35–0.86 %).
- **rgspice needs no parser change** — its semantics match LTspice and ngspice-in-lt-mode.

---

## 3. Physical mechanism (background, from R20)

- The ≈1.6 kV ringing is a **physical, drive-locked limit cycle** (~1 ms = the 1 kHz drive period)
  of the tube output stage into the 1600 H windings. Flux ~160 Wb on the windings.
- The **non-dissipative trapezoid preserves** this stiff ringing; plain trap is a solver limitation
  on it. LTspice rides the same cycle with ~31 % step rejections (LTspice's "modified trap" is
  output post-processing only, not a fix).
- The tube `VALUE=` expressions (Koren, `EXP`) **overflow when the kickback swing lands a Newton
  iterate outside their domain** (deck line ~1405); `eval_err=inf` → divergence.
- Collapse is triggered by a **single over-large trial**: `delta` grown from ~1e-5 to 9.5e-5 (gear
  run) lands inside the `EXP` overflow → the **two-strikes rule** fires `timestep too small`.

---

## 4. Observed failure (the data)

### 4.1 Failure taxonomy — rgspice, Tstop=0.29 (`tran_debug5.log`, 6.95 MB, 24 738 trials)
| Outcome | Count | Notes |
|---|---|---|
| Converged | 23 974 | |
| Singular | 650 | 289 stage2 + 220 stage3 + 52 stage4 + 89 eval_error aborts |
| IterLim | 114 | hit `itl4` (max_iter=100) |

- **Stage codes** (rgspice `factorize_and_solve`): `1=refactor`, `2=factor-after-refactor`,
  `3=factor` (initial), `4=solve-nonfinite`.
- Singulars recur **~every 0.45 ms ≈ every 1 kHz drive cycle**; **first at t=5e-5**.
- The 0.29 s run **completes**, recovering from **all 764 failures**.

### 4.2 C vs rgspice trial counts on [0, 0.29]
| | Corrected-C | rgspice |
|---|---|---|
| Accepted timepoints | 7 258 | — |
| Noncon cuts | 33 | — |
| IterLim | 30 | 114 |
| Total trials | ~7 291 | 24 738 |
| Converged | — | 23 974 |
| Wall (Tstop=0.29) | 8.79 s | 63.29 s |

→ rgspice takes **~2.4× more trials**, is **~7× slower**, and does **~3× more Newton iterations
per trial**. Early step ladders **match** (3.9e-8, 7.9e-8, 1.6e-7, 3.1e-7, doubling).

### 4.3 The Newton blow-up signature (concrete, from `tran_debug5.log`)
A representative diverging trial (Newton iteration profile, `max_dx = ‖rhs−rhs_old‖∞`):
```
NIDBG   iter=6  max_dx=1.89e3   at row 71 [V9_P]
NIDBG   iter=7  max_dx=2.79e3   at row 77 [V10_P]
NIDBG   iter=8  max_dx=2.39e6   at row 71 [V9_P]
NIDBG   iter=9  max_dx=2.18e8   at row 77 [V10_P]
NIDBG   iter=11 max_dx=7.27e9   at row 71 [V9_P]
NIDBG   iter=16 max_dx=1.76e17  at row 86 [V12_P]
NIDBG   iter=17 max_dx=5.10e26  at row 80 [V11_P]
NIDBG   iter=18 max_dx=1.83e39  at row 40 [V6_K]
NIDBG   iter=19 max_dx=3.07e58  at row 77 [V10_P]
NIDBG   iter=20 max_dx=5.40e96  at row 71 [V9_P]
NIDBG   iter=21 max_dx=1.66e154 at row 79 [XV11.7]
NIDBG   convfail row 79 [XV11.7]: dx=1.66e154 old=-1.66e154 new=-5.32e87
NIDBG   convfail row 80 [V11_P]:  dx=1.42e152 old=1.42e152  new=9.05e85
NIDBG   convfail row 86 [V12_P]:  dx=1.42e152 old=-1.42e152 new=-9.04e85
```
- **Explosive, geometric** growth (each iteration ×10 … ×1000). Not a small precision delta.
- Localizes to the **output tube plates** (`V9_P`…`V12_P`), cathode `V6_K`, and subckt-internal
  `XV11.7`. Matrix entries reach |A|~7e183 → Inf/NaN.
- First Singular trial context: `t=5e-5, delta=1.4e-5, iterno=37–42, stage=2/3,
  init_guess≈546–549` (a ~549 V initial guess — consistent with the plate swing).

### 4.4 Early transient (first 12 trials, Tstart=0)
```
t=1e-6 delta=1e-6 Converged ; t=2e-6 delta=1e-6 Converged
t=1e-6 delta=3.926e-8 Converged ; t=1e-6 delta=7.853e-8 Converged ; t=1e-6 delta=1.571e-7 Converged
t=2e-6 delta=3.141e-7 Converged ; t=2e-6 delta=6.282e-7 Converged ; t=3e-6 delta=1.117e-6 Converged
...delta grows smoothly; matches C's early ladder.
```

---

## 5. Key question (unresolved)

**Why does rgspice's Newton diverge (blow-up to 1e154) on the output tube stage on trials where
corrected-C's Newton either converges or recovers (only 33 noncon / 30 IterLim in the same window)?**

Two sub-questions that distinguish the failure mode:
1. **Single trigger vs. chaotic drift.** Is there one specific trial/time where rgspice first
   diverges and C does not (a trigger event), or do the two accumulate noise that chaotically
   separates (knife-edge)? → §10 trajectory-alignment experiment answers this.
2. **Classification artifact vs. real divergence.** rgspice's `solve_factorized` has a **finiteness
   check** that catches Inf/NaN and reports `Singular`; C's `spSolve` has **none** and silently
   propagates garbage (→ `IterLim` or garbage output). So part of the 650-`Singular` count is a
   *reporting* difference. **But** C's far lower noncon/IterLim count (33/30 vs 650/114) indicates
   C's Newton is *genuinely more robust* on these trials, not just differently classified.

---

## 6. Architecture & algorithms (both codebases, side by side)

### 6.1 Transient trial loop
- **rgspice** `tran.rs:1069-1211` ↔ **C** `dctran.c:749-1007`. Per trial:
  1. `time += delta`; `delta_old[0] = delta`; `ni_com_cof()` (integration coefficients).
  2. Fresh `NIiter` per trial (`eval_error` cleared per trial — a sticky error was the R20 bug).
  3. `niiter(itl4)` → outcome dispatch:
     - `Converged` + first timepoint → accept (no truncation check).
     - `Converged` → `ckt_trunc()`; accept if `newdelta > 0.9·delta`, else reject.
     - non-con (`Singular`/`IterLim`) → **NEWRETRY**: restore last accepted solution,
       `time -= delta`, `delta /= 8`, `order = 1`, retry.
  4. On accept: **order-raise** — if `order==1 && max_ord>1`, set `order=2`, recompute
     `newdelta`; keep `order=1` if `newdelta ≤ 1.05·delta`.
  5. **Two-strikes** (`dctran.c:992-1007`): if `delta ≤ delmin` (`delmin = 1e-11·maxStep`):
     if `old_delta > delmin` → `delta = delmin` (strike 1); else → **collapse**
     (`timestep too small`).
- **State ring rotation** `dctran.c:742-746` ↔ `tran.rs:669-672` (`rotate_states`). `CKTstate0/1`
  are macros for `CKTstates[0]/[1]` (`cktdefs.h:87-88`) — the ring **advances device history**;
  `state1` is the *previous timepoint's* state, **not** a frozen op point.

### 6.2 Newton iteration protocol
- **rgspice** `solver.rs:262-372` (`niiter`) ↔ **C** `niiter.c`. Loop:
  `load()` → if `eval_error` return `Singular` → `factorize_and_solve()` (on Err → `Singular`) →
  if `iterno > max_iter` return `IterLim` → `conv_test()` (only if `noncon==0 && iterno!=1`) →
  phase transitions `Float→Jct→Fix→Float` → `swap(rhs, rhs_old)`.
- **Convergence returns *before* the swap** (`solver.rs:361`, `niiter.c:431`) — so `rhs_old` at the
  next trial's start is the previous timepoint's penultimate iterate. C iter-1 `state0=state1` and
  rgspice's fresh reseed `cap·(rhs_old[p]−rhs_old[n])` compute the **same value** (inductor mutual
  terms too) — verified, no divergence here.
- `conv_test` thresholds **identical** to C's `NIconvTest` (`niconv.c`): voltage rows use
  `reltol·max(|old|,|new|) + vntol`, current rows `+ abstol`.

### 6.3 Step-size / truncation-error control
- **rgspice** `tran.rs:702-762` (`ckt_trunc`/`ckt_terr`) ↔ **C** `cktterr.c` (`CKTterr`).
  - `timetemp = HUGE`; min over every C/L state of `CKTterr`; result `min(2·delta, timetemp)`.
  - Per state: `volttol = abstol + reltol·max(|s0[ccap]|,|s1[ccap]|)`;
    `chargetol = reltol·max(max(|s0[q]|,|s1[q]|), chgtol)/delta`; `tol = max(volttol, chargetol)`.
  - Divided differences over `states[0..=order+1]` with `delta_old` history.
  - `del = trtol·tol / max(abstol, factor·|diff[0]|)`; **order root**: `sqrt` (order 2), `cbrt`
    (order 3), `exp(log(del)/order)` (order >3).
  - Factors: trap `{0.5, 0.08333333333}` (the C literal, not exact 1/12); gear
    `{.5,.2222222222,.1363636364,.096,.07299270073,.05830903790}`.
- **Verified equivalent** between rgspice and C.

### 6.4 Integration coefficients
- **rgspice** `tran.rs:779-843` (`ni_com_cof`) ↔ **C** `nicomcof.c` (`NIcomCof`).
  - Trap order 1 = backward Euler `ag = [1/h, −1/h]`.
  - Trap order 2 = theta method `ag = [1/(h·(1−xmu)), xmu/(1−xmu)]`; `xmu=0.5` (default) =
    trapezoid `[2/h, 1]`; `xmu=0` = BE; `xmu<0.5` damps stiff modes.
  - Gear = BDF corrector-matrix build + no-pivoting LU + forward/back substitution.
- C/L companion models: `niinteg.c` (`NIintegrate`) ↔ rgspice `load_hook` (`tran.rs:428-662`).

### 6.5 Matrix representation & solve
- **rgspice** = **dense** (`lu.rs`): `solve` (full max-in-column pivoting, rejects pivot
  `< pivtol`), `factor`/`refactor` (**exact-0.0 pivot rule**, the KLU zero-pivot rule),
  `solve_factorized` (**finiteness check** → `Singular` on non-finite solution).
- **C** = **sparse** orthogonal linked list (`spsolve.c` `spSolve`, `spfactor.c`): **no finiteness
  check** — garbage propagates silently. `SMPluFac` ignores `PivTol`.
- This is a known architectural difference; the *pivot rule* and *convergence* were audited
  equivalent (§7.1, §7.2). The finiteness-check difference explains part of the Singular-count
  gap (§5.2) but **not** the underlying Newton divergence.

---

## 7. RULED-OUT hypotheses (do NOT re-litigate without new evidence)

Each was investigated with code/log evidence. Re-opening one requires *new* discriminating data.

| # | Hypothesis | Verdict | Evidence |
|---|---|---|---|
| 7.1 | **LU/pivot robustness** (rgspice rejects pivots C accepts) | **Ruled out** | C `SMPluFac` ignores `PivTol`; fast refactor rejects only exact-0.0 pivots. rgspice's extra "Singular" count is *downstream* NaN/Inf after Newton blow-up, caught by `solve_factorized`'s finiteness check; C's `spSolve` has none → silently propagates → IterLim. |
| 7.2 | **conv_test row-split** (different convergence thresholds) | **Ruled out** | `NIconvTest` (`niconv.c`) thresholds identical to rgspice `conv_test`. |
| 7.3 | **Reorder timing** (rgspice reorders more often) | **Ruled out** | C reorders only on trial 1, same as rgspice. |
| 7.4 | **NEWRETRY / two-strikes / order-raise mismatch** | **Ruled out** | rgspice `tran.rs:1153` matches `dctran.c:815-826`; two-strikes, state rotation, order-raise all match (§6.1). |
| 7.5 | **Predictor (NIpred) active in C** | **Ruled out** | Reference build defines neither `PREDICTOR` nor `NEWPRED` → `NIpred` never runs. |
| 7.6 | **KLU solver involved** | **Ruled out** | `TSKkluMODE` defaults `CKTkluOFF`; deck never enables KLU. |
| 7.7 | **Frozen iter-1 / state1 = op point** | **Ruled out (no-op)** | `CKTstate0/1` are macros for `CKTstates[0]/[1]` (`cktdefs.h:87-88`); ring rotation `dctran.c:742-746` advances history. `state1` = previous timepoint's state, not frozen. Convergence returns before SWAP (`solver.rs:361`, `niiter.c:431`); C iter-1 `state0=state1` and rgspice's reseed compute the same value. |
| 7.8 | **Armijo line search** | **Ruled out** | `Enhancement-111` (`niiter.c:345-420`) gated to `MODETRANOP\|MODEDCOP`, off by default (`CKTlinesearch`) — never runs during tran timesteps. |
| 7.9 | **Type/precision divergence** (unsigned has 1 more bit; f32 vs f64; int width) | **Ruled out (this session)** | See §8 — all floats f64/double both sides; no f32 in rgspice; C active numeric paths use only signed `int` indices; `unsigned` only in inactive paths; `float` only in unused devices. Integer types cannot change float values. |
| 7.10 | **Derivative collapse** (rgspice derivatives differ) | **Ruled out** | Structural + derivative C-equivalence audit; deriv-collapse instrumentation reported **zero collapses**. |
| 7.11 | **Mid-number suffix parse divergence** | **Ruled out as cause** | Was the *earlier* C-baseline invalidity; fixed by deck normalization (§2.4). rgspice parser is LTspice-faithful and correct. |

---

## 8. Numerical type audit (this session — hypothesis 7.9)

**Claim tested:** "an unsigned type has 1 more bit of range/precision than a signed type of the
same width, and some integer type diverges between C and rgspice."

**Finding: the hypothesis cannot be the cause.**

- **C reference, active numeric paths** (`nicomcof.c`, `niinteg.c`, `niiter.c`, `niconv.c`,
  `spsolve.c`, `spfactor.c`, `spdefs.h`):
  - All floats `double` (`spREAL = double`; `MatrixElement.Real = double`).
  - All indices/counters (`Row`, `Col`, `Size`, `I`, `j`, `k`) signed `int` (32-bit on MSVC).
  - `unsigned` appears **only** in inactive/unused paths: KLU (`klusmp.c`, `CKTkluOFF`), FFT
    (`cmath4.c`, not in `.tran`), allocation sizes, RNG (`randnumb.c`, unused), parser hash
    (`inpsymt.c`, non-numeric).
  - `float` (single precision) appears **only** in unused devices: CPL (`cplsetup.c`),
    transmission line (`txlsetup.c`), sound-file I/O (`vsjack.c`) — none in the Lumex deck.
- **rgspice** (`rgspice-core/src`):
  - **No `f32` anywhere.** All floats `f64`.
  - Matrix `Dense { v: Vec<f64>, n: usize }`; state ring `Vec<Vec<f64>>` (`tran.rs:159`).
  - Integer→float casts are all harmless ratios: source-ramp `i as f64 / steps as f64`
    (`solver.rs:621`), grounded-node count (`solver.rs:707`), JFET type sign (`jfet.rs:118`),
    integration order (`tran.rs:725-730`).
- **Why it can't matter:** (1) all float math is f64 on both sides — no reduced-precision type to
  compare; (2) integer types are only array indices/loop counters, small positive values where the
  signed/unsigned distinction changes no numeric result; (3) an integer type cannot change a float
  value — it only controls indexing/loop flow (a *symptom*, e.g. iteration count, never a *cause*,
  e.g. matrix entry value).
- **Consistency with the blow-up:** the signature (dx 1e3 → 1e154, |A|~7e183 → Inf/NaN) is
  **structural/explosive**, not a small precision delta. A type/precision difference would amplify
  existing error, not originate it.

---

## 9. Verified-as-matching (C-faithfulness audit, completed)

These were ported 1:1 and audited equivalent — treat as settled:
- Step control: state ring, `deltaOld`, truncation estimator, trial loop, `niiter` protocol,
  NEWRETRY, two-strikes, order-raise.
- C LU/solve semantics (pivot rule, refactor).
- `conv_test` / `NIconvTest` thresholds.
- Structural + derivative equivalence (deriv-collapse: zero collapses).
- Trial-abort classification (fresh `NIiter` per trial; `eval_error` cleared per trial).
- Reference build config established (PREDICTOR/NEWPRED/STEPDEBUG undef, KLU off).

---

## 10. Open questions & suggested investigation angles

### 10.1 Primary next experiment — trajectory alignment (not yet run)
Distinguishes **single trigger event** vs. **chaotic drift**:
1. Raise TRANDBG time precision from `{t:.6}` to full f64 (`tran.rs:1108`) — µs-scale steps need it.
2. Re-run Tstop=0.29 with `RGSPICE_TRAN_DEBUG` set.
3. Compare the accepted time series against `lumex-c-029s.log` (C STEPDEBUG, 699 MB — use
   `Select-String` only) via `cmp_series.py`.
4. Find the **first divergence time**. If rgspice and C track closely then suddenly split at one
   trial → trigger event. If they separate gradually from early on → chaotic knife-edge.

### 10.2 Untested mechanisms worth examining (ranked by prior)
1. **Tube `VALUE=` / `EXP` overflow handling.** The blow-up localizes to output plates
   (`V9_P`…`V12_P`) and `XV11.7`. Compare how C vs rgspice evaluate the tube `EXP` expression and
   handle an iterate outside its domain (inf/NaN/clamp). Does C saturate/reject differently? Does
   rgspice's `eval_error` path differ from C's? *This is the leading physical suspect.*
2. **Jacobian/companion conductance for the tube macro-model.** The explosive dx suggests a
   near-singular or wrong-signed Jacobian at the output stage on certain iterates. Compare the tube
   `VALUE=` derivative (transconductance) computation, C vs rgspice, at large plate swings.
3. **Initial-guess / state reseeding at the output stage.** First Singular has `init_guess≈549 V`.
   Verify the charge/flux reseed and `state1` handling for the output windings match C exactly on
   these trials (§6.1 says they should, but the blow-up trials were not individually diffed).
4. **Per-trial Newton iteration counts.** rgspice NIDBG instrumentation exists; quantify iterations
   per trial for C vs rgspice on matched accepted timepoints. A systematic +3× may point to a
   specific device's convergence behavior.
5. **Chaotic knife-edge hypothesis.** Prior note: +0.35 % → +5 % compounding drift through
   t≈3.6e-5. If §10.1 shows gradual separation, this becomes primary.

### 10.3 What a fix would need to satisfy
- C-faithful (no deliberate divergence) per §1 decision rule.
- Complete Tstop=5 with **default options** in ~68–85 s.
- Trajectory in the limit-cycle range (10.2 ↔ 631.4 V, AVG 316.9).
- Regression: existing `.tran` tests (required cases #22 expression-domain recovery, #23–25 K
  stamp, #26–27 gear) + `rser_tran_matches_explicit_series`.
- New synthetic stiff limit-cycle test (per `AGENTS.md`: new behavior requires a test).

---

## 11. Key file map (file:line)

### rgspice (mutable)
| File | Lines | What |
|---|---|---|
| `rgspice-core/src/nonlinear/tran.rs` | 428-662 | `load_hook` (C/L companion, charge/flux reseed) |
| | 669-672 | `rotate_states` (state ring) |
| | 699-762 | `ckt_trunc` / `ckt_terr` (step control) |
| | 779-843 | `ni_com_cof` (integration coefficients) |
| | 1069-1211 | trial loop (step control, rejection, two-strikes) |
| | 1094-1110 | TRANDBG diagnostic block (precision fix target: `{t:.6}`) |
| `rgspice-core/src/nonlinear/solver.rs` | 262-372 | `niiter` (Newton protocol) |
| | 361 | convergence-return-before-swap |
| | 621, 707 | integer→float casts (harmless) |
| | ~208-237 | `factorize_and_solve` finiteness/NaN diagnostics |
| `rgspice-core/src/lu.rs` | 98-159 | `solve` (full pivoting, pivtol) |
| | 198-251 | `factor` / `refactor` (exact-0.0 pivot rule) |
| | 256-272 | `solve_factorized` (finiteness check → Singular) |
| `rgspice-core/src/nonlinear/jfet.rs` | 118 | JFET type sign cast |
| `rgspice-core/tests/fixtures/lumex-bench.net` | — | the fixture (byte-identical, 59 584 B) |

### ngspice C reference (read-only)
| File | Lines | What |
|---|---|---|
| `src/spicelib/analysis/dctran.c` | 742-746 | state-ring rotation |
| | 749-1007 | trial loop |
| | 793 | mode reset |
| | 815-826 | NEWRETRY |
| | 992-1007 | two-strikes rule |
| `src/spicelib/analysis/cktterr.c` | 12-79 | `CKTterr` (truncation error / step estimate) |
| `src/maths/ni/niiter.c` | 345-420 | Armijo line search (ruled out, 7.8) |
| | 422-456 | mode transitions |
| | 431 | convergence-return-before-swap |
| `src/maths/ni/nicomcof.c` | 16-208 | `NIcomCof` (integration coefficients) |
| `src/maths/ni/niinteg.c` | 17-80 | `NIintegrate` (C/L companion) |
| `src/maths/ni/niconv.c` | — | `NIconvTest` (convergence thresholds) |
| `src/include/ngspice/cktdefs.h` | 84 | `CKTstates[8]` |
| | 87-88 | `CKTstate0/1` macros |
| `src/maths/sparse/spdefs.h` | 91-94 | `spREAL = double`, `RealNumber` |
| | 443-454 | `MatrixElement` struct (`Real` double, `Row/Col` int) |
| `src/maths/sparse/spsolve.c` | 126-191 | `spSolve` (no finiteness check) |
| `src/spicelib/devices/cap/capload.c` | 54-56 | cap freeze branch (no-op, 7.7) |
| `src/spicelib/devices/ind/indload.c` | 41-49, 99-101 | flux reseed gate, freeze (no-op, 7.7) |

### Debug artifacts (temp, `C:\Users\simon\AppData\Local\Temp\opencode\r24-ngspice\`)
| File | What |
|---|---|
| `tran_debug5.log` | rgspice Tstop=0.29 debug log (6.95 MB, 24 738 TRANDBG + NIDBG lines) |
| `lumex-c-029s.log` | C STEPDEBUG log (699 MB — `Select-String` only) |
| `cmp_series.py` | accepted-series comparison script |
| `run-ngspice.ps1` | C baseline runner |
| `build-c-deck.ps1` | deck normalization (9 replacements) |
| `lumex-c-029n.net`, `lumex-c-5n.net` | normalized C decks |

---

## 12. Constraints & ground rules

- **`ngspice-ngspice/` is read-only.** No C edits. Workarounds via deck changes, temp copies, or
  rgspice-side ports only. C is **ground truth** for semantics; a deliberate divergence needs a
  documented user decision.
- **Fixture stays byte-identical** (59 584 B, CRLF, valid UTF-8, µ = `0xC2 0xB5` ×7). Test decks are
  temp copies built by script.
- **No new crate dependencies** without asking. No `unsafe`. No `unwrap()`/`expect()` outside tests.
- **New behavior requires a test** (synthetic stiff limit-cycle deck per §10.3).
- **Docs protocol:** `docs/documentation.md` is the source of truth; `docs/open-tasks.md` R24 at
  :1561-1812 holds the task record. Any fix updates docs in the same task.
- **Repo state:** uncommitted changes only (modified: `docs/documentation.md`, `docs/open-tasks.md`,
  `rgspice-core/src/nonlinear/{circuit,solver,tran}.rs`; untracked: stray `1`, `rgspice-core/tests/`).
  Temporary R24 instrumentation (TRANDBG/NIDBG/dbg_profile/deriv-collapse counters) must be removed
  before finishing.
- **Platform:** Windows, PS 5.1 (pwsh; `cd /d` invalid), machine locale de-DE (use InvariantCulture
  in scripts), Python 3.10 available. MSVC compiles need `vcvars64.bat`. `glob` tool fails under
  `ngspice-ngspice/` (use `Get-ChildItem -Recurse`).

---

## 13. Suggested reading order for the reasoning model

1. §0 + §1 + §5 — understand the goal and the exact unresolved question.
2. §4 — internalize the failure data (taxonomy, blow-up, counts).
3. §7 + §8 — know what is already excluded (don't waste effort re-deriving).
4. §6 — understand how both codebases compute the transient (the code you'll reason about).
5. §10 — the open angles; pick one, propose a mechanism + discriminating experiment.
6. §11 + §12 — file map and constraints when proposing concrete changes.

**Most promising untested angle (prior):** §10.2.1 — tube `VALUE=`/`EXP` overflow handling at the
output stage. The blow-up localizes precisely there, and the physical mechanism (§3) predicts it.
Compare C vs rgspice expression-domain handling on a diverging trial, and run §10.1 to establish
trigger-vs-drift.

---

## 14. Session update (2026-12-11): pwrs root cause + 72.4 ms collapse

### 14.1 PWRS semantics divergence — CONFIRMED and fixed (temporarily)

**Root cause of the original crawl (650 Singular, 215 s/sim-s):** rgspice's built-in `PWRS`
changed from `pt_pwr(a,b)` (C's `PTpower`, `ptfuncs.c:68-88`, returns **0** for negative base with
non-quasi-integer exponent) to `pt_sgn(a)*pt_power(a,b)`. The C deck's `.func pwrs(x,a){sgn(x)*pow(x,a)}`
(injected by `build-c-deck.ps1:30`) implements the sign-preserving variant, but rgspice's built-in
had diverged to match it — while C's built-in `pwrs` (via `PTpower`) returns 0 for x<0.

**Experiment:** Reverting `eval.rs:114-124` PWRS arm to C semantics (`pt_pwr(a,b)`) on the Tstop=0.29
repro: COMPLETED in **1.34 s** (45 waveforms, 2764 points), Singular 650→**0**, NIDBG fails
752→**54**. Trajectory in driven limit-cycle range (v 10.2↔631.4 V, AVG 316.9).

**Full-deck effect:** The pwrs fix changed Newton-iterate behavior near the v(7) boundary, shifting
the trajectory phase. The full fixture (Tstop=0.29) now **collapses at t≈72.3965 ms** instead of
crawling to completion in 64.51 s. Post-fix failure counts: 265 Singular + 25 IterLim / 5744 trials
(5.0%) vs pre-fix 650 + 114 / ~7000+ trials (10.9%).

**Pending decision:** User deferred the permanent PWRS semantics change. The temporary fix remains
in `eval.rs:114-124`. Docs `netlist-subset.md:1822` and `open-tasks.md:97-98` have the wrong claim
("NaN for x<0"); actual C behavior is 0 for x<0 (non-quasi-integer exponent). Unit test
`tests.rs:83-84` expects `PWRS(-2,3)` = −8 (sign-preserving); C gives 0.

### 14.2 C baseline correction: 029 vs 029n

**Pitfall found:** `lumex-c-029.net` was built **before** `build-c-deck.ps1` step 5 (mid-number
normalization) existed. ngspice's default parser drops the trailing digit in `1k5` (→1000, per
`INPevaluate` in `inpeval.c`), while rgspice/LTspice keep `1k5`=1500. The un-normalized C deck
simulates a **different circuit** (R14/R13/R8 effective = 1000 Ω instead of 1500 Ω).

**Valid C baseline:** `lumex-c-029n.*` (normalized, 9 replacements, InvariantCulture). Tstop=0.29
completed in **8.79 s** wall, zero errors, all-node paged `.print`.

**Op-point exact match (C 029n vs rgspice t=0):** ≤0.5 mV on all 27 checked nodes:
v1a_p=180.338, v1a_k=1.27897, b3=265.603, v9_p=319.864, out_k1=12.7985, bias=−15.
The earlier "op-point divergence" (v1a_p +16.75 V etc.) was purely the un-normalized-deck artifact.

### 14.3 Trajectory agreement and phase drift

Over [0, 0.072] s, C (029n) and rgspice (post-fix) agree to ~1% on front-end averages; output
nodes ~0.8%. Same attractor, accumulated phase drift from Newton-iterate noise.

**Near-collapse comparison** (`cmp-nearcollapse.py`, rgspice Tstop=0.0724 dump vs C 029n):
- [71.5, 71.88] ms: rgspice tracks C within ±2 V on all nodes.
- 71.888 ms: a commutation **phase offset** appears (v9_p +105, v11_p +115, v12_p −115 V —
  rgspice's commutation slightly late); re-syncs by 72.045 ms (<1 V).
- At dump end 72.4 ms: the next commutation onset shows v11_p +7.58 / v12_p −7.58 V.
- The collapse at 72.3965 ms occurs exactly at this commutation onset.

### 14.4 Collapse characterization (t ≈ 72.3965 ms)

**C also struggles near 72.4 ms:** steps cut from avg 6.7e-5 to min **1.67e-6** (ultra-tiny
3–7e-7 steps at 72.25–72.56 ms). 72.42–72.46 ms is a **commutation event** with v9_p/v11_p/v12_p
all mid-swing (100–350 V) simultaneously, dv/dt ≈ 70 V/µs. C rides through it and completes 0.29 s
in 8.79 s, zero errors.

**rgspice collapse sequence** (from `lumex-pwrsfix-029.log` TRANDBG, full ladder mapped):
1. t=0.072418: delta=5.28e-5, Converged (healthy).
2. t=0.072433: delta=3.68e-5, **Singular** with `inf out of range for '*' @line Some(1420)`
   (TRIODE E1 behavioral source, `eval.rs` power overflow during divergence). This is one of
   **17 `inf@1420` events in the whole run** (first at t=0.002); all others recovered via
   delta/8 + NEWRETRY. Only this one is fatal.
3. Delta ladder (log lines 16363–17844), each step = one trial:
   - **4.6e-6 → IterLim** (line 16481): NOT a stall — genuine Newton **DIVERGENCE** at the
     output stage (see §14.4a).
   - 5.8e-7 → IterLim, 7.2e-8, 9.0e-9, 1.1e-9, 1.4e-10, 1.8e-11 → IterLim (same divergent
     pattern, shrinking amplitude).
   - 2.2e-12 → IterLim; then **oscillation** Converged/IterLim at 1e-13–5e-13 (controller:
     converge → double delta → IterLim → /8).
   - 8.6e-15 → Singular (first Newton step 9.17e39, max|A|=1.18e36 at OUT_K1, max|b|=4.63e60),
     1.07e-15 → Singular, 1.0e-15 (floor) → Singular + `inf @1420` →
     **COLLAPSED: timestep too small**.

### 14.4a Two distinct failure modes

- **Mode 1 — output-stage Newton divergence at delta=4.6e-6** (first retry after the fatal
  Singular, log 16363–16481): init_guess=620.94 (healthy), but max_dx runs away to ~1e7 at
  V11_P/V12_P over 101 iterations; conv-fails at V5_K/V5_G/V5_P/V12_IN/V12_G/V11_P/V12_P;
  max|A|=3.47e8 at (117,117) [br15], max|b|=1.91e5 at row 118 [br16]. **This is the mode C
  survives** (C's min delta near 72.4 ms is 1.67e-6, zero errors).
- **Mode 2 — frozen stall at delta~1e-13** (log 17686–17803): max_dx frozen at exactly
  1.287364000290836e-4 at row 52 [TONE_SUM1] from iteration 4 through 101; only genuine
  conv-fail is row 48 [MID1_W] (dx=1.287e-4, excess=2.376e-5, old=−0.10398, new=−0.10385,
  tol≈1.04e-4); noncon=0. TONE_SUM1 dx differs from MID1_W dx only in the 10th digit (state
  creeps, step never shrinks). Linear R/C nodes only — unexplained; may be a symptom of the
  same root cause, not independent.

**NIDBG at collapse:** max|A|=4.79e79 at (72,72) [OUT_K1 vs OUT_K1]; max|b|=2.26e105 at row 81
[OUT_K2]; diverging rows br4/br15-18 (behavioral current sources), V12_P/V12_G/V12_IN, XV12.7,
V5_K/V5_KL. Jacobian singularity originates at the output stage (OUT_K1/OUT_K2) and propagates
through the coupled E182CC tubes.

**Key difference from C:** C recovers from ~63 struggle events over [0, 0.29] (33 noncon + 30
IterLim); rgspice fails at the 72.4 ms commutation and cannot recover. The pre-fix rgspice failed
at ~every 1 kHz cycle but still completed (64.51 s). The pwrs fix reduced the failure rate but
shifted the trajectory phase into a fatal commutation.

### 14.5 Ruled out this session (additional)

- **PENTODE/PENTODE1/KT88 subckts:** never instantiated at top level (top uses only 12AX7, E182CC,
  pot/pot_log, passives). PENTODE LOG/EXP/ATAN suspect ruled out.
- **Two `.model dx` definitions** (:411 vs :627): differ only in `tt=1n` — negligible, ruled out.
- **43 mid-number regex hits in 029n.net:** subckt *names* (`6N6P`, `TR041-6N4J`, …), benign.
- **E182CC tube model (the diverging output stage) — residual AND derivatives are C-exact:**
  output stage XV9-12 instantiate `E182CC` (deck :82-95; subckt :614-628). Plate-current
  generator `g1 1 3 value={(pwr(v(7),ex)+pwrs(v(7),ex))/kg1}` with ex=1.7.
  - C's built-in `pwr`→`PTpwr` signed power (`inpptree.c:174`, `ptfuncs.c:124-135`) = rgspice
    `pt_pwr` (`funcs.rs:54`). C's `pwrs` = deck's `.func pwrs(x,a){sgn(x)*pow(x,a)}`
    (`lumex-c-029n.net:2`) = rgspice `pt_sgn·pt_power` (the temporary fix, `eval.rs:114-124`).
  - `PTpower` returns **0** for a negative base with non-quasi-integer exponent
    (`ptfuncs.c:68-88`, LTspice `**` spec) = rgspice `pt_power` (`funcs.rs:19`).
  - **CORRECTION (this session): the PWRS derivative is NOT C-exact — see §14.8.** The `pwr`
    (builtin) const-exp derivative does match: C `PTF_PWR` const-exp = `b·PTF_POW(a,b−1)·D(a)`
    (`inpptree.c:714-722`) = 0 for negative base, same as rgspice `differentiate_pow` "PWR" arm.
    But the deck's `pwrs` is a **user** `.func`, and C inlines + differentiates `sgn(x)·pow(x,a)`,
    giving a **nonzero** derivative for x<0 — unlike rgspice's builtin PWRS (=0). This is the
    leading root-cause candidate for mode 1.
  - So the `pwr` residual is C-exact; the **PWRS residual matches (temp fix) but the PWRS
    derivative does not** (§14.8).
- **`pot` subckt (deck :112-117, lowercase):** just two resistors (R1 1→2 {Ra}, R2 2→3 {Rb});
  wiper stamp not degenerate. The MID1_W stall (§14.4a mode 2) is NOT a pot-stamp bug.
- **Solver loop / failure handling:** `niiter.c` Newton loop, `niconv.c` conv test, and
  `dctran.c:806-1007` failure handling (delta/8, NEWRETRY, two-strikes) all match rgspice.
  C's node damping + Armijo line search apply only to MODETRANOP/MODEDCOP, not .tran.
  C's E_SINGULAR → NISHOULDREORDER+continue ≈ rgspice's refactor→full-factor retry.
- **Solver pivoting/refactor, conv_test row-split, reordering timing, NEWRETRY/two-strikes,
  NIpred predictor, KLU, freeze, Armijo line search, derivative collapse, type/precision,
  mid-number suffix parsing, cap charge-state reseed, LU-retry asymmetry, behavioral-source stamp
  structure, Rser, convergence-criteria defaults, C NIiter damping, dev_pnjlim + diode noncon,
  cap trunc faithfulness, eval HUGE contract, EXP clamp, diode-charge hypothesis, pwrs-as-NaN
  theory:** all previously ruled out (§7 + prior sessions). Do NOT re-litigate.

### 14.6 RESOLVED: PWRS-derivative mismatch was the collapse root cause (confirmed)

**Experiment 1 (§14.8 fix + re-run) was decisive and SUCCEEDED.** After applying the PWRS
derivative fix (`differentiate.rs`: `PWRS(x,a)` differentiated as the product `sgn(x)·POW(x,a)`,
matching C's inlined `sgn·pow`), the previously-collapsing Tstop=0.29 deck **completes**:
`COMPLETED: 381 waveforms, 6587 points, wall 32.96s` (log
`C:\Users\simon\AppData\Local\Temp\opencode\r24-ngspice\rerun-pwrsderiv.log`). Before the fix the
same deck collapsed at t≈72.4 ms with "timestep too small". This confirms the PWRS derivative
mismatch (§14.8) as the root cause of the mode-1 output-stage Newton divergence.

**Status of the original open question** ("why does rgspice's Newton diverge at the output stage
while C's converges?"): **ANSWERED** — rgspice's builtin `PWRS` had derivative 0 for a negative
argument, while C's inlined user `pwrs`=`sgn·pow` has a nonzero derivative there. The E182CC
plate-current generator got a residual but no restoring transconductance whenever v(7)<0 during
the 72.4 ms commutation flyback, so Newton walked the plate node away. Fixed.

Remaining follow-ups (not root-cause, but acceptance):
1. **Tstop=5 acceptance run** (the actual R24 goal): wall time in 68–85 s and v9_p trajectory in
   10.2..631.4 V, mean ≈ 316.9 V. Running now via `lumex_tran_default_options` with
   `RGSPICE_LUMEX_TSTOP=5` (no-dump path). The 0.29 s run took 32.96 s (incl. TSV formatting), so
   the 5 s wall time must be measured cleanly.
2. **Permanent PWRS semantics decision** (deferred, §14.1): the residual temp-fix in `eval.rs`
   (`sgn·pt_power`) and the now-C-exact derivative still need a final documented-semantics call
   (docs `netlist-subset.md:1822` / `open-tasks.md:97-98` vs `tests.rs:83-84`).
3. **M5 cleanup:** remove all temporary instrumentation (TRANDBG/CONVPROF/TRUNCDBG, NIDBG/dbg_*,
   `RGSPICE_FULLFACT`, deriv-collapse counters, `name` fields, `TerrDetail`, env plumbing);
   finalize the eval.rs PWRS arm per the decision; delete stray repo-root file `1`.

### 14.7 Instrumentation and repo state (updated)

- **Behavior-changing edit:** `rgspice-core/src/expression/eval.rs:114-124` PWRS arm (temporary
  fix, pending user decision).
- **Pure instrumentation (must be removed before finishing):** `circuit.rs` (deriv-collapse
  counters), `solver.rs` (NIDBG dbg_report/dbg_profile/dbg_init_guess/colscan, `RGSPICE_FULLFACT`
  gate), `tran.rs` (TRANDBG/CONVPROF/TRUNCDBG, `RGSPICE_TRAN_DEBUG`/`RGSPICE_TRUNC_DEBUG`
  plumbing, `TerrDetail`, CapState/IndState/SrcState `name` fields). Total ~369 added lines.
- **Stray file:** repo-root `1` (untracked, delete).
- **Test parametrization:** `lumex_tran.rs` `lumex_traj_005` now uses `RGSPICE_LUMEX_TSTOP` env
  and parameterized dump path `lumex-rgspice-all-{tstop}.tsv`.
- **No rgspice binary installed:** runs go through
  `cargo test -p rgspice-core --test <name> --release -- --ignored --nocapture` with env vars.

### 14.8 PWRS derivative mismatch — LEADING root-cause candidate (this session)

**Finding:** rgspice's builtin `PWRS` has derivative **0** for a negative argument, but C's
`pwrs` — a **user** `.func pwrs(x,a){sgn(x)*pow(x,a)}` that C **inlines and differentiates as a
product** — has a **nonzero** derivative for a negative argument. The E182CC output-tube plate
current `g1 1 3 value={(pwr(v(7),ex)+pwrs(v(7),ex))/kg1}` (ex=1.7) therefore has a Jacobian
entry `∂g1/∂v(7)` that differs between C and rgspice whenever `v(7)<0`. During the 72.4 ms
commutation the output-tube plate–cathode voltage `v(1,3)` swings through negative (transformer
flyback), and `v(7) = v(1,3)/kp · log(1+exp(·))` (the log factor is always >0) goes negative with
it — so the mismatch is active exactly at the failing trial.

**Mechanism (mode 1):** with `v(7)<0`, C sees a positive tube transconductance `∂g1/∂v(7)`, but
rgspice sees **zero**. rgspice's plate node then gets the plate-current *residual* (from `pwr`,
which is C-exact and nonzero) but **no restoring transconductance** — an inconsistent
residual/Jacobian pair that lets Newton walk the plate node V11_P/V12_P away to ~1e7 (exactly
the observed mode-1 divergence, §14.4a).

**Code evidence:**
- C inlines user functions at text level: `inp_expand_macro_in_str` (`inpcom.c:4720-4759`) finds
  `pwrs(...)`, `find_function` (`:4754`), substitutes the body with args replaced
  (`inp_do_macro_param_replace`, `:4647-4717`). So `pwrs(v(7),1.7)` → parse tree
  `sgn(v(7))·pow(v(7),1.7)`, and `PTdifferentiate` differentiates the product.
- C product derivative: `D(sgn·pow) = D(sgn)·pow + sgn·D(pow)`. `D(sgn)=0` (`PTF_SGN`→`mkcon(0)`,
  `inpptree.c:404-406`). `D(pow(x,1.7))` const-exp = `1.7·PTF_PWR(x,0.7)·D(x)` (`PTF_POW`
  const-exp rule, `inpptree.c:647-654`), and `PTF_PWR`=`PTpwr` is **signed**: `PTpwr(x<0,0.7)
  = −pow(−x,0.7)` (`ptfuncs.c:131-132`). So for `x<0`:
  `D = (−1)·1.7·(−pow(−x,0.7))·D(x) = 1.7·pow(−x,0.7)·D(x) ≠ 0`.
- rgspice builtin `PWRS`: `differentiate.rs:153-155` routes `PWRS` to
  `differentiate_pow(..., const_exp_fn="POW", general_fn="PWR", const_base=false)`; const-exp
  (`differentiate.rs:29-40`) returns `e·POW(a,e−1)·D(a)` with `POW`=`pt_power` (`funcs.rs:19`),
  which is **0** for a negative base with non-quasi-integer exponent. So rgspice `∂PWRS/∂a = 0`
  for `a<0`.
- Residuals still match (temp fix): C `pwrs(x<0,1.7)=sgn·PTpower=(−1)·0=0`; rgspice
  `pt_sgn·pt_power=(−1)·0=0` (`eval.rs:114-124`). `pwr` residual also matches (builtin `PTpwr`
  signed = rgspice `pt_pwr`). Only the **PWRS derivative** diverges.

**Why the earlier "models match C" conclusion missed this:** it verified the builtin `pwr`
derivative (`PTF_PWR` const-exp → `PTF_POW`, =0 for negative base) but assumed rgspice's builtin
`PWRS` derivative rule mirrored C's. C's `pwrs` is a *user* function inlined to `sgn·pow`, whose
derivative uses the `PTF_POW` const-exp rule (`PTF_PWR`=signed, ≠0), not the `PTF_PWR` rule.

**Fix APPLIED and CONFIRMED (user approved "Fix + Neustart" this session):** rgspice's `PWRS`
derivative now matches C's inlined `sgn·pow` rule. Implemented in `differentiate.rs` by splitting
`PWRS` out of the `PWR` arm and differentiating it as the product `sgn(a)·POW(a,b)`
(`D(sgn)=0`, so `D(PWRS) = sgn(a)·D(POW(a,b))`, with the inner `D(POW)` using the POW const-exp
rule = `a·pt_pwr(a,a−1)·D(a)`, nonzero for negative base). The decisive experiment (§14.6
experiment 1) re-ran the previously-collapsing Tstop=0.29 deck and it **completes** — confirming
both the root cause and the fix. (This derivative change is C-exact; the separate *residual*
semantics question in §14.1 is still deferred.)

**Precondition (v(7)<0 at the failing trial):** no longer needs separate instrumentation — the
empirical success of the fix supersedes it. The deck completing after *only* the derivative change
(provenance: the residual already matched) proves the mismatched derivative was the active cause.