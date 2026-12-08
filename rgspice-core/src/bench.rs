//! R18 — `.op` solver performance bench harness (test-only).
//!
//! Two ignored tests drive the harness; both print a wall-clock report and
//! (for nonlinear circuits) the load/expr/factor time split from the
//! solver's `BenchCounters`:
//!
//! - `bench_netlist_file` — reads the netlist from the `RGSPICE_BENCH_NETLIST`
//!   environment variable. This is the companion-project fixture slot: the
//!   webspice generator serializes its generated netlist (the whole `.op`
//!   task is the netlist text — no separate serialization format) into a
//!   file (e.g. `lumex.net`) and points the variable at it.
//! - `bench_synth_tubes` — a synthetic MaxTubes-style tube circuit built by
//!   [`synth_tubes`]; instance count from `RGSPICE_BENCH_TUBES` (default
//!   48). Used for profiling without the companion fixture.
//!
//! Run in release mode (debug numbers are not meaningful):
//!
//! ```text
//! cargo test -p rgspice-core --release -- --ignored --nocapture bench_
//! ```
//!
//! Optional environment: `RGSPICE_BENCH_RUNS` (default 5) — repeated
//! `simulate` runs per report; the min/median/max wall times are printed.
//! The breakdown counters come from one additional `nonlinear::solve` run.

use std::time::Instant;

use crate::nonlinear;
use crate::parser;

/// Parse the netlist and run the full `.op` pipeline `runs` times, then run
/// `nonlinear::solve` once more for the load/expr/factor split, and print the
/// report. Panics on a parse/solve error (the fixtures are valid).
fn report(label: &str, input: &str, runs: usize) {
    // Parse-only time (the R18 evidence expects parse to be negligible).
    let mut parse_best = u128::MAX;
    for _ in 0..3 {
        let t = Instant::now();
        let circuit =
            parser::parse(input).unwrap_or_else(|e| panic!("parse failed: {}", e.message));
        parse_best = parse_best.min(t.elapsed().as_nanos());
        drop(circuit);
    }

    // Wall time of the full `simulate` pipeline.
    let mut walls = Vec::with_capacity(runs);
    for _ in 0..runs {
        let t = Instant::now();
        let r = crate::simulate(input).unwrap_or_else(|e| panic!("simulate failed: {}", e.message));
        walls.push((t.elapsed().as_nanos(), r.waveforms.len()));
    }
    walls.sort_by_key(|&(ns, _)| ns);
    let (wall_min, n_waves) = walls[0];
    let wall_med = walls[walls.len() / 2].0;
    let wall_max = walls[walls.len() - 1].0;

    // Breakdown: one dedicated nonlinear solve. Linear circuits take the S1
    // direct path (no counters) — reported as such.
    let circuit = parser::parse(input).unwrap();
    let nonlinear = circuit.devices.iter().any(|d| {
        matches!(
            d,
            crate::netlist::Device::Diode(_)
                | crate::netlist::Device::Bjt(_)
                | crate::netlist::Device::Jfet(_)
                | crate::netlist::Device::Switch(_)
                | crate::netlist::Device::Expression(_)
        )
    });
    let breakdown = if nonlinear {
        let sol = nonlinear::solve(&circuit).unwrap();
        let b = sol.bench;
        Some((b, sol.x.len()))
    } else {
        None
    };

    println!("rgspice .op bench — {label}");
    println!("  runs: {runs}, waveforms: {n_waves}");
    println!("  parse:   {:.2} ms (best of 3)", parse_best as f64 / 1e6);
    println!(
        "  simulate wall: min {:.1} ms | med {:.1} ms | max {:.1} ms",
        wall_min as f64 / 1e6,
        wall_med as f64 / 1e6,
        wall_max as f64 / 1e6
    );
    if let Some((b, n)) = breakdown {
        let total = (b.load_ns + b.expression_ns + b.factor_ns).max(1);
        let pct = |ns: u128| ns as f64 * 100.0 / total as f64;
        println!("  matrix n: {n}, linear solves: {}", b.solves);
        println!(
            "  load:   {:.1} ms ({:.0}%)",
            b.load_ns as f64 / 1e6,
            pct(b.load_ns)
        );
        println!(
            "  expr:   {:.1} ms ({:.0}%)  (VALUE={{expr}} eval + differentiate)",
            b.expression_ns as f64 / 1e6,
            pct(b.expression_ns)
        );
        println!(
            "  factor: {:.1} ms ({:.0}%)  (LU factor/refactor + solve_factorized)",
            b.factor_ns as f64 / 1e6,
            pct(b.factor_ns)
        );
    } else {
        println!("  breakdown: n/a (linear S1 direct path)");
    }
}

