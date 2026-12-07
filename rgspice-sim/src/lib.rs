//! `rgspice-sim` — the public simulation API.
//!
//! Stages S1–S2 expose `simulate(netlist)` and the R10 multi-error
//! variant `simulate_collect(netlist)` over `rgspice-core`
//! (`.op` with linear R/C/L/V/I and nonlinear D/Q/J/S devices).
//! Structured `Waveform`s are returned — never ngspice log
//! text (see `docs/porting-plan.md`, "Deliverable architecture").

pub use rgspice_core::{simulate, simulate_collect, Error, Result, SimulationResult, Waveform};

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
        assert_eq!(
            e.message,
            "no analysis specified — stage S1 supports only '.op'"
        );
    }

    #[test]
    fn facade_collects_errors() {
        // R10 re-export smoke test: two parse errors are collected (deck
        // line order) instead of the first one aborting.
        let errs = simulate_collect("R1 1 0 xyz\nR2 2 0\n").unwrap_err();
        assert_eq!(errs.len(), 2);
        assert_eq!(errs[0].message, "invalid value 'xyz'");
        assert_eq!(errs[0].line, Some(1));
        assert_eq!(errs[1].message, "not a valid device line: 'R2 2 0'");
        assert_eq!(errs[1].line, Some(2));
    }
}
