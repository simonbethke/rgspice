# rgspice

A Rust port of **[ngspice]**, the SPICE analog circuit simulator (derived
from SPICE3). rgspice parses SPICE netlists, assembles the modified nodal
analysis (MNA) system, and solves it — currently the **DC operating point
(`.op`) analysis** — with pure, dependency-free Rust.

- **Zero external dependencies.** `rgspice-sim` depends only on
  `rgspice-core`, which depends on nothing. No transitive crates.
- **Safe Rust.** No `unsafe`, no panics on user input — every bad netlist
  produces a clear, structured error with a line number.
- **Faithful to the reference.** Device models, the Newton + gmin /
  source-stepping convergence ladder, and error semantics are ported
  1:1 from the ngspice C sources; deliberate divergences are documented.
- **Structured output only.** Results are numeric waveforms
  (`v(2) = 4`, `i(R1) = 0.001`), never ngspice log text.

## Based on ngspice

rgspice exists to re-create [ngspice][] in Rust. The ngspice C source is
the ground truth for all semantics: when Rust behavior and C behavior
disagree, the C code wins unless a divergence is explicitly documented in
[`docs/netlist-subset.md`](docs/netlist-subset.md).

The ngspice sources are **not part of this repository**. For development
and reference, keep a local clone next to the crates (it is git-ignored):

```sh
git clone https://github.com/ngspice/ngspice ngspice-ngspice
```

- Upstream project: <https://ngspice.sourceforge.io/> — source mirror:
  <https://github.com/ngspice/ngspice>
- ngspice is distributed under the **Modified BSD (BSD 3-Clause)** license
  (Copyright © ngspice team). rgspice is a derivative work and carries the
  same license; see [LICENSE](LICENSE).

## Current scope

One analysis: **`.op`** — the DC operating point.

| Area | Supported |
| --- | --- |
| Linear elements | `R`, `C`, `L` (incl. LTspice `Rser=` ESR), `V`, `I` |
| Nonlinear devices | diodes (`D`, level 1), BJTs (`Q`, npn/pnp), JFETs (`J`, njf/pjf, level 1), voltage-controlled switches (`S`) |
| Controlled sources | `H` (CCVS), `E` (VCVS), `G` (VCCS), `F` (CCCS) |
| Behavioral sources | `E`/`G` with `VALUE={expr}` (LTspice-style expression language: `V(n)`, `LOG`/`EXP`/`SQRT`/`IF`/…, ternary `?:`) |
| Parameters | `.param` with expressions, `{param}` brace substitution, built-ins `gmin`/`temp`/`time`/`tnom` |
| Subcircuits | `.subckt`/`.ends` with `X` instances, formal parameters, instance overrides, parse-time flattening |
| Mutual inductance | `K` lines (validated; no DC stamp, as in ngspice) |
| Includes | `.include` / `.inc` / `.lib` |
| Options | `.options` (solver tolerances, `gmin`, …), `.temp` |
| LTspice compatibility | case-insensitive `.model` lines, unit suffixes (`10PF`, `1Meg`, `µ`, …), functional source values at t = 0 |
| Errors | fail-fast (`simulate`) and multi-error collection (`simulate_collect`) |

**Not yet implemented:** `.tran`, `.dc`, `.ac`, `.tf`, `.pz`, MOSFETs,
`.measure`, `.ic`. Unsupported input fails with a clear error, never
silently. Roadmap and stage status: [`docs/porting-plan.md`](docs/porting-plan.md).

## Quick start

```toml
[dependencies]
rgspice-sim = { git = "https://github.com/simonbethke/rgspice" }
```

> Pre-1.0: the crates are not published on crates.io yet. Use a git or
> path dependency and pin the revision.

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
        Err(e) => eprintln!("{e}"), // e.g. "singular matrix in .op — ..."
    }
}
```

Output:

```
title: Some("Divider")
v(1) = 5
v(0) = 0
v(2) = 4
i(V1) = -0.001
i(R1) = 0.001
i(R2) = 0.001
```

Depend on **`rgspice-sim` only** — it re-exports the entire public API
(`simulate`, `simulate_collect`, `SimulationResult`, `Waveform`, `Error`).
The full integration contract is [`docs/spec.md`](docs/spec.md).

## Crate layout

| Crate | Role |
| --- | --- |
| [`rgspice-sim`](rgspice-sim/) | Public API facade — the crate external projects depend on |
| [`rgspice-core`](rgspice-core/) | Implementation: netlist parser, MNA assembly, dense LU solver, `.op` analysis (internal) |

## Building and testing

Requires a stable Rust toolchain (edition 2021). No C toolchain needed.

```sh
cargo build
cargo test          # 285 tests, all hand-computed against the C reference
cargo clippy --all-targets -- -D warnings
```

## Documentation

All project knowledge lives in [`docs/`](docs/):

| File | Content |
| --- | --- |
| [`docs/spec.md`](docs/spec.md) | Consumer-facing integration spec for `rgspice-sim` |
| [`docs/netlist-subset.md`](docs/netlist-subset.md) | The normative netlist contract: grammar, device semantics, solver protocol, errors, test cases |
| [`docs/porting-plan.md`](docs/porting-plan.md) | Stage plan (S1–S6, T1–T5) and status |
| [`docs/documentation.md`](docs/documentation.md) | Project index, current state, changelog |
| [`docs/reference/`](docs/reference/) | High-level write-up of the ngspice C architecture |

## License

BSD 3-Clause — see [LICENSE](LICENSE). rgspice is a port of
[ngspice][] (Copyright © ngspice team, Modified BSD license); the
upstream copyright notice is retained.

[ngspice]: https://ngspice.sourceforge.io/