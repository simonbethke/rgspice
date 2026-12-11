//! R24 synthetic stiff repro: a minimal E182CC push-pull output stage
//! (XV11/XV12) driving 1600 H windings into a 1 H secondary, to isolate the
//! `.tran` divergence mechanism under **default options** (plain trap).
//!
//! This is the "synthetic stiff limit-cycle deck" the R24 verification plan
//! (`docs/open-tasks.md`) asks for. It reproduces the essential ingredients of
//! the Lumex output stage that the divergence localizes to:
//! - the E182CC behavioral tube (EXP/`log` transfer, can overflow on a
//!   Newton iterate),
//! - the 1600 H push-pull windings (`Rser=10`) with k=1 coupling to the
//!   1 H secondary + 15 Ω load (inductive kickback),
//! - the grid-bias diode `dx` with `cjo=10p tt=1n` (the leading candidate
//!   discrepancy: C stamps depletion + diffusion charge, rgspice is purely
//!   resistive),
//! - a 1 kHz drive that locks the limit cycle.
//!
//! Simplified drive (Option 1): the output grids are driven directly by
//! anti-phase sine sources. The real deck drives them through the
//! voltage-amplifier chain (V5 → C24/C21 → R42/R43); if this simplified drive
//! fails to reproduce the divergence, fall back to an extracted C waveform.
//!
//! Diagnostic — run explicitly in release:
//! `cargo test -p rgspice-core --release -- --ignored --nocapture stiff_repro`

use std::time::Instant;

/// The synthetic stiff repro deck (CRLF line endings, matching the fixture).
fn repro_deck() -> String {
    [
        "* R24 synthetic stiff repro - E182CC push-pull output stage (XV11/XV12)",
        "* Simplified anti-phase sine grid drive (Option 1)",
        "V11drv V11_G 0 SINE(0 20 1k)",
        "V12drv V12_G 0 SINE(0 -20 1k)",
        "XV11 V11_P V11_G OUT_K2 E182CC",
        "XV12 V12_P V12_G OUT_K2 E182CC",
        "R45 OUT_K2 0 470",
        "C26 OUT_K2 0 1000u",
        "L3 V11_P B1 1600 Rser=10",
        "L4 B1 V12_P 1600 Rser=10",
        "L6 0 OUT2 1 Rser=10",
        "R47 OUT2 0 15",
        "K2 L3 L4 L6 1",
        "V2 B1 0 320V",
        ".tran 100u 0.5 0",
        ".subckt E182CC 1 2 3",
        "+ params: mu=24 ex=1.7 kg1=75 kp=320 kvb=300 rgi=2k",
        "+ ccg=2.3p cgp=2.4p ccp=.9p",
        "e1 7 0 value=",
        "+{v(1,3)/kp*log(1+exp(kp*(1/mu+v(2,3)/sqrt(kvb+v(1,3)*v(1,3)))))}",
        "re1 7 0 1g",
        "g1 1 3 value= {(pwr(v(7),ex)+pwrs(v(7),ex))/kg1}",
        "rcp 1 3 1g",
        "c1 2 3 {ccg}",
        "c2 1 2 {cgp}",
        "c3 1 3 {ccp}",
        "r1 2 5 {rgi}",
        "d3 5 3 dx",
        ".model dx d(is=1n rs=1 cjo=10pf tt=1n)",
        ".ends",
    ]
    .join("\r\n")
}

/// The deck to simulate: the built-in repro, or a variant file given by the
/// `RGSPICE_REPRO_DECK` environment variable (used for R24 bisection sweeps).
fn load_deck() -> String {
    match std::env::var("RGSPICE_REPRO_DECK") {
        Ok(path) => std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read deck {path}: {e}")),
        Err(_) => repro_deck(),
    }
}

#[test]
#[ignore = "R24 synthetic stiff repro — run explicitly in release"]
fn stiff_repro_default_options() {
    let input = load_deck();
    let mut last_t = 0.0;
    let mut last_points = 0usize;
    let t0 = Instant::now();
    let result = rgspice_core::simulate_with_progress(&input, &mut |p| {
        last_t = p.time;
        last_points = p.points;
    });
    let wall = t0.elapsed().as_secs_f64();
    match result {
        Ok(r) => {
            println!(
                "COMPLETED: {} waveforms, {} timepoints, wall {:.2}s",
                r.waveforms.len(),
                r.times.len(),
                wall
            );
            // Report the plate-node swing (limit-cycle amplitude check).
            for w in &r.waveforms {
                let lower = w.name.to_lowercase();
                if lower.contains("11_p") || lower.contains("12_p") {
                    let (mn, mx) = w.points.iter().fold(
                        (f64::MAX, f64::MIN),
                        |(a, b), &v| (a.min(v), b.max(v)),
                    );
                    println!(
                        "  {} range: {:.3} .. {:.3} V",
                        w.name, mn, mx
                    );
                }
            }
            // Optional trajectory dump for the C-vs-rgspice drift comparison:
            // `RGSPICE_REPRO_DUMP` = output TSV path, `RGSPICE_REPRO_DUMPNODE`
            // = node name (default `V11_P`).
            if let Ok(path) = std::env::var("RGSPICE_REPRO_DUMP") {
                let node = std::env::var("RGSPICE_REPRO_DUMPNODE")
                    .unwrap_or_else(|_| "V11_P".to_string());
                let wrapped = format!("v({node})");
                let w = r
                    .waveforms
                    .iter()
                    .find(|w| {
                        w.name.eq_ignore_ascii_case(&node)
                            || w.name.eq_ignore_ascii_case(&wrapped)
                    })
                    .unwrap_or_else(|| panic!("node {node} not in the dump"));
                let mut out = String::from("time\tvalue\n");
                for (i, t) in r.times.iter().enumerate() {
                    out.push_str(&format!("{t}\t{}\n", w.points[i]));
                }
                std::fs::write(&path, out).expect("write dump");
                println!("  dumped {} ({} points) to {path}", w.name, r.times.len());
            }
        }
        Err(e) => {
            println!(
                "COLLAPSED: {} | last progress t≈{:.4}s ({} points) | wall {:.2}s",
                e.message, last_t, last_points, wall
            );
        }
    }
}