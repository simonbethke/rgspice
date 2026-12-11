# rgspice — consumer spec (crate `rgspice-sim`)

This file is the **single integration document for external Rust projects**
that depend on `rgspice-sim` — a Rust port of the ngspice SPICE analog
circuit simulator (netlist → MNA assembly → solve → analysis).

**Maintenance rule:** this spec is always kept in sync with the code (see
`AGENTS.md`, "Documentation protocol"). The normative netlist contract is
`netlist-subset.md` — this spec summarizes what a consumer needs; if the two
ever disagree, `netlist-subset.md` and the code win. Stage status and plan:
`porting-plan.md`.

## Current scope (stages S1–S3, T1a–T1b, R3, R8)

- Analyses: **`.op`** (DC operating point) and **`.tran`** (transient, S3):
  - **`.op`**:
    - **Linear elements R, C, L, V, I** — solved directly (exact).
    - **Controlled dependent sources** (T1a, pulled before S3):
      `H` (ccvs), `E` (vcvs), `G` (vccs), `F` (cccs) — linear stamps, work in
      both solver paths; CCVS is `H`-only (`V` stays independent).
    - **`.param`** (T1a, simple form; expressions since R6): `name=value` with
      numeric (+ unit suffix) **or expression** values resolved iteratively in
      any declaration order (`parametric cycle involving '<names>'` on
      dependency cycles); a bare parameter name **or `{param}` brace form** (R3)
      at a value position is substituted. Expressions may also reference the
      built-in parameters `gmin`/`temp`/`time`/`tnom` (LTspice defaults
      1e-12/27/0/27, case-insensitive; a user `.param` of the same name wins;
      details: `netlist-subset.md`, "R6 — built-in expression parameters").
      Details: `netlist-subset.md`, "R6 — `.param` expressions".
    - **Nonlinear devices**: diodes (`D`), BJTs (`Q`, npn/pnp), JFETs
      (`J`, njf/pjf, R8) and voltage-controlled switches (`S`), each with a
      `.model` definition — solved with the Newton + gmin/source-stepping
      ladder (converged operating point; `operating point did not converge`
      on failure).
    - **Subcircuits** (T1b): `.subckt`/`.ends` definitions with `X` instance
      lines, formal parameters (inline `pname=value` or `params:`), and
      named instance overrides. Flattened at parse time into the plain deck
      above (renamed devices/nodes/models per instance). Details:
      `netlist-subset.md`, "T1b — subcircuits".
    - **Behavioral E/G sources** (R3): `En n+ n- VALUE={expr}` /
      `Gn n+ n- VALUE={expr}` with an LTspice/MaxTubes expression language
      (`V(n)`, parameters incl. the built-ins `gmin`/`temp`/`time`/`tnom`,
      `+ - * / ^ **`, `LOG`/`EXP`/`SQRT`/`PWR`/`PWRS`/
      `SGN`/`ATAN`/`ABS`/`URAMP`/`TANH`/`IF`, ternary `?:`, comparisons),
      evaluated in `.op` with the Newton solver. `.op`-only; B-sources and
      `I(...)` references out of scope. Details: `netlist-subset.md`,
      "R3 — `{param}` braces and `VALUE={expr}` expression sources".
  - **`.tran Tstep Tstop [Tstart [Tmax]] [uic]`** (S3): transient analysis
    with automatic step control and truncation-error estimation
    (`chgtol`/`trtol`), **trapezoidal integration of order 1 and 2**
    (order 1 = backward Euler; no separate BE method, as in C) or **BDF
    corrector** via `.options method=gear` (R20; L-stable damping for
    stiff inductive kickback), C/L
    companion models with state history, source functions (`PULSE`/`SINE`/
    `EXP`/`PWL`/`SFFM`/`AM`) evaluated at the current time, and `.ic`
    initial conditions. `Tstep = 0` is accepted as „not specified"
    (LTspice compat; substituted with `Tstop/1000`, divergence D10).
    Newton-only per step; `.op` and `.tran` are mutually exclusive (one
    analysis per netlist). Full contract: `netlist-subset.md`, "S3 — …"
    sections.
- Not yet available: `.dc`, `.ac`, `.tf`, `.pz`, MOSFETs, `.measure`.
  Unsupported input fails with a **clear error** (section "Errors"), never
  silently.
- Stage roadmap (S4 `.dc`+MOS, S5 small-signal, S6 WASM packaging):
  `porting-plan.md`, status table.

## Requirements

- Stable Rust, edition 2021.
- **Zero external dependencies**: `rgspice-sim` depends only on
  `rgspice-core`, which depends on nothing. No transitive crates.
- Crates are pre-1.0 (workspace version 0.1.0); the public API may change
  between stages. For local development, pin by path or git.

## Adding the dependency

