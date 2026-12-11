//! S3 `.tran` transient analysis: RC/LC dynamics, source functions at the
//! current time, `.ic` seeding, step control, validation and the shared time
//! axis (docs `netlist-subset.md`, "S3 — required test cases").

use super::common::{close, expect_err, nl, parsed, waveform_value};
use crate::{simulate, simulate_with_progress, SimulationResult, TranProgress};

/// All samples of waveform `name` (panics with the available names).
fn pts<'a>(r: &'a SimulationResult, name: &str) -> &'a [f64] {
    r.waveforms
        .iter()
        .find(|w| w.name == name)
        .map(|w| w.points.as_slice())
        .unwrap_or_else(|| {
            panic!(
                "waveform '{name}' missing (have {:?})",
                r.waveforms.iter().map(|w| &w.name).collect::<Vec<_>>()
            )
        })
}

/// The backward-Euler residual of step `k`: `i(R) − C(v2_k − v2_{k−1})/h`.
/// Exact (to LU precision) for an order-1 step of the R=1k / C=1u deck.
fn be_residual(r: &SimulationResult, k: usize) -> f64 {
    let v1 = pts(r, "v(1)");
    let v2 = pts(r, "v(2)");
    let h = r.times[k] - r.times[k - 1];
    (v1[k] - v2[k]) / 1000.0 - 1e-6 * (v2[k] - v2[k - 1]) / h
}

/// The order-2 trapezoidal residual of step `k`:
/// `i(R)_k − (2C(v2_k − v2_{k−1})/h − i(R)_{k−1})`. The cap branch current
/// equals the stored `ccap0`, and `ccap0_{k−1}` is observable as the
/// previous step's resistor current — regardless of the order that produced
/// it. Exact for an order-2 step.
fn trap2_residual(r: &SimulationResult, k: usize) -> f64 {
    let v1 = pts(r, "v(1)");
    let v2 = pts(r, "v(2)");
    let h = r.times[k] - r.times[k - 1];
    let i_prev = (v1[k - 1] - v2[k - 1]) / 1000.0;
    (v1[k] - v2[k]) / 1000.0 - (2.0 * 1e-6 * (v2[k] - v2[k - 1]) / h - i_prev)
}

