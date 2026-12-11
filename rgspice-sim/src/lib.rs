//! `rgspice-sim` — the public simulation API.
//!
//! Exposes `simulate(netlist)`, the multi-error variant
//! `simulate_collect(netlist)` and the progress-observing variant
//! `simulate_with_progress(netlist, progress)` over `rgspice-core`
//! (`.op` with linear R/C/L/V/I and nonlinear D/Q/J/S devices).
//! Structured `Waveform`s are returned — never ngspice log
//! text.

pub use rgspice_core::{
    simulate, simulate_collect, simulate_with_progress, Error, Result, SimulationResult,
    TranProgress, Waveform,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facade_runs_op() {
        let r = simulate("*.op smoke\n.op\nR1 1 0 1k\nV1 1 0 5\n").unwrap();
        let v1 = &r.waveforms[0];
        assert_eq!(v1.name, "v(1)");
        assert!((v1.points[0] - 5.0).abs() < 1e-9);
    }

    #[test]
    fn facade_reports_errors() {
        let e = simulate("R1 1 0 1k\n").unwrap_err();
        assert_eq!(e.message, "no analysis specified — only '.op' is supported");
    }

    #[test]
    fn facade_collects_errors() {
        // Multi-error re-export smoke test: two parse errors are collected
        // (deck line order) instead of the first one aborting.
        let errs = simulate_collect("deck\nR1 1 0 xyz\nR2 2 0\n").unwrap_err();
        assert_eq!(errs.len(), 2);
        assert_eq!(errs[0].message, "invalid value 'xyz'");
        assert_eq!(errs[0].line, Some(2));
        assert_eq!(errs[1].message, "not a valid device line: 'R2 2 0'");
        assert_eq!(errs[1].line, Some(3));
    }

    #[test]
    fn facade_progress_smoke() {
        // R22 re-export smoke test: the first sample sits at t = 0 and
        // carries the deck's Tstop; the run completes normally.
        let mut samples = 0;
        let mut first: Option<TranProgress> = None;
        let r = simulate_with_progress(
            "*.tran smoke\nV1 1 0 PULSE(0 5 0 1n 1n 1 10)\nR1 1 2 1k\nC1 2 0 1u\n.tran 1u 10u\n",
            &mut |p| {
                if first.is_none() {
                    first = Some(p);
                }
                samples += 1;
            },
        )
        .unwrap();
        let p = first.expect("no progress sample");
        assert_eq!(p.time, 0.0);
        // The unit-suffix parse of `10u` lands one ulp below 10e-6.
        assert!((p.tstop - 10e-6).abs() < 1e-18, "tstop={}", p.tstop);
        assert_eq!(p.points, 0);
        assert!(samples >= 1);
        assert!(!r.times.is_empty());
    }
}