In the consuming project's `Cargo.toml` (path or git dependency — the current,
supported consumption modes; no crates.io publication for now):

```toml
[dependencies]
rgspice-sim = { path = "D:/rust/rgspice/rgspice-sim" }
# or, once the repository is on GitHub:
rgspice-sim = { git = "https://github.com/simonbethke/rgspice" }
```

- Depend on **`rgspice-sim` only**. It re-exports the entire public API;
  `rgspice-core` is an internal implementation detail. (If the workspace is
  ever published to crates.io, both crates ship — `rgspice-sim`'s path
  dependency on `rgspice-core` must resolve on the registry — but consumers
  only ever use `rgspice-sim`.)

## Public API

All items are re-exported at the crate root (`rgspice_sim::…`):

```rust
/// Simulate a netlist (stages S1–S2: `.op` with linear R/C/L/V/I and
/// nonlinear D/Q/J/S devices with `.model` definitions; R3: behavioral
/// E/G `VALUE={expr}` sources).
pub fn simulate(input: &str) -> Result<SimulationResult>;

/// Simulate a netlist with **multi-error collection** (R10): all parse
/// errors are collected (deck line order, deduplicated by
/// `(message, line)`, capped at 50) instead of failing fast on the
/// first. `Err` carries the error list; a partially parsed circuit is
/// never exposed and never solved. Solver errors stay single-error (a
/// one-element `Vec`). The fail-fast `simulate` is unchanged.
pub fn simulate_collect(input: &str) -> std::result::Result<SimulationResult, Vec<Error>>;

/// Simulate a netlist with a **`.tran` progress callback** (R22):
/// `progress` is invoked with a `TranProgress` sample before the first
/// step (t = 0) and then whenever the simulated time has advanced by at
/// least 1 % of `Tstop`. `.op` runs never invoke it. The callback
/// observes only — it cannot abort the run (cancellation is a future
/// task). The result is the same `SimulationResult` as [`simulate`].
pub fn simulate_with_progress(
    input: &str,
    progress: &mut dyn FnMut(TranProgress),
) -> Result<SimulationResult>;

/// One progress sample of a running `.tran` (R22).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TranProgress {
    /// Simulated time of the sample (s), monotonically non-decreasing;
    /// the first sample is at t = 0.
    pub time: f64,
    /// The deck's `Tstop` (s), constant for the whole run.
    pub tstop: f64,
    /// Timepoints dumped so far (the eventual `times` length at this
    /// point of the run).
    pub points: usize,
}

/// Result alias used throughout rgspice.
pub type Result<T> = std::result::Result<T, Error>;

/// One named waveform. For `.op`, `points` holds a single sample; for
/// `.tran`, one sample per entry of `SimulationResult::times`.
#[derive(Debug, Clone, PartialEq)]
pub struct Waveform {
    /// Display name, e.g. `v(2)` or `i(R1)`.
    pub name: String,
    /// Sample values (`.op`: one sample, at the conceptual axis point 0.0).
    pub points: Vec<f64>,
}

/// Result of a simulation.
#[derive(Debug, Clone, PartialEq)]
pub struct SimulationResult {
    /// The `.title` text, if present.
    pub title: Option<String>,
    /// Shared time axis: one entry per accepted timepoint, in time order.
    /// `.op`: `[0.0]`. `.tran`: the dumped timepoints — including t = 0
    /// without `uic`, excluding it with `uic` — gated by `Tstart`
    /// (`netlist-subset.md`, "S3 — output"). Every waveform's `points`
    /// has the same length.
    pub times: Vec<f64>,
    /// Node voltages first (first-appearance order, including `v(0)` = 0),
    /// then device currents (netlist order).
    pub waveforms: Vec<Waveform>,
    /// Warnings (warn-and-continue diagnostics): a diode instance
    /// `m ≤ 0`, a BJT model `is ≤ 0`, or a JFET instance `m ≤ 0` /
    /// model `fc > 0.95` (each reset to a sane value); in `.tran`: an
    /// unknown `.ic` node, `maxord` clamps, PWL/SFFM/AM source warnings.
    /// Empty for healthy netlists.
    pub warnings: Vec<String>,
}

/// An error produced while parsing or simulating a netlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// Human-readable, stable error message (exact strings in
    /// `netlist-subset.md`, "S1 — errors" and "S2 — errors").
    pub message: String,
    /// 1-based netlist line number, when the error comes from a specific line.
    pub line: Option<u32>,
}
```

- `Error` implements `Display` (message, plus ` (line N)` when set) and
  `std::error::Error`.
- `simulate` takes the whole netlist as one string; it never panics on bad
  input — all failures are `Err(Error)`.