/// #1 — RC step response vs the analytic curve; t = 0 dumped without uic.
#[test]
fn tran_rc_charging_analytic() {
    let r = simulate(&nl(&[
        ".tran 1u 10u",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    // No `uic`: t = 0 is dumped and the cap starts uncharged.
    assert_eq!(r.times[0], 0.0);
    let v2 = pts(&r, "v(2)");
    assert_eq!(v2.len(), r.times.len());
    assert!(close(v2[0], 0.0));
    // The PULSE (PW = 1, no N) holds 5 V over the whole run: an RC step
    // response 5(1 − e^(−t/RC)) with RC = 1 ms. maxStep = 200 ns keeps the
    // trapezoid close to the analytic curve.
    for (t, v) in r.times.iter().zip(v2) {
        let analytic = 5.0 * (1.0 - (-t / 1e-3).exp());
        assert!(
            (v - analytic).abs() <= 1e-4,
            "t={t}: v(2)={v}, analytic={analytic}"
        );
    }
    // Monotone charging; the final value sits at 5(1 − e^(−0.01)) ≈ 0.0498.
    assert!(v2.windows(2).all(|w| w[1] >= w[0]));
    let last = 5.0 * (1.0 - (-10e-6f64 / 1e-3).exp());
    assert!((v2[v2.len() - 1] - last).abs() <= 1e-4);
}

/// #2 — `uic` skips the t = 0 dump; `.ic` seeds the cap at 1 V.
#[test]
fn tran_rc_uic_no_t0() {
    let r = simulate(&nl(&[
        ".tran 1u 10u uic",
        ".ic V(2) = 1",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    // `uic`: t = 0 is not dumped.
    assert!(r.times[0] > 0.0, "times[0]={}", r.times[0]);
    let v2 = pts(&r, "v(2)");
    // The cap starts at the 1 V ic and charges toward 5 V:
    // v(t) = 5 − 4 e^(−t/RC).
    assert!(v2[0] > 1.0 && v2[0] < 1.001, "v(2)[0]={}", v2[0]);
    for (t, v) in r.times.iter().zip(v2) {
        let analytic = 5.0 - 4.0 * (-t / 1e-3).exp();
        assert!(
            (v - analytic).abs() <= 1e-4,
            "t={t}: v(2)={v}, analytic={analytic}"
        );
    }
    assert!(v2.windows(2).all(|w| w[1] >= w[0]));
}

/// #3 — `.ic` without `uic` pins the op solution; the history seeds at 2 V.
#[test]
fn tran_ic_op_pinning() {
    let r = simulate(&nl(&[
        ".tran 1u 10u",
        ".ic V(2) = 2",
        "V1 1 0 5",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    assert_eq!(r.times[0], 0.0);
    let v2 = pts(&r, "v(2)");
    // The pre-tran op pins v(2) at the ic value (the 1e10 stamp leaves a
    // ~1e-13 error through R1).
    assert!((v2[0] - 2.0).abs() <= 1e-6, "v(2)[0]={}", v2[0]);
    // The history is seeded at 2 V: v(2) charges from 2 toward 5,
    // v(t) = 5 − 3 e^(−t/RC); no jump beyond the RC update.
    for (t, v) in r.times.iter().zip(v2) {
        let analytic = 5.0 - 3.0 * (-t / 1e-3).exp();
        assert!(
            (v - analytic).abs() <= 1e-4,
            "t={t}: v(2)={v}, analytic={analytic}"
        );
    }
}

/// #4 — `.ic` on an unknown node warns and is ignored; the run completes.
#[test]
fn tran_ic_unknown_node_warns() {
    let r = simulate(&nl(&[
        ".tran 1u 10u",
        ".ic V(nosuch) = 5",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    assert!(
        r.warnings
            .iter()
            .any(|w| w == "IC on non-existent node 'nosuch', ignored"),
        "warnings={:?}",
        r.warnings
    );
    // No pinning: the cap charges from 0 like test #1.
    let v2 = pts(&r, "v(2)");
    assert!(close(v2[0], 0.0));
    for (t, v) in r.times.iter().zip(v2) {
        let analytic = 5.0 * (1.0 - (-t / 1e-3).exp());
        assert!((v - analytic).abs() <= 1e-4, "t={t}: v(2)={v}");
    }
}

/// #5 — a finite pulse train (N = 3) ends; the source holds 0 V afterwards
/// and the cap decays monotonically.
#[test]
fn tran_pulse_train_ends() {
    let r = simulate(&nl(&[
        ".tran 1u 10u",
        "V1 1 0 PULSE(0 5 0 1n 1n 1u 2u 3)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    let v1 = pts(&r, "v(1)");
    let v2 = pts(&r, "v(2)");
    // N = 3, PER = 2 u: past 3 periods (6 u) the source holds V1 = 0.
    for (t, v) in r.times.iter().zip(v1) {
        if *t > 6e-6 {
            assert!(v.abs() <= 1e-12, "t={t}: v(1)={v} after the train");
        }
    }
    // The cap charged during the train and decays afterwards (monotone
    // discharge through R1 toward the 0 V source).
    let peak = v2.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    assert!(peak > 5e-3, "peak v(2)={peak}");
    let start = r.times.iter().position(|t| *t >= 7.5e-6).unwrap();
    assert!(
        v2[start..].windows(2).all(|w| w[1] <= w[0] + 1e-12),
        "v(2) does not decay after the train"
    );
}

/// #6 — RC driven by a sine: the analytic response (steady-state + the
/// initial-transient term) within tolerance.
#[test]
fn tran_sine_steady_state() {
    let r = simulate(&nl(&[
        ".tran 10u 20u",
        "V1 1 0 SINE(0 5 1k)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    // v(t) = 5/(1+x²)·[sin(ωt) − x cos(ωt) + x e^(−t/RC)], x = ωRC, v(0) = 0.
    let w = 2.0 * std::f64::consts::PI * 1000.0;
    let x = w * 1e-3;
    let amp = 5.0 / (1.0 + x * x);
    let v2 = pts(&r, "v(2)");
    for (t, v) in r.times.iter().zip(v2) {
        let analytic = amp * ((w * t).sin() - x * (w * t).cos() + x * (-t / 1e-3).exp());
        assert!(
            (v - analytic).abs() <= 1e-4,
            "t={t}: v(2)={v}, analytic={analytic}"
        );
    }
    // Bounded by the steady-state amplitude 5/√(1+x²) ≈ 0.786 V (the run
    // stays in the initial transient: 20 u is 2 % of a period).
    for v in v2 {
        assert!(v.abs() <= 0.8, "v(2)={v}");
    }
}

/// #7 — self-consistency with the C companion recursions: order 1 is the
/// BE recursion `i = C(v_n − v_p)/h`, order 2 the trap recursion
/// `i_k = 2C(v2_k − v2_{k−1})/h − i_{k−1}`, both recomputed from the
/// rgspice `times`/`v` samples with the actual per-step h.
#[test]
fn tran_trap_order2_matches_c() {
    // Order 1 (maxord = 1): every step is backward Euler.
    let r1 = simulate(&nl(&[
        ".tran 1u 10u",
        ".options maxord=1",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    for k in 1..r1.times.len() {
        let res = be_residual(&r1, k);
        assert!(res.abs() <= 1e-8, "maxord=1 step {k}: BE residual {res}");
    }

    // Order 2 (maxord = 2): steps 1-2 are order 1 (the first timepoint is
    // accepted without a check; the order-raise test runs only after a
    // step's integration), then the order-2 recursion takes over.
    let r2 = simulate(&nl(&[
        ".tran 1u 10u",
        ".options maxord=2",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    for k in 1..=2 {
        let res = be_residual(&r2, k);
        assert!(res.abs() <= 1e-8, "maxord=2 step {k}: BE residual {res}");
    }
    let mut trap2 = 0;
    let mut total = 0;
    for k in 3..r2.times.len() {
        total += 1;
        let be = be_residual(&r2, k).abs();
        let t2 = trap2_residual(&r2, k).abs();
        if be <= 1e-8 {
            // An order-1 step (e.g. after an order reset) — acceptable.
        } else if t2 <= 1e-8 {
            trap2 += 1;
        } else {
            panic!("step {k}: neither recursion holds (BE={be}, trap2={t2})");
        }
    }
    assert!(
        trap2 >= 1,
        "order 2 never exercised ({trap2}/{total} steps)"
    );
}

/// #8 — LC oscillation: bounded, no numerical blow-up, energy conserved in
/// the isolated inter-pulse window, and an oscillation signature.
#[test]
fn tran_lc_oscillation() {
    let r = simulate(&nl(&[
        ".tran 1u 100u",
        "V1 1 0 PULSE(0 10 0 1n 1n 5u 10u)",
        "L1 1 2 1m",
        "C1 2 0 1u",
    ]))
    .unwrap();
    let v2 = pts(&r, "v(2)");
    let il = pts(&r, "i(L1)");
    // Bounded, no blow-up (a full 10 V step could overshoot to 20 V in an
    // undamped LC; this deck stays well below).
    for v in v2 {
        assert!(v.is_finite() && v.abs() < 25.0, "v(2)={v}");
    }
    for i in il {
        assert!(i.is_finite() && i.abs() < 1.0, "i(L1)={i}");
    }
    // Energy ½L·iL² + ½C·v2² is conserved in the inter-pulse window
    // (5.5u..9.5u), where the source is off and L/C form an isolated
    // parallel loop. The repeating pulse train (PW=5u every PER=10u) keeps
    // injecting energy, so a whole-run conservation check is meaningless;
    // the isolated window is the true integration sanity check (the
    // trapezoid holds it to ~1e-14 here).
    let mut emin = f64::INFINITY;
    let mut emax = f64::NEG_INFINITY;
    let mut n_win = 0;
    for ((t, v2), il) in r.times.iter().zip(v2).zip(il) {
        if !(5.5e-6..9.5e-6).contains(t) {
            continue;
        }
        n_win += 1;
        let e = 0.5e-3 * il * il + 0.5e-6 * v2 * v2;
        emin = emin.min(e);
        emax = emax.max(e);
    }
    assert!(n_win > 0, "no samples in the isolated window");
    assert!(
        (emax - emin) / emax < 1e-6,
        "energy drift in the isolated window: {emin}..{emax}"
    );
    // Oscillation signature: the inductor current reverses (the free LC rings
    // at 1/(2π√(LC)) ≈ 5.03 kHz; the 100u run covers about half a period, so
    // the current turns over rather than completing a cycle), and v(2) turns
    // over at a local maximum above 1 V.
    assert!(il.iter().any(|i| *i < 0.0), "i(L1) never reversed");
    let mut maxima = 0;
    for i in 1..v2.len() - 1 {
        if v2[i] > v2[i - 1] && v2[i] >= v2[i + 1] && v2[i] > 1.0 {
            maxima += 1;
        }
    }
    assert!(
        maxima >= 1,
        "no oscillation peak (max v(2) = {})",
        v2.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
    );
}

/// #9 — Tstart gates the output; the pre-tstart steps are still computed.
#[test]
fn tran_tstart_gates_output() {
    let r = simulate(&nl(&[
        ".tran 1u 10u 5u",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    // Tstart gates the output: nothing before 5 u is dumped.
    assert!(r.times[0] >= 5e-6, "times[0]={}", r.times[0]);
    assert!(r.times.iter().all(|t| *t >= 5e-6));
    // The pre-tstart steps were computed: the last sample reflects the full
    // 0..10 u evolution (the analytic RC step response at the actual last
    // time).
    let last_t = *r.times.last().unwrap();
    let last_v = *pts(&r, "v(2)").last().unwrap();
    assert!(
        (9.5e-6..=10e-6 + 1e-12).contains(&last_t),
        "last t={last_t}"
    );
    let analytic = 5.0 * (1.0 - (-last_t / 1e-3).exp());
    assert!(
        (last_v - analytic).abs() <= 1e-4,
        "last v(2)={last_v}, analytic={analytic}"
    );
}

/// #10 — Tmax caps every step.
#[test]
fn tran_tmax_limits_step() {
    let r = simulate(&nl(&[
        ".tran 1u 10u 0 100n",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    assert_eq!(r.times[0], 0.0);
    // Tmax = 100 n caps every step (maxStep = Tmax).
    for w in r.times.windows(2) {
        let h = w[1] - w[0];
        assert!(h <= 100e-9 * (1.0 + 1e-9), "step {h} exceeds Tmax");
    }
    // The run still completes: many capped steps.
    assert!(r.times.len() > 50, "only {} timepoints", r.times.len());
}

/// #11 — the `.tran` validation table; a negative Tmax is accepted (no
/// validation).
#[test]
fn tran_validation_errors() {
    // Tstop <= 0.
    expect_err(
        "V1 1 0 5\n.tran 1u 0",
        "TSTOP is invalid, must be greater than zero.",
        Some(2),
    );
    // Tstep < 0 (Tstep = 0 is accepted — see `tran_tstep_zero_default`).
    expect_err(
        "V1 1 0 5\n.tran -1 10u",
        "TSTEP is invalid, must be greater than zero.",
        Some(2),
    );
    // Tstart >= Tstop.
    expect_err(
        "V1 1 0 5\n.tran 1u 5u 5u",
        "TSTART is invalid, must be less than TSTOP.",
        Some(2),
    );
    // Tmax negative: no validation — accepted, the run proceeds.
    let r = simulate(
        "deck\nV1 1 0 PULSE(0 5 0 1n 1n 1 10)\nR1 1 2 1k\nC1 2 0 1u\n.tran 1u 10u 0 -100n",
    )
    .unwrap();
    let v2 = pts(&r, "v(2)");
    for (t, v) in r.times.iter().zip(v2) {
        let analytic = 5.0 * (1.0 - (-t / 1e-3).exp());
        assert!((v - analytic).abs() <= 1e-4, "t={t}: v(2)={v}");
    }
}

/// #12 — one analysis per netlist: `.op` + `.tran` and two `.tran` lines.
#[test]
fn tran_op_tran_mutex() {
    // `.op` before `.tran`.
    expect_err(
        ".op\n.tran 1u 10u\nV1 1 0 5",
        "'.op' and '.tran' are mutually exclusive (one analysis per netlist)",
        Some(2),
    );
    // `.tran` before `.op`.
    expect_err(
        ".tran 1u 10u\n.op\nV1 1 0 5",
        "'.op' and '.tran' are mutually exclusive (one analysis per netlist)",
        Some(2),
    );
    // Two `.tran` lines.
    expect_err(
        ".tran 1u 10u\nV1 1 0 5\n.tran 2u 20u",
        ".tran given more than once",
        Some(3),
    );
}

/// #13 — `.options itl4`/`maxord`; the maxord clamps warn.
#[test]
fn tran_options_itl4_maxord() {
    // itl4=50, maxord=1: runs at order 1.
    let r = simulate(&nl(&[
        ".tran 1u 10u",
        ".options itl4=50 maxord=1",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    let v2 = pts(&r, "v(2)");
    assert!(v2[v2.len() - 1] > 0.01, "charged too little");

    // maxord=0: warning + clamp to 1.
    let r = simulate(&nl(&[
        ".tran 1u 10u",
        ".options maxord=0",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    assert!(
        r.warnings
            .iter()
            .any(|w| w == "option 'maxord' < 1 not allowed — set to 1"),
        "warnings={:?}",
        r.warnings
    );

    // maxord=9: warning + clamp to 6.
    let r = simulate(&nl(&[
        ".tran 1u 10u",
        ".options maxord=9",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    assert!(
        r.warnings
            .iter()
            .any(|w| w == "option 'maxord' > 6 not allowed — set to 6"),
        "warnings={:?}",
        r.warnings
    );
}

/// #14 — two ideal voltage sources in parallel with different values make
/// the MNA singular at every trial. With `uic` the pre-tran op is a
/// short-circuit (no solve), so every trial returns Singular → Noncon; delta
/// shrinks by 8 until the two-strikes rule fires.
#[test]
fn tran_timestep_too_small() {
    expect_err(
        &nl(&[".tran 1u 10u uic", "V1 1 0 5", "V2 1 0 3"]),
        "timestep too small during '.tran' — circuit may be unstable or contain a loop of ideal elements",
        None,
    );
}

/// #15 — the double-exponential (EXP) drive: v(1) equals the C formula at
/// every sample; the RC output stays bounded.
#[test]
fn tran_exp_double_exponential() {
    let r = simulate(&nl(&[
        ".tran 1u 10u",
        "V1 1 0 EXP(0 5 1u 1u 3u 2u)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    // v(1) is driven directly: it equals the EXP formula at every sample
    // (C vsrcload.c:212-239; TD1 = 1u, TAU1 = 1u, TD2 = 3u, TAU2 = 2u).
    let v1 = pts(&r, "v(1)");
    for (t, v) in r.times.iter().zip(v1) {
        let rise = 5.0 * (1.0 - (-((*t - 1e-6) / 1e-6)).exp());
        let want = if *t <= 1e-6 {
            0.0
        } else if *t <= 3e-6 {
            rise
        } else {
            rise - 5.0 * (1.0 - (-((*t - 3e-6) / 2e-6)).exp())
        };
        assert!(
            (v - want).abs() <= 1e-12 * (1.0 + want.abs()),
            "t={t}: v(1)={v}, EXP={want}"
        );
    }
    // The RC output stays bounded by the drive.
    let v2 = pts(&r, "v(2)");
    for v in v2 {
        assert!(v.is_finite() && v.abs() <= 5.01, "v(2)={v}");
    }
}

/// #16 — PWL interpolation: v(1) follows the triangle exactly (the
/// breakpoints are steps of the step control); the RC output tracks it.
#[test]
fn tran_pwl_interpolation() {
    let r = simulate(&nl(&[
        ".tran 100n 5u",
        "V1 1 0 PWL(0 0 1u 5 2u 0)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    let v1 = pts(&r, "v(1)");
    for (t, v) in r.times.iter().zip(v1) {
        let want = if *t <= 0.0 {
            0.0
        } else if *t <= 1e-6 {
            5.0 * *t / 1e-6
        } else if *t <= 2e-6 {
            5.0 - 5.0 * (*t - 1e-6) / 1e-6
        } else {
            0.0
        };
        assert!(
            (v - want).abs() <= 1e-12 * (1.0 + want.abs()),
            "t={t}: v(1)={v}, PWL={want}"
        );
    }
    // The RC output tracks the triangle: bounded, with a rise and a fall.
    let v2 = pts(&r, "v(2)");
    for v in v2 {
        assert!(v.is_finite() && v.abs() <= 0.1, "v(2)={v}");
    }
    let mut maxima = 0;
    for i in 1..v2.len() - 1 {
        if v2[i] > v2[i - 1] && v2[i] >= v2[i + 1] {
            maxima += 1;
        }
    }
    assert!(maxima >= 1, "v(2) never peaks");
}

/// #17 — SFFM/AM modulation: the waveforms match the C formulas recomputed
/// in the test; MDI > FC/FM clamps (with a per-occurrence warning).
#[test]
fn tran_sffm_am_modulated() {
    let pi = std::f64::consts::PI;
    // SFFM(0 1 1k 5 100): MDI = 5 <= FC/FM = 10, no clamp.
    let r = simulate(&nl(&[
        ".tran 1u 20u",
        "V1 1 0 SFFM(0 1 1k 5 100)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    let v1 = pts(&r, "v(1)");
    for (t, v) in r.times.iter().zip(v1) {
        let want = (2.0 * pi * 1000.0 * *t + 5.0 * (2.0 * pi * 100.0 * *t)).sin();
        assert!(
            (v - want).abs() <= 1e-12 * (1.0 + want.abs()),
            "SFFM t={t}: v(1)={v}, want={want}"
        );
    }
    assert!(
        r.warnings.is_empty(),
        "unexpected warnings: {:?}",
        r.warnings
    );

    // AM(0 1 1 5k 100k): (1 + sin(2π·5k·t))·sin(2π·100k·t).
    let r = simulate(&nl(&[
        ".tran 1u 20u",
        "V1 1 0 AM(0 1 1 5k 100k)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    let v1 = pts(&r, "v(1)");
    for (t, v) in r.times.iter().zip(v1) {
        let want = (1.0 + (2.0 * pi * 5000.0 * *t).sin()) * (2.0 * pi * 100000.0 * *t).sin();
        assert!(
            (v - want).abs() <= 1e-12 * (1.0 + want.abs()),
            "AM t={t}: v(1)={v}, want={want}"
        );
    }

    // MDI clamp: SFFM(0 1 1k 100 100) with MDI = 100 > FC/FM = 10 clamps
    // MDI to 10 and warns per occurrence (divergence D4).
    let r = simulate(&nl(&[
        ".tran 1u 20u",
        "V1 1 0 SFFM(0 1 1k 100 100)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    assert!(
        r.warnings
            .iter()
            .any(|w| w == "MDI in 'V1' limited to FC/FM"),
        "warnings={:?}",
        r.warnings
    );
    let v1 = pts(&r, "v(1)");
    for (t, v) in r.times.iter().zip(v1) {
        let want = (2.0 * pi * 1000.0 * *t + 10.0 * (2.0 * pi * 100.0 * *t)).sin();
        assert!(
            (v - want).abs() <= 1e-12 * (1.0 + want.abs()),
            "clamped SFFM t={t}: v(1)={v}, want={want}"
        );
    }
}

/// #18 — a nonlinear diode clamp: the diode conducts on the pulses, v(2) is
/// clamped near the diode drop; the step control still runs (C present, the
/// diode contributes nothing to the truncation — divergence D1).
#[test]
fn tran_nonlinear_diode_rc() {
    let r = simulate(&nl(&[
        ".tran 100n 20u",
        "V1 1 0 PULSE(0 5 0 1n 1n 1u 2u)",
        "R1 1 2 100",
        "D1 2 0 DM",
        "C1 2 0 100p",
        ".model DM d is=1e-14 n=1",
    ]))
    .unwrap();
    let v2 = pts(&r, "v(2)");
    let id = pts(&r, "i(D1)");
    // The diode clamps v(2) near its forward drop (~0.75 V at ~43 mA).
    let peak = v2.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    assert!((0.55..=0.95).contains(&peak), "peak v(2)={peak}");
    // The diode conducts during the pulses.
    let idmax = id.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    assert!(idmax > 1e-3, "max i(D1)={idmax}");
    // Bounded, no blow-up. The 1 ns source edges are not resolved (source
    // breakpoints deferred, D9): the step straddles the fall corner and the
    // trapezoid rings on the R·C = 10 ns node (step ≫ τ), a bounded decaying
    // undershoot (~−0.25 V on the first fall). The clamp and the blocking are
    // intact, so the bound is loose — it only catches a real blow-up.
    for v in v2 {
        assert!(v.is_finite() && v.abs() < 2.0, "v(2)={v}");
    }
    // The diode blocks between pulses and the node settles back to ~0 (the
    // ringing is transient): some sample past the first pulse sits at ground.
    assert!(
        v2.iter()
            .zip(r.times.iter())
            .any(|(v, t)| *t > 1.5e-6 && v.abs() < 1e-3),
        "v(2) never settles between pulses"
    );
    // The step control ran (C present) and the run completed.
    assert!(r.times.len() > 20, "only {} timepoints", r.times.len());
}

/// #19 — every waveform shares the time axis; the axis is strictly
/// increasing.
#[test]
fn tran_times_axis_shared() {
    let r = simulate(&nl(&[
        ".tran 1u 10u",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    let n = r.times.len();
    assert!(n > 1);
    for name in ["v(1)", "v(2)", "i(V1)", "i(R1)", "i(C1)"] {
        assert_eq!(pts(&r, name).len(), n, "waveform {name} length");
    }
    assert!(r.times.windows(2).all(|w| w[1] > w[0]));
}

/// #20 — regression guard: the S1/S2 `.op` results (incl. functional
/// sources) are unchanged by the S3 refactor.
#[test]
fn tran_op_unchanged() {
    // Resistive divider.
    let r = simulate(".op\nV1 1 0 5\nR1 1 2 1k\nR2 2 0 1k").unwrap();
    assert!(close(waveform_value(&r, "v(2)"), 2.5));
    assert!(close(waveform_value(&r, "i(R1)"), 2.5e-3));
    assert!(close(waveform_value(&r, "i(R2)"), 2.5e-3));
    assert!(close(waveform_value(&r, "i(V1)"), -2.5e-3));
    // Cap open (no DC current).
    let r = simulate(".op\nV1 1 0 3\nC1 1 2 10u\nR1 2 0 1k").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 3.0));
    assert!(close(waveform_value(&r, "v(2)"), 0.0));
    assert!(close(waveform_value(&r, "i(C1)"), 0.0));
    assert!(close(waveform_value(&r, "i(R1)"), 0.0));
    assert!(close(waveform_value(&r, "i(V1)"), 0.0));
    // Inductor short.
    let r = simulate(".op\nV1 1 0 5\nL1 1 2 1m\nR1 2 0 250").unwrap();
    assert!(close(waveform_value(&r, "v(2)"), 5.0));
    assert!(close(waveform_value(&r, "i(L1)"), 2e-2));
    assert!(close(waveform_value(&r, "i(V1)"), -2e-2));
    // Functional source at t = 0: PULSE(0 5 ...) evaluates to its V1 = 0.
    let r = simulate(".op\nV1 1 0 PULSE(0 5 0 1n 1n 1u 2u 3)\nR1 1 2 1k\nC1 2 0 1u").unwrap();
    for name in ["v(1)", "v(2)", "i(R1)", "i(C1)", "i(V1)"] {
        assert!(
            close(waveform_value(&r, name), 0.0),
            "{name} should be 0 at t = 0"
        );
    }
    // Diode clamp (S2 nonlinear).
    let r = simulate(".op\nV1 1 0 5\nR1 1 2 1k\nD1 2 0 DM\n.model DM d is=1e-14 n=1").unwrap();
    let v2 = waveform_value(&r, "v(2)");
    assert!((v2 - 0.6928).abs() <= 0.005, "v(2)={v2}");
    let id = waveform_value(&r, "i(D1)");
    assert!((id - 4.307e-3).abs() <= 5e-5, "i(D1)={id}");
}

/// #21 — `Tstep = 0` is accepted as „not specified" (LTspice compat,
/// divergence D10): substituted with the internal default `Tstop/1000`.
#[test]
fn tran_tstep_zero_default() {
    // Parse level: the deck `.tran 0 10u 5u` substitutes the default.
    let c = parsed(".tran 0 10u 5u\nV1 1 0 5\nR1 1 2 1k\nC1 2 0 1u");
    let tran = c.tran.expect("tran spec");
    assert_eq!(tran.tstep, tran.tstop / 1000.0);
    assert!(close(tran.tstart, 5e-6));
    // Run level: the simulation completes; Tstart gating unchanged. The
    // PULSE source (0 V at the t = 0 op) gives the RC step response like
    // test #1 — a plain DC source would sit at its op point the whole run.
    let r = simulate(&nl(&[
        ".tran 0 10u 5u",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    assert!(r.times[0] >= 5e-6, "first timepoint {}", r.times[0]);
    // The substituted default produces a working run: v(2) follows the
    // analytic RC step response (RC = 1 ms), like test #1.
    let v2 = pts(&r, "v(2)");
    assert!(r.times.len() > 1);
    for (t, v) in r.times.iter().zip(v2) {
        let analytic = 5.0 * (1.0 - (-t / 1e-3).exp());
        assert!((v - analytic).abs() <= 1e-4, "t={t}: v(2)={v}");
    }
}

/// #22 — R20 regression: an expression-source evaluation error during a
/// `.tran` trial is not sticky. The stiff-L kickback drives the `LOG`
/// term out of its domain on a single Newton iterate (the accepted
/// solution stays inside: every sample keeps `v(p) > −150000`, i.e. the
/// LOG argument positive); the retry must re-evaluate from the accepted
/// state and converge with a smaller step ("S3 — step control" item 8).
/// Pre-fix the sticky `eval_error` ended the run with `timestep too
/// small`.
#[test]
fn tran_expr_domain_error_recovers() {
    let r = simulate(&nl(&[
        ".tran 100u 0.2 0",
        "V1 bp 0 320",
        "L1 bp p 1600 Rser=10",
        "G1 p k VALUE={1.2e-3*POW(V(g,k)+2.01,1.5)*(1.0+V(p,k)/250.0+1e-12*LOG(V(p,k)+150000.0))}",
        "Rk k 0 150",
        "Ck k 0 1000u",
        "V2 g 0 PULSE(-2 0 0 1u 1u 20m 40m)",
    ]))
    .unwrap();
    // The run reaches tstop; every waveform stays finite.
    assert!(close(r.times.last().copied().unwrap_or(0.0), 0.2));
    assert!(r.times.len() > 1000, "timepoints={}", r.times.len());
    for w in &r.waveforms {
        assert!(
            w.points.iter().all(|v| v.is_finite()),
            "waveform '{}' has non-finite values",
            w.name
        );
    }
    // The accepted solution never leaves the LOG domain (the kickback
    // only crosses it on Newton iterates).
    let vp = pts(&r, "v(p)");
    assert!(
        vp.iter().cloned().fold(0.0f64, f64::min) > -150000.0,
        "v(p) left the LOG domain"
    );
    assert!(vp.iter().cloned().fold(0.0f64, f64::max) < 150000.0);
}

/// #23 — R21: the series-aiding coupled pair. `K1 L1 L2 1` (M = L) makes
/// the total inductance `L1 + L2 + 2M = 4 mH`, so from the uic zero state
/// the current follows `5 mA·(1 − e^(−t/4µs))`; without the `K` line the
/// pair is decoupled and τ = 2 µs. Both the off-diagonal stamp and the
/// mutual flux seed are exercised (`netlist-subset.md` "S3 — mutual
/// inductance (`K`) stamp").
#[test]
fn tran_mutual_series_rl_analytic() {
    let lines = [
        ".tran 100n 2u uic",
        "V1 1 0 5",
        "R1 1 2 1k",
        "L1 2 3 1m",
        "L2 3 0 1m",
    ];
    // With the coupling: τ = (L1 + L2 + 2M)/R = 4 µs.
    let mut with_k = lines.to_vec();
    with_k.push("K1 L1 L2 1");
    let r = simulate(&nl(&with_k)).unwrap();
    assert!(r.times[0] > 0.0, "uic: t = 0 not dumped");
    let il1 = pts(&r, "i(L1)");
    let il2 = pts(&r, "i(L2)");
    for (t, i) in r.times.iter().zip(il1) {
        let analytic = 5e-3 * (1.0 - (-t / 4e-6).exp());
        assert!(
            (i - analytic).abs() <= 1e-6,
            "t={t}: i(L1)={i}, analytic={analytic}"
        );
    }
    // The series pair carries the same current in both windings.
    for (a, b) in il1.iter().zip(il2) {
        assert!((a - b).abs() <= 1e-9, "i(L1)={a}, i(L2)={b}");
    }
    // Without the K line: τ = (L1 + L2)/R = 2 µs — the coupling doubled
    // the time constant.
    let r_nc = simulate(&nl(&lines)).unwrap();
    let il1_nc = pts(&r_nc, "i(L1)");
    for (t, i) in r_nc.times.iter().zip(il1_nc) {
        let analytic = 5e-3 * (1.0 - (-t / 2e-6).exp());
        assert!(
            (i - analytic).abs() <= 1e-6,
            "no-K: t={t}: i(L1)={i}, analytic={analytic}"
        );
    }
}

/// #24 — R21: the multi-inductor `K` line (the Lumex `K1 L1 L2 L5 1`
/// shape) stamps **all** unordered pairs: three 1 mH windings in series
/// with `K1 L1 L2 L3 1` give `3L + 6M = 9 mH`, τ = 9 µs. A dropped pair
/// (τ = 4 µs) or no stamp at all (τ = 3 µs) would miss the analytic curve.
#[test]
fn tran_mutual_multi_line_pairwise() {
    let r = simulate(&nl(&[
        ".tran 100n 3u uic",
        "V1 1 0 5",
        "R1 1 2 1k",
        "L1 2 3 1m",
        "L2 3 4 1m",
        "L3 4 0 1m",
        "K1 L1 L2 L3 1",
    ]))
    .unwrap();
    let il1 = pts(&r, "i(L1)");
    for (t, i) in r.times.iter().zip(il1) {
        let analytic = 5e-3 * (1.0 - (-t / 9e-6).exp());
        assert!(
            (i - analytic).abs() <= 1e-6,
            "t={t}: i(L1)={i}, analytic={analytic}"
        );
    }
}

/// #25 — R21: the coupled secondary is driven. 1:1 windings (`k = 1`,
/// `L1 = L2` ⇒ `v(3) = v(2)`): with the `K` line `v(3)` jumps to ≈ 4.5 V
/// (the reflected load at the first step) and decays to 0 with the
/// magnetizing time constant (≈ 11 µs); without it the isolated secondary
/// stays at 0 V forever — the Lumex `v(OUT1)`/`v(OUT2)` symptom.
#[test]
fn tran_mutual_couples_secondary() {
    let lines = [
        ".tran 100n 100u uic",
        "V1 1 0 5",
        "R1 1 2 100",
        "L1 2 0 1m",
        "L2 3 0 1m",
        "R2 3 0 1k",
    ];
    let mut with_k = lines.to_vec();
    with_k.push("K1 L1 L2 1");
    let r = simulate(&nl(&with_k)).unwrap();
    let v3 = pts(&r, "v(3)");
    // The first sample sits at the reflected-load value 5·1k/(100+1k)
    // ≈ 4.5 V (the windings force v(3) = v(2) = 5 − 100·i(1→2)).
    assert!(
        v3[0] > 4.0 && v3[0] < 5.0,
        "v(3)[0]={} (expected ≈ 4.5)",
        v3[0]
    );
    // The 100 µs run covers ≈ 9 magnetizing time constants: settled.
    let last = v3[v3.len() - 1];
    assert!(last.abs() < 0.05, "v(3) end={last}");
    // Without the K line the secondary loop is isolated: v(3) ≡ 0.
    let r_nc = simulate(&nl(&lines)).unwrap();
    let v3_nc = pts(&r_nc, "v(3)");
    for v in v3_nc {
        assert!(v.abs() < 1e-9, "no-K: v(3)={v}");
    }
}

/// R22 #1 — progress samples: the first at t = 0 carrying the deck's
/// `Tstop` and `points = 0`, then monotone `time`/`points` and bounded;
/// the 1 % throttle caps the run at 101 samples.
#[test]
fn tran_progress_monotonic_bounded() {
    let mut seen: Vec<TranProgress> = Vec::new();
    let _r = simulate_with_progress(
        &nl(&[
            ".tran 1u 10u",
            "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
            "R1 1 2 1k",
            "C1 2 0 1u",
        ]),
        &mut |p| seen.push(p),
    )
    .unwrap();
    assert!(!seen.is_empty());
    let first = seen[0];
    assert_eq!(first.time, 0.0);
    // The unit-suffix parse of `10u` lands one ulp below 10e-6.
    assert!(close(first.tstop, 10e-6), "tstop={}", first.tstop);
    assert_eq!(first.points, 0);
    for w in seen.windows(2) {
        assert!(w[1].time >= w[0].time, "time not monotone: {:?}", w);
        assert!(w[1].points >= w[0].points, "points not monotone: {:?}", w);
        assert_eq!(w[1].tstop, first.tstop);
    }
    for p in &seen {
        assert!(p.time <= p.tstop, "time beyond tstop: {:?}", p);
    }
    assert!(seen.len() <= 101, "samples={}", seen.len());
}

/// R22 #2 — `.op` runs never invoke the callback.
#[test]
fn tran_progress_op_never_fires() {
    let mut calls = 0;
    let r = simulate_with_progress(&nl(&["V1 1 0 5", "R1 1 0 1k", ".op"]), &mut |_| calls += 1)
        .unwrap();
    assert_eq!(calls, 0);
    assert_eq!(r.times, vec![0.0]);
}

/// R22 #3 — a parse error returns `Err` without any callback.
#[test]
fn tran_progress_parse_error_no_call() {
    let mut calls = 0;
    let e = simulate_with_progress(&nl(&["deck", "R1 1 0 xyz"]), &mut |_| calls += 1).unwrap_err();
    assert_eq!(e.message, "invalid value 'xyz'");
    assert_eq!(calls, 0);
}

/// R22 #4 — a mid-run solver error (the #14 two-ideal-source deck)
/// returns `Err` after the t = 0 sample was emitted.
#[test]
fn tran_progress_error_mid_run() {
    let mut seen = 0;
    let e = simulate_with_progress(
        &nl(&[".tran 1u 10u uic", "V1 1 0 5", "V2 1 0 3"]),
        &mut |_| seen += 1,
    )
    .unwrap_err();
    assert_eq!(
        e.message,
        "timestep too small during '.tran' — circuit may be unstable or contain a loop of ideal elements"
    );
    assert!(seen >= 1, "no progress sample before the error");
}

/// The GEAR order-2 coefficients of `NIcomCof` for an accepted step with
/// `delta_old = [h0, h1]` and step `h0` — the matrix build + LU of
/// `nicomcof.c:65-115` specialised to order 2 (the driver's max order).
/// Mirrors `ni_com_cof` so the test checks the integration recursion, not
/// the coefficient build (the uniform-step closed form below checks that).
// The loops keep the C index structure of `nicomcof.c:65-115` (matrix
// build, LU, substitutions) so the 1:1 correspondence with the reference
// stays readable; an iterator rewrite would obscure it.
#[allow(clippy::needless_range_loop)]
fn bdf2_ag(h: f64, delta_old: [f64; 2]) -> [f64; 3] {
    let order = 2;
    let mut ag = [0.0f64; 3];
    ag[1] = -1.0 / h;
    let mut mat = [[0.0f64; 3]; 3];
    for i in 0..=order {
        mat[0][i] = 1.0;
    }
    let mut arg = 0.0;
    for i in 1..=order {
        arg += delta_old[i - 1];
        let mut arg1 = 1.0;
        for j in 1..=order {
            arg1 *= arg / h;
            mat[j][i] = arg1;
        }
    }
    for i in 1..=order {
        for j in (i + 1)..=order {
            mat[j][i] /= mat[i][i];
            for k in (i + 1)..=order {
                mat[j][k] -= mat[j][i] * mat[i][k];
            }
        }
    }
    for i in 1..=order {
        for j in (i + 1)..=order {
            ag[j] -= mat[j][i] * ag[i];
        }
    }
    ag[order] /= mat[order][order];
    for i in (0..order).rev() {
        for j in (i + 1)..=order {
            ag[i] -= mat[i][j] * ag[j];
        }
        ag[i] /= mat[i][i];
    }
    ag
}

/// R20 #26 — GEAR order 2 is BDF2: steps 1–2 are backward Euler (the order
/// raise), steps ≥3 satisfy the three-point recursion
/// `i(C)_k = Σ ag[i]·q_{k−i}` with `q = C·v(2)`; for uniform steps the
/// rebuilt `ag` equals the closed form `[3/(2h), −2/h, 1/(2h)]`. GEAR
/// order 1 reduces to backward Euler (`nicomcof.c:55-58` fall-through):
/// the `method=gear maxord=1` waveforms are identical to plain-trap
/// `maxord=1`.
#[test]
fn tran_gear_order2_matches_bdf2() {
    // (a) GEAR order 1 ≡ trap order 1, bit-identical (the order-1
    // corrector build reduces to `ag = [1/h, −1/h]` exactly, and the
    // truncation factor is 0.5 for both).
    let deck1 = [
        ".tran 1u 10u",
        ".options maxord=1",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ];
    let trap1 = simulate(&nl(&deck1)).unwrap();
    let gear1 = simulate(&nl(&[
        ".tran 1u 10u",
        ".options method=gear maxord=1",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    assert_eq!(gear1.times, trap1.times);
    assert_eq!(pts(&gear1, "v(2)"), pts(&trap1, "v(2)"));
    assert_eq!(pts(&gear1, "i(C1)"), pts(&trap1, "i(C1)"));

    // (b) Order 2: BDF2 self-consistency at the sample points.
    let r = simulate(&nl(&[
        ".tran 1u 10u",
        ".options method=gear maxord=2",
        "V1 1 0 PULSE(0 5 0 1n 1n 1 10)",
        "R1 1 2 1k",
        "C1 2 0 1u",
    ]))
    .unwrap();
    // Steps 1–2 are order 1 (backward Euler), like the trap test #7.
    for k in 1..=2 {
        let res = be_residual(&r, k);
        assert!(res.abs() <= 1e-8, "gear step {k}: BE residual {res}");
    }
    let v2 = pts(&r, "v(2)");
    let ic = pts(&r, "i(C1)");
    let mut bdf2 = 0;
    let mut total = 0;
    for k in 3..r.times.len() {
        total += 1;
        // The accepted step's h-history (`dctran.c:738-746`): the shift
        // runs once per timepoint, `delta_old[0] = h_k` per trial.
        let h0 = r.times[k] - r.times[k - 1];
        let h1 = r.times[k - 1] - r.times[k - 2];
        let ag = bdf2_ag(h0, [h0, h1]);
        // Uniform steps: the build must give the closed-form BDF2 weights.
        if h0 == h1 {
            let want = [3.0 / (2.0 * h0), -2.0 / h0, 1.0 / (2.0 * h0)];
            for (got, w) in ag.iter().zip(want) {
                assert!(
                    (got - w).abs() <= 1e-9 * w.abs(),
                    "step {k}: ag {ag:?} != closed form {want:?}"
                );
            }
        }
        // `i(C1)_k` is the stamped `ccap0` = Σ ag[i]·q_{k−i}, q = C·v(2).
        let pred = ag[0] * 1e-6 * v2[k] + ag[1] * 1e-6 * v2[k - 1] + ag[2] * 1e-6 * v2[k - 2];
        let res = (ic[k] - pred).abs();
        let be = be_residual(&r, k).abs();
        if res <= 1e-8 {
            bdf2 += 1;
        } else if be <= 1e-8 {
            // An order-1 step (e.g. after an order reset) — acceptable.
        } else {
            panic!("step {k}: neither recursion holds (BDF2={res}, BE={be})");
        }
    }
    assert!(bdf2 >= 1, "BDF2 never exercised ({bdf2}/{total} steps)");
}

/// R20 #27 — GEAR damps the stiff-L ringing plain trap cannot ride out
/// (the Lumex mechanism, linearized): the 1 ns edge excites the 1µ/1p
/// series resonance (6.3 ns period — stiff against the ~100 ns solver
/// step). The trapezoid is non-dissipative, so the ringing persists at
/// full amplitude to the end of the run; BDF2 is L-stable and damps the
/// stiff mode, so `v(2)` settles at the 10 V DC point (the pulse holds
/// 10 V, PW = 1 m > Tstop; the cap blocks the DC current, so the cap
/// charges to 10 V).
#[test]
fn tran_gear_damps_stiff_ringing() {
    let trap = simulate(&nl(&[
        ".tran 100n 100u",
        "V1 1 0 PULSE(0 10 0 1n 1n 1m 2m)",
        "L1 1 2 1u",
        "C1 2 0 1p",
    ]))
    .unwrap();
    let gear = simulate(&nl(&[
        ".tran 100n 100u",
        ".options method=gear",
        "V1 1 0 PULSE(0 10 0 1n 1n 1m 2m)",
        "L1 1 2 1u",
        "C1 2 0 1p",
    ]))
    .unwrap();
    let trap_v2 = pts(&trap, "v(2)");
    let gear_v2 = pts(&gear, "v(2)");
    for v in trap_v2.iter().chain(gear_v2) {
        assert!(v.is_finite() && v.abs() < 25.0, "v(2)={v}");
    }
    // The last 10 % of the samples: trap still rings at full amplitude
    // (the non-dissipative trapezoid never loses the kicked mode), gear
    // has settled at the DC point.
    let tail_max = |v: &[f64]| {
        v[v.len() - v.len() / 10..]
            .iter()
            .cloned()
            .fold(0.0f64, f64::max)
    };
    let trap_tail = tail_max(trap_v2);
    let gear_tail = tail_max(gear_v2);
    assert!(
        trap_tail > 15.0,
        "trap should still ring at the end (tail max {trap_tail})"
    );
    assert!(
        gear_tail < 10.5,
        "gear should settle at the 10 V DC point (tail max {gear_tail})"
    );
}

/// R20 damping — `xmu`, the trapezoidal damping coefficient of the C
/// reference (`cktntask.c:116-122`: „xmu=0.49: good damping of current
/// ringing"). Order-2 trap with `xmu` is the theta method
/// `q_k − q_{k−1} = h·[(1−xmu)·i_k + xmu·i_{k−1}]` (`nicomcof.c:42-45`):
/// `xmu=0.5` is the standard trapezoid, `xmu=0` backward Euler, and
/// `xmu<0.5` is slightly more implicit, which damps the stiff modes the
/// non-dissipative trapezoid preserves. Same excited 1µ/1p resonance as
/// required test #27 (`tran_gear_damps_stiff_ringing`): the trapezoid rings
/// at full amplitude to the end, `xmu=0.49` settles at the 10 V DC point
/// like GEAR does.
#[test]
fn tran_xmu_damps_stiff_ringing() {
    let xmu = simulate(&nl(&[
        ".tran 100n 100u",
        ".options xmu=0.49",
        "V1 1 0 PULSE(0 10 0 1n 1n 1m 2m)",
        "L1 1 2 1u",
        "C1 2 0 1p",
    ]))
    .unwrap();
    let v2 = pts(&xmu, "v(2)");
    for v in v2 {
        assert!(v.is_finite() && v.abs() < 25.0, "v(2)={v}");
    }
    // The last 10 % of the samples: settled at the DC point (the stiff
    // ringing damped away, unlike plain trap).
    let tail_max = v2[v2.len() - v2.len() / 10..]
        .iter()
        .cloned()
        .fold(0.0f64, f64::max);
    assert!(
        tail_max < 10.5,
        "xmu=0.49 should settle at the 10 V DC point (tail max {tail_max})"
    );
}