/// Synthetic MaxTubes-style tube bench netlist (R18 profiling fixture):
/// `k` instances of a triode subckt (an `E` gain stage + two `G` plate
/// current sources with `PWR`/`LOG` terms, grid leak), each with a grid
/// bias and a plate load. Structure mirrors `webspice/Lumex.asc`-class
/// circuits (many subckt instances with behavioral sources); the numbers
/// are not golden values.
pub(crate) fn synth_tubes(k: usize) -> String {
    let mut s = String::with_capacity(k * 200 + 400);
    s.push_str(".op\n.title synthetic tube bench (R18)\n");
    s.push_str(".subckt triode g p k\n");
    s.push_str("Rg g k 1meg\n");
    s.push_str("E1 e 0 VALUE={MU*V(g,k)}\n");
    s.push_str("G1 p k VALUE={KG1*PWR(V(e,0),EX)}\n");
    s.push_str("G2 p k VALUE={KG2*LOG(1+PWR(V(e,0),0.25))}\n");
    s.push_str(".ends\n");
    for i in 0..k {
        s.push_str(&format!("Vg{i} g{i} 0 0.4\n"));
        s.push_str(&format!("Vp{i} vp{i} 0 250\n"));
        s.push_str(&format!("Rp{i} vp{i} p{i} 10k\n"));
        s.push_str(&format!(
            "x{i} g{i} p{i} 0 triode MU=100 EX=1.4 KG1=0.00002 KG2=0.000005\n"
        ));
    }
    s
}

fn bench_runs() -> usize {
    std::env::var("RGSPICE_BENCH_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5)
}

#[test]
#[ignore = "R18 bench harness — run in release with RGSPICE_BENCH_NETLIST set"]
fn bench_netlist_file() {
    let path = std::env::var("RGSPICE_BENCH_NETLIST")
        .expect("set RGSPICE_BENCH_NETLIST=<netlist file> (the companion fixture slot)");
    let input =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
    let label = format!("netlist file {path}");
    report(&label, &input, bench_runs());
}

/// Wall-clock regression assertion for the synthetic tube bench (R18):
/// ignored like the other harness tests — run in release mode, where the
/// timings are meaningful. Asserts that the best of `runs` simulate walls
/// stays under a generous budget (default 250 ms for 48 tubes: measured
/// 17.4 ms on the 2026-12-07 profiling host, so ~14× headroom for slower
/// machines); override with `RGSPICE_BENCH_BUDGET_MS`. The `.op` results
/// themselves stay guarded by the exact-value `t3_expr_*`/LU/MNA tests.
#[test]
#[ignore = "R18 bench regression — run in release"]
fn bench_regression_synth() {
    let k = std::env::var("RGSPICE_BENCH_TUBES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(48);
    let budget_ms: f64 = std::env::var("RGSPICE_BENCH_BUDGET_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(250.0);
    let input = synth_tubes(k);
    let runs = bench_runs();
    let mut best = u128::MAX;
    for _ in 0..runs {
        let t = Instant::now();
        crate::simulate(&input).unwrap_or_else(|e| panic!("simulate failed: {}", e.message));
        best = best.min(t.elapsed().as_nanos());
    }
    let best_ms = best as f64 / 1e6;
    assert!(
        best_ms <= budget_ms,
        "synthetic tube .op regression: best of {runs} runs {best_ms:.1} ms exceeds the budget {budget_ms:.0} ms"
    );
    println!(
        "rgspice .op regression — synthetic {k}-tube: best of {runs} runs {best_ms:.1} ms (budget {budget_ms:.0} ms)"
    );
}

#[test]
#[ignore = "R18 bench harness — synthetic tube fixture"]
fn bench_synth_tubes() {
    let k = std::env::var("RGSPICE_BENCH_TUBES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(48);
    let input = synth_tubes(k);
    report(
        &format!("synthetic tube circuit ({k} instances)"),
        &input,
        bench_runs(),
    );
}