- `simulate_collect` (R10) is the opt-in multi-error variant: same
  messages, same `Error` shape, but the error list is sorted by line and
  may hold up to 50 parse errors. Full contract in `netlist-subset.md`,
  "R10 — Multi-error collection at the parse level".
- `simulate_with_progress` (R22) is the progress-observing variant: same
  fail-fast semantics as `simulate`, plus throttled `TranProgress`
  callbacks (first at t = 0, then per ≥1 % of `Tstop` simulated-time
  advance; at most 101 samples; `.op` never fires). A final sample at
  `Tstop` is not guaranteed. Full contract in `netlist-subset.md`,
  "R22 — `.tran` progress callback". Cancellation via the callback is
  not possible by design (future step-driven API, `open-tasks.md` R23).
- Output is **structured numbers only** — never ngspice log text (a
  documented non-goal).

## Usage example

```rust
fn main() {
    let netlist = "\
        *.op voltage divider
        .title Divider
        V1 1 0 5
        R1 1 2 1k
        R2 2 0 4k
        .op
    ";

    match rgspice_sim::simulate(netlist) {
        Ok(r) => {
            println!("title: {:?}", r.title); // Some("Divider")
            for w in &r.waveforms {
                println!("{} = {}", w.name, w.points[0]);
            }
        }
        Err(e) => eprintln!("{e}"), // e.g. "singular matrix in .op — …"
    }
}
```

Printed waveforms (order as documented in "Output"):

```
v(1) = 5
v(0) = 0
v(2) = 4
i(V1) = -0.001
i(R1) = 0.001
i(R2) = 0.001
```

## Netlist language (stages S1–S2, T1a–T1b, R8, R11)

### Lines and statements

- Tokens separated by spaces/tabs. **Comment**: line starting with `*`.
  **Continuation**: line starting with `+` appends to the previous logical
  line. Comments are transparent (do not break continuations).
- Dot-statement keywords are **case-insensitive**; node names, device names
  and their non-prefix parts are **case-sensitive** — with the exception of
  `.model` type tokens and `.model` parameter names (case-insensitive;
  values keep their case, `1M` = 1e6 vs `1m` = 1e-3). Device name = one
  (case-insensitive) prefix letter `r c l v i d q j s h e g f k x` +
  `[A-Za-z0-9_]+`; device names must be unique across the netlist. After
  T1b subcircuit flattening, expanded device names carry a dotted instance
  chain (`R.x1.R1`), so the name part may contain `.`.
- **Title line**: the first line of the deck is the title (LTspice/ngspice
  convention). Unless it starts with `.`, it is never parsed — a device on
  line 1 is **not simulated** (matches LTspice/ngspice). A dot-statement on
  line 1 is still parsed (lenient rgspice extension). The first line does
  not set `title`; only `.title` does.
- Statements may appear in any order; `.end` stops parsing.

| Statement | Meaning |
| --- | --- |
| `.title <text…>` | Echoed in `SimulationResult::title`. At most once. (The deck's first line is the title even without this directive — see above.) |
| `.op` | The DC operating point. At most once, no arguments. Mutually exclusive with `.tran` (one analysis per netlist). |
| `.tran Tstep Tstop [Tstart [Tmax]] [uic]` (S3) | Transient analysis. `Tstep`/`Tstop` required (Tstep first!); `Tstep = 0` is accepted as „not specified" (default `Tstop/1000`, divergence D10); `Tstart` gates output only (simulation starts at t = 0); `Tmax` caps the step; `uic` (case-insensitive) skips the DC op and uses `.ic`/device `ic=` initial conditions. Exact validation messages: `netlist-subset.md`, "S3 — grammar and validation". |
| `.ic V(<node>) = <value> [V(<node2>) = <value2> …]` (S3) | Initial conditions (S3). Only the `V(<node>)` form; several pairs per line. Unknown node → warning `IC on non-existent node '<name>', ignored`, pair skipped. With `.tran`: pins the node in the pre-tran op (without `uic`) or seeds the C/L history (with `uic`, capacitor `ic=` wins). In an `.op`-only deck: accepted and **ignored**. |
| `.options key=value …` | See below. |
| `.param name=value …` | Parameter definitions (T1a, simple form): `name=value` pairs (whitespace and/or `;` separated), numeric + unit-suffix values, or expressions over other parameters (R6, resolved iteratively; unit suffixes plain-values only). A bare parameter name or `{param}` brace form (R3) at a value position (R/C/L/V/I values, gains, D/Q/S leading values, model/instance parameter values, `.options` values) is substituted. Last definition wins. Anywhere in the deck. Details: `netlist-subset.md`, "T1a — …" and "R6 — `.param` expressions". |
| `.model <name> <type> [params…]` | Model definition for `D`/`Q`/`J`/`S` devices (`type` = `d`, `npn`, `pnp`, `njf`, `pjf`, `sw`, matched case-insensitively; `(`/`)` separate tokens, so the LTspice form `.model NAME D(IS=1N)` works); may appear anywhere (two-pass parsing). Parameter tables: `netlist-subset.md`, "S2 — model statements" and "R8 — JFET". |
| `.subckt <name> [ports…] [pname=value …] [params: …]` … `.ends` (T1b) | Subcircuit definition. Ports are the leading bare node tokens; then formal parameters as inline `pname=value` and/or a `params:` keyword block. A body `.param` is subcircuit-local. Flattened at parse time. Details: `netlist-subset.md`, "T1b — subcircuits". |
| `X <ref> <arg> … <subname> [pname=value …]` (T1b) | Subcircuit instance. Positional port nodes, then the subcircuit name, then named parameter overrides; a pair whose name is not a declared formal is injected into the instance's parameter scope (LTspice-style, divergence from C — see `netlist-subset.md`, "T1b — subcircuits"). Recursively expanded; devices/nodes/models are renamed per instance (e.g. `R.x1.R1`, `x1:md`). |
| `.include <file>` / `.inc <file>` / `.lib <file>` | Splice another netlist file's content in at this position (keyword case-insensitive; the filename is one token or a double-quoted string; tokens after it are ignored). The include line itself stays in the deck as a one-line comment placeholder `* included: <name>`, the file content follows immediately after it. Resolution: absolute path as-is, then relative against the **including file's** directory, then cwd (top-level relative includes use the process cwd). `.lib` is a plain include without library sections. Error lines refer to the combined post-splice deck; an include error precedes any parse error. Details: `netlist-subset.md`, "Includes (`.include` / `.inc` / `.lib`)". |
| `.end` | Stop parsing; the rest of the input is ignored. |
| anything else | Error: `unsupported statement '<stmt>' (not yet implemented)`. |

### Nodes

- Node names: `[A-Za-z0-9_.]+`, case-sensitive.
- **Reference node**: `0` or the exact lowercase alias `gnd` (reported
  canonically as `v(0)`). A netlist where no element touches the reference
  is an error (see "Errors").

### Devices

| Prefix | Element | Line form | Value | `.op` behavior |
| --- | --- | --- | --- | --- |
| `R` | resistor | `Rn a b <R>` | ohms, **> 0** | conductance stamp |
| `C` | capacitor | `Cn a b <C>` | farads, **> 0** | **open circuit**, `i(Cn) = 0` |
| `L` | inductor | `Ln a b <L> [Rser=<R>]` | henries, **> 0**; optional `Rser=<R>` (LTspice ESR, R15): ohms, **≥ 0**, key case-insensitive, value at a value position (`.param` substitution applies) | **short circuit** with free branch-current unknown; with `Rser` the branch row is `v(a) − v(b) = Rser·i` (identical results to an explicit series resistor). `Rser` applies in `.tran` too: the stamp lives in the base MNA matrix, which every `.tran` load clones — the companion only adds the ideal-L term (`req = ag[0]·L`) on top (R20, verified) |
| `V` | voltage source | `Vn a b <V>` or `Vn a b DC <V> [AC <V>]` (AC value parsed, ignored in `.op`) | volts, any sign | adds branch-current unknown |
| `I` | current source | same forms as `V` | amps, any sign | RHS injection only |
| `D` | diode (S2) | `Dn anode cathode <model> [params…]` | a **declared diode model** (`.model <name> d …`); a leading number sets `area` | nonlinear junction via the Newton ladder; `i(Dn)` positive anode → cathode |
| `Q` | BJT (S2) | `Qn base collector emitter [substrate] <model> [params…]` | a **declared BJT model** (`.model <name> npn …` / `pnp`); a leading number sets `area` | nonlinear junction pair; `i(Qn)` = collector current, positive into the collector |
| `S` | voltage-controlled switch (S2) | `Sn pos neg ctrl+ ctrl- <model> [params…]` | a **declared switch model** (`.model <name> sw …`); `vt`/`vh`/`ron`/`roff` live in the model | conductance `gon`/`goff` between `pos`/`neg` from `v(ctrl+) − v(ctrl−)`; control nodes are never stamped — drive them from the circuit |
| `J` | JFET (S2, R8) | `Jn drain gate source <model> [params…]` | a **declared JFET model** (`.model <name> njf …` / `pjf`, level 1); a leading number sets `area` | nonlinear Sydney-University channel + gate diodes via the Newton ladder; `i(Jn)` positive drain → source |
| `H` | CCVS (T1a) | `Hn n+ n- cbr gain` | `cbr` = name of a declared `V`/`H`/`E` source (its branch current); `gain` in V/A | `v(n+) − v(n−) = gain·i(cbr)`; adds a branch-current unknown; `i(Hn)` is that branch current |
| `E` | VCVS (T1a) | `En n+ n- cpos cneg gain` | control **nodes**; `gain` dimensionless | `v(n+) − v(n−) = gain·(v(cpos) − v(cneg))`; adds a branch-current unknown; `i(En)` is that branch current |
| `G` | VCCS (T1a) | `Gn n+ n- cpos cneg gain` | control **nodes**; `gain` in siemens | current `gain·(v(cpos) − v(cneg))` injected at `n+`; `i(Gn)` equals that current |
| `F` | CCCS (T1a) | `Fn n+ n- cbr gain` | `cbr` = name of a declared `V`/`H`/`E` source; `gain` dimensionless | current `gain·i(cbr)` injected at `n+`; `i(Fn)` equals that current |
| `K` | mutual inductance (R11/R16/R21) | `Kn ind1 ind2 [ind3 …] <k>` | `ind1`/`ind2`/… = names of declared `L` devices, unique within the line (forward refs valid); `k` (last token) dimensionless, **−1 ≤ k ≤ 1** (value position, `.param` substitution applies) | in `.op`: **no stamp** (the coupled inductors are shorts; a deck with and without the `K` line gives identical results). In `.tran`: all unordered inductor pairs are coupled with `M = k·√(\|Li·Lj\|)` (off-diagonal stamp + mutual flux seed, R21); no `i(Kn)` waveform |

Instance parameters: `m=` (multiplier, D/Q/S/J only — still rejected on
R/C/L/V/I and on `H`/`E`/`G`/`F` lines, which accept only their fixed
token forms), `area=` and the other documented parameters
(`netlist-subset.md`, "S2 — device lines" and "R8 — JFET").

**Behavioral E/G sources (R3)**: `E` and `G` also accept the expression
form `En n+ n- VALUE={expr}` / `Gn n+ n- VALUE={expr}` (`VALUE=`
case-insensitive, `=` required). The expression may reference node
voltages `V(n)`/`V(n1,n2)`, `.param`/subckt parameters (bare or `{braced}`),
the constants `pi` and `e`, and the functions `LOG`/`LN`, `EXP`,
`SQRT`, `PWR`/`pow`, `PWRS`,
`SGN`, `ATAN`, `ABS`, `URAMP`, `TANH`, `IF` plus the ternary `?:` and the
comparisons `< > <= >= == !=` (case-insensitive names). Operators:
`+ - * / ^ **` with C precedence (`^` binds tightest, unary minus looser
than `^`). Expressions are evaluated in `.op` with the Newton solver; a
deck with an expression source takes the nonlinear path. Function domain
errors (`LOG(-1)`, `SQRT(-1)`, division by ~0) report
`<value> out of range for '<func>'` (C wording, `ifeval.c:126`; `<value>`
is the Rust `f64` display, e.g. `inf`). Full contract:
`netlist-subset.md`, "R3 — `{param}` braces and `VALUE={expr}` expression
sources".

Rejected with clear errors:
MOSFETs, `.control`; model types other than
`d`/`npn`/`pnp`/`njf`/`pjf`/`sw`
(matched case-insensitively; `unknown model type '<tok>'`, quoted as
written); model/instance parameters outside the S2/R8 set
(`parameter '<tok>' not supported`,
`unknown instance parameter '<tok>'`).

### Numeric values and units

Real numbers, optional embedded SI suffix: `f/F` 1e-15, `p/P` 1e-12,
`n/N` 1e-9, `u/U/µ` 1e-6, `m` 1e-3, `k/K` 1e3, `M` 1e6, `g/G` 1e9, `t/T`
1e12, plus the multi-character suffixes `Meg` (1e6) and `Mil` (2.54e-5,
milli-inches; any case, must terminate the token).
Forms: plain/scientific (`4.7`, `2e-3`), suffixed (`4.7k`, `10u`, `1Meg`),
and mid-number (`1k5` = 1.5e3, `100u4` = 10.4µ; single-character suffixes
only). Trailing **letters** are ignored — after a single-character suffix
(`10PF` = 10p, `100nF` = 100n) and on values without any suffix (`320V` =
320, `-320V` = −320; C `inpeval.c:143-193`, restricted to letters so
`1k*2`/`320V4` stay invalid; consequence: `1e` = 1, `1a` = 1). Sign only at
the front. Values must be finite.

### Functional sources

`V`/`I` accept the transient function forms `SIN`/`SINE`, `PULSE`, `EXP`,
`PWL`, `SFFM`, `AM` (case-insensitive, at least 2 arguments) in the value
spec: `Vn a b [DC <v>] FUNC(<args>) [AC <v>]`, keywords in any order;
arguments may reference `.param`s. `PULSE(V1 V2 [Td] [Tr] [Tf] [Pw] [Per] [N])`:
the 7th argument is the **period** `Per`, the 8th the pulse count `N`
(`N > 0` ends the train after `N·Per`).

In `.op` the function is evaluated at **t = 0** (C `vsrcload.c:85-91`, matching LTspice's `.op` behaviour):
`SINE` → `Vo + Va·sin(Phase)` (phase in degrees), `PULSE` → `V1`, `EXP` →
`V1`, `SFFM`/`AM` → 0, `PWL` → the first value (interpolated if the first
breakpoint is negative). An explicit `DC <v>` wins over the function
(`vsrcload.c:75-83`); `AC <v>` is parsed but ignored. Unknown function,
too few arguments, unbalanced parentheses, or a bare value combined with a
function: clear errors (exact messages in `netlist-subset.md`,
"S1 — errors"). Full contract: `netlist-subset.md`, "Functional sources
(t=0 evaluation)".

In `.tran` (S3) the function is evaluated at the **current simulation time**
and **wins** over `DC <v>`; the pre-tran op evaluates it at t = 0 with the
C simulation-constant defaults (`netlist-subset.md`, "S3 — source functions
in `.tran`").

### `.options` keys (S1–S3)

Unknown key → error. Defaults in parentheses.

| key | default | | key | default |
| --- | --- | --- | --- | --- |
| `temp` | 300.15 | | `gmin` | 1e-12 |
| `tnom` | 300.15 | | `gshunt` | 0 |
| `reltol` | 1e-3 | | `gminsteps` | 1 |
| `abstol` | 1e-12 | | `gminfactor` | 10 |
| `vntol` | 1e-6 | | `itl1` | 100 |
| `chgtol` | 1e-14 | | `itl2` | 100 |
| `trtol` | 7.0 | | `srcsteps` (alias `itl6`) | 1 |
| `itl4` | 100 | | `maxord` | 2 |
| `method` | trap | | `noopiter` | off (flag) |
| | | | `pivtol` | 1e-13 |
| | | | `pivrel` | 1e-3 |

`pivtol` still tunes the S1 direct path (LU singularity threshold: a pivot
below it ⇒ `Err` "singular matrix…"). The nonlinear path (S2) additionally
uses: `reltol`/`abstol`/`vntol` (convergence test), `gmin`/`gshunt`/
`gminsteps`/`gminfactor` (gmin ladders; `gmin` also as the diode/BJT
conductance floor), `itl1` (Newton iteration limit), `itl2` (iteration
limit of the ladder passes), `srcsteps` (source-stepping steps),
`noopiter` (skip the first plain Newton pass), `temp` (device temperature,
K) and `tnom` (BJT/JFET model default).

The `.tran` path (S3) additionally uses: `itl4` (transient Newton
iteration limit), `maxord` (maximum integration order, clamped to [1, 6]
with a warning), `method` (integration method: `trap` — trapezoidal,
orders 1–2, the default — or `gear` — BDF corrector, R20; the order-raise
path reaches order 2 at most for both), `chgtol`/`trtol`
(truncation-error control, `netlist-subset.md`, "S3 — truncation error
control"), `reltol`/`abstol` (tolerances in `CKTterr`), `xmu`
(trapezoidal damping coefficient, default 0.5; trap order 2 becomes the
theta method — `xmu < 0.5` damps stiff ringing, `xmu >= 1` is rejected;
R20). `pivrel` remains stored. The `newtrunc` option is out of scope in
S3.

### Sign conventions (currents)

`i(name)` is positive flowing from terminal `a` to `b` (passive sign
convention). Consequence: a voltage source **delivering** power reads
**negative** (standard SPICE). Worked example: `V1 1 0 5`, `R1 1 0 1k` ⇒
`v(1)=5`, `i(R1)=+5e-3`, `i(V1)=−5e-3`.

S2 devices: `i(Dn)` is positive anode → cathode (a reverse-biased diode
therefore reads **negative**); `i(Qn)` is the collector current, positive
**into** the collector; `i(Sn)` is positive `pos` → `neg`; `i(Jn)` is
positive drain → source (R8).

T1a controlled sources: `i(Hn)`/`i(En)` are the branch currents, positive
`n+` → `n−` through the source (a source *delivering* power reads
**negative**); `i(Gn)`/`i(Fn)` are positive `n+` → `n−` and equal the
controlled current.

Subcircuit pin currents `i(<chain>:<port>)` (R17) are **not** device
currents: the value is positive when current flows **into** the
subcircuit through that pin, and is the sum of the terminal currents of
the instance's **own internal devices** at the pin net — the true
current that net delivers into the subcircuit, exact even when several
instances share a net. The pin currents of one instance sum to zero
when the subcircuit connects to the outside only through its pins — see
`netlist-subset.md` § "R17".

## Output

`SimulationResult.waveforms`, in this order:

1. `v(<node>)` for **every** node referenced by any device, in
   first-appearance order — including `v(0)` = 0.0 for the reference.
2. `i(<name>)` for **every** device, in netlist order (name as written;
   `K` devices are skipped — a mutual inductance has no current). In
   `.op`, `i(Cn)` = 0.0. In `.tran`, `i(Cn)` is the capacitor companion
   current (0 at the t = 0 dump, before the first trial step seeds it),
   and `i(In)` is the source-function value `f(t)` at the sample time when
   the line carries a function (else the plain value); `i(Ln)` and `i(Vn)`
   stay the branch current. See `netlist-subset.md` § "S3 — output".
3. `i(<chain>:<port>)` for **every** pin of every expanded `X`
   subcircuit instance, **appended** after the device currents, in
   instance expansion order (a nested instance follows its parent), each
   instance's pins in `.SUBCKT` port order. `<chain>` is the instance
   refdes as written (`.` between nested refdes); `<port>` is the
   1-based port number. The current is positive **into** the subcircuit;
    the pin currents of one instance sum to 0 when the subcircuit
    connects to the outside only through its pins.
   See `netlist-subset.md` § "R17 — Subcircuit pin currents".

For `.op` each waveform's `points` holds exactly **one** sample (the
operating point; conceptual axis point 0.0, `times = [0.0]`). For `.tran`
(S3) all waveforms share the `times` axis (`points[i]` = value at
`times[i]`); the axis is strictly increasing and contains t = 0 only
without `uic` (with `uic` the first dumped point is > 0); `Tstart` gates
the dump (`times[0] >= Tstart`). Two-node forms like
`v(n1,n2)` are not emitted — consumers compute differences.
`warnings` is empty unless a warn-and-continue diagnostic fired (S2/R8:
diode instance `m ≤ 0`, BJT model `is ≤ 0`, JFET model `fc > 0.95` /
instance `m ≤ 0`; S3: unknown `.ic` node, `maxord` clamp, PWL/SFFM/AM
source warnings).

## Errors

All failures return `Err(Error { message, line })`:

- `line` is the **1-based netlist line** for line-local errors (bad tokens,
  malformed lines), `None` for whole-netlist/solve-time errors. For a deck
  with `.include`/`.inc`/`.lib`, lines refer to the **combined post-splice
  deck** (see the statement table).
- `message` is a stable English sentence (tests assert them verbatim);
  the full tables with exact strings are in `netlist-subset.md`,
  "S1 — errors" and "S2 — errors". The ones a consumer is most likely to
  hit:

| Condition | Message (exact) |
| --- | --- |
| no `.op`/`.tran` in netlist | `no analysis specified — only '.op' is supported` |
| `.tran` with `Tstop <= 0` (S3) | `TSTOP is invalid, must be greater than zero.` |
| `.tran` with `Tstep < 0` (S3; `Tstep = 0` is accepted, divergence D10) | `TSTEP is invalid, must be greater than zero.` |
| `.tran` with `Tstart >= Tstop` (S3) | `TSTART is invalid, must be less than TSTOP.` |
| `.tran` with an unknown parameter token (S3, divergence D3: C warns+ignores) | `unknown parameter '<tok>' on '.tran'` |
| `.tran` + `.op` in one deck, or two `.tran` lines (S3) | `'.op' and '.tran' are mutually exclusive (one analysis per netlist)` / `.tran given more than once` |
| `.tran` step control hits `delmin` twice (S3, divergence D8) | `timestep too small during '.tran' — circuit may be unstable or contain a loop of ideal elements` |
| no element touches `0`/`gnd` | `circuit has no reference node '0' (or 'gnd')` |
| singular matrix in solve | `singular matrix in .op — a node has no DC path to the reference, or ideal voltage sources form a loop without resistance` |
| unknown device prefix | `unrecognized device '<token>'` |
| unsupported dot-statement | `unsupported statement '<stmt>' (not yet implemented)` |
| non-numeric value | `invalid value '<token>'` |
| R/C/L value ≤ 0 | `'<name>: resistance value must be > 0'` (likewise `capacitance`, `inductance`) |
| unknown `.options` key | `unknown .options key '<key>'` |
| `method` value other than `trap`/`gear` (R20, matched case-insensitively) | `invalid option value '<v>' for key 'method' (expected 'trap' or 'gear')` |
| duplicate device name | `duplicate device name '<name>'` |
| D/Q/S/J line names an undeclared or wrong-type model (S2/R8) | `unknown model '<tok>'` |
| model/instance parameter outside the S2 set (S2) | `parameter '<tok>' not supported` |
| unknown model-line parameter (S2) | `unrecognized parameter '<tok>'` |
| unknown instance parameter (S2) | `unknown instance parameter '<tok>'` |
| `D` line with a 3rd (thermal) node (S2) | `diode thermal (3rd) node not supported` |
| unsupported BJT model level (S2) | `model level <n> not supported` (level 4/9: `model level <n> (VBIC) not supported`) |
| unsupported diode model level (S2) | `diode model level <n> not supported` |
| unsupported JFET model level (R8; every level except absent/0/1) | `jfet model level <n> not supported` |
| duplicate model name (S2) | `duplicate model name '<name>'` |
| `.model` type other than `d`/`npn`/`pnp`/`njf`/`pjf`/`sw` (S2/R8, matched case-insensitively) | `unknown model type '<tok>'` (quoted as written) |
| all convergence ladders failed (S2) | `operating point did not converge` |
| missing gain on an `H`/`E`/`G`/`F` line (T1a) | `'<name>': missing gain` |
| extra parameter token on an `H`/`E`/`G`/`F` line (T1a) | `'<name>': unknown parameter '<tok>'` |
| `H`/`F` control token is not a declared `V`/`H`/`E` source (T1a) | `'<name>': unknown controlling source '<ctrl>'` |
| `H` with `n+ == n−` (T1a) | `instance '<name>' is a shorted CCVS` |
| `E` with `n+ == n−` (T1a) | `instance '<name>' is a shorted VCVS` |
| malformed `.param` line (T1a) | `invalid .param line: '<line>'` |
| invalid `.param` name (T1a) | `invalid parameter name '<name>'` |
| `.param` value fails both the plain and the expression grammar (R6, e.g. `1k*2`) | `invalid value '<tok>'` |
| `.param` value references an undefined parameter (R6) | `unknown parameter '<name>' in expression` |
| `.param` definitions form a dependency cycle (R6) | `parametric cycle involving '<names>'` |
| `V(...)`/node voltage inside a `.param` expression (R6) | `node voltage '<n>' is not allowed in .param expressions` |
| undefined parameter name at a non-`.param` value position (T1a) | `invalid value '<tok>'` |
| `.ends` with no enclosing `.subckt` (T1b) | `misplaced .ends line` |
| `.subckt` never closed by `.ends` (T1b) | `no .ends line for subcircuit '<name>'` |
| duplicate `.subckt` name (T1b) | `duplicate subcircuit name '<name>'` |
| `.subckt` without a name (T1b) | `not a valid subcircuit line: '<line>'` |
| `X` names an undefined subcircuit (T1b) | `unknown subcircuit '<name>'` |
| wrong number of `X` port nodes (T1b) | `too few/too many actual ports for subcircuit '<name>' (instance '<ref>')` |
| formal or injected-valueless parameter used in body has no value (T1b) | `subcircuit '<name>' parameter '<p>' has no value (instance '<ref>')` |
| infinite (transitive) subcircuit recursion (T1b) | `infinite subcircuit recursion: '<name>' (instance '<ref>')` |
| `K` reference is not a declared `L` device (R11) | `<name>: coupling to non-existent inductor <ind>` |
| `K` lists the same inductor twice in one line (R16) | `<name>: duplicate inductor reference '<ind>'` |
| `K` coupling coefficient outside −1..1 (R11; divergence from C's warn-only, user decision) | `<name>: coupling coefficient '<tok>' out of range (-1..1)` |
| `Rser` on an `L` line negative or non-finite (R15) | `<name>: Rser value must be >= 0` |
| include keyword without a filename token | `include filename missing` |
| include file not found, unreadable, or a directory | `include file not found '<path>'` (the token as written) |
| include cycle (resolved path already on the include stack) | `circular include: '<path>'` (the resolved path) |

Display format: `message`, or `message (line N)` when `line` is set —
`eprintln!("{e}")` is safe for user-facing diagnostics.

**Collect mode (`simulate_collect`, R10):** the same errors are collected
into a `Vec<Error>` instead of returning the first one — sorted by `line`
(`None` first), deduplicated by `(message, line)`, capped at 50 distinct
errors. Parsing recovers per error (the offending line/instance is
skipped; a failed include leaves a placeholder line so numbering stays
deck-based) and the collected errors are reported in **deck line order**,
relaxing the fail-fast error precedence. A deck with any collected error
is never solved; solver errors remain single-error (one-element `Vec`,
`line: None`). Contract and recovery rules: `netlist-subset.md`, "R10 —
Multi-error collection at the parse level".

## WASM

- The crates are WASM-compatible **today**: zero external dependencies, no
  native-only APIs; they compile to `wasm32-unknown-unknown`.
- A JS-facing facade (wasm-bindgen crate) and a self-contained prebuilt
  `dist/` WASM package (the "black box" alternative: no Rust toolchain
  needed in the consuming app) are planned for **stage S6** — see
  `porting-plan.md`. This spec will document the JS/`dist/` contract then.
