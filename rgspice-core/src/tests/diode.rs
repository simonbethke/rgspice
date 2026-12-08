//! Diode (level 1): model parsing, instance rules, `.op` behaviour.

use super::common::{diode_model_of, diode_of, expect_err, parsed, waveform_value};
use crate::simulate;

#[test]
fn s2_diode_model_defaults() {
    let circuit = parsed(".model DM d");
    let m = diode_model_of(&circuit, "DM");
    assert_eq!(m.is, 1e-14);
    assert_eq!(m.n, 1.0);
    assert_eq!(m.mj, 0.5);
    assert_eq!(m.vj, 1.0);
    assert_eq!(m.cjo, 0.0);
    assert_eq!(m.rs, 0.0);
    assert_eq!(m.tt, 0.0);
    assert_eq!(m.eg, 1.11);
    assert_eq!(m.xti, 3.0);
    assert_eq!(m.tnom, 300.15);
    assert_eq!(m.nbv, None);
    assert_eq!(m.bv, None);
    assert_eq!(m.ibv, 1e-3);
    assert_eq!(m.ikf, None);
    assert_eq!(m.ikr, None);
    assert_eq!(m.area, 1.0);
    assert_eq!(m.pj, 0.0);
    assert_eq!(m.fc, 0.5);
    assert_eq!(m.def_ic, None);
    assert!(!m.def_off);
}

#[test]
fn s2_diode_value_forms_and_aliases() {
    // `name value` and `name=value` forms.
    assert_eq!(
        diode_model_of(&parsed(".model DM d is 1e-10"), "DM").is,
        1e-10
    );
    assert_eq!(
        diode_model_of(&parsed(".model DM d is=1e-10"), "DM").is,
        1e-10
    );
    // C aliases; units allowed.
    let circuit = parsed(
        ".model DM d js 2e-14 m 0.7 pb 0.8 cj0 2p nz 2 vb 7.5 ik 1e-3 \
         ib 5e-3 rs 10 tt 1n eg 1.1 xti 2 fc 0.3 pj 4 area 2.5",
    );
    let m = diode_model_of(&circuit, "DM");
    assert_eq!(m.is, 2e-14);
    assert_eq!(m.mj, 0.7);
    assert_eq!(m.vj, 0.8);
    assert_eq!(m.cjo, 2e-12);
    assert_eq!(m.nbv, Some(2.0));
    assert_eq!(m.bv, Some(7.5));
    assert_eq!(m.ikf, Some(1e-3));
    assert_eq!(m.ibv, 5e-3);
    assert_eq!(m.rs, 10.0);
    assert_eq!(m.tt, 1e-9);
    assert_eq!(m.eg, 1.1);
    assert_eq!(m.xti, 2.0);
    assert_eq!(m.fc, 0.3);
    assert_eq!(m.pj, 4.0);
    assert_eq!(m.area, 2.5);
    assert_eq!(diode_model_of(&parsed(".model DM d is=1n"), "DM").is, 1e-9);
}

#[test]
fn s2_diode_instance() {
    // Leading value → area (overrides an explicit `area=`).
    assert_eq!(
        diode_of(&parsed(".model DM d\nD1 1 0 DM 2"), "D1").area,
        2.0
    );
    assert_eq!(
        diode_of(&parsed(".model DM d\nD1 1 0 DM 2 area=3"), "D1").area,
        2.0
    );
    assert_eq!(
        diode_of(&parsed(".model DM d\nD1 1 0 DM area=3"), "D1").area,
        3.0
    );
    // Model `area` fallback.
    assert_eq!(
        diode_of(&parsed(".model DM d area=4\nD1 1 0 DM"), "D1").area,
        4.0
    );
    // `m` / `ic` / `off`.
    let c1 = parsed(".model DM d\nD1 1 0 DM m=2 ic=1e-9 off");
    let d = diode_of(&c1, "D1");
    assert_eq!(d.m, 2.0);
    assert_eq!(d.ic, Some(1e-9));
    assert!(d.off);
    // `m <= 0` → warning + reset.
    let c2 = parsed(".model DM d\nD1 1 0 DM m=0");
    assert_eq!(diode_of(&c2, "D1").m, 1.0);
    assert_eq!(
        c2.warnings,
        vec!["m must be positive, using 1 instead".to_string()]
    );
    // Model-line defaults for `off` / `ic`.
    let c3 = parsed(".model DM d off ic=5e-10\nD1 1 0 DM");
    let d2 = diode_of(&c3, "D1");
    assert!(d2.off);
    assert_eq!(d2.ic, Some(5e-10));
}

#[test]
fn s2_diode_clamp() {
    let r = simulate(".op\nV1 1 0 5\nR1 1 2 1k\nD1 2 0 DM\n.model DM d is=1e-14 n=1").unwrap();
    // The diode clamps node 2 near its forward drop; I(D1) ≈ (5 − v2)/1k.
    let v2 = waveform_value(&r, "v(2)");
    assert!((v2 - 0.6928).abs() <= 0.005, "v(2)={v2}");
    let id = waveform_value(&r, "i(D1)");
    assert!((id - 4.307e-3).abs() <= 5e-5, "i(D1)={id}");
    // Waveform order: nodes first appearance, then device currents.
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["v(1)", "v(0)", "v(2)", "i(V1)", "i(R1)", "i(D1)"]
    );
    // KCL at node 2 closes to the convergence tolerance: i(R1) flows
    // into node 2, i(D1) (anode at 2) flows out.
    let i_r1 = waveform_value(&r, "i(R1)");
    assert!((i_r1 - id).abs() <= 2e-3, "i(R1)={i_r1} i(D1)={id}");
}

#[test]
fn s2_diode_off_op() {
    // Required case 7 (`diode_off_op`, netlist-subset.md "S2 — required test
    // cases"): `off` only zeroes the Jct/Fix init; in the FLOAT phase the
    // diode stamps like a normal diode (C-faithful, R9), so `.op` converges
    // to the same operating point as `s2_diode_clamp`.
    let r = simulate(".op\nV1 1 0 5\nR1 1 2 1k\nD1 2 0 DM off\n.model DM d is=1e-14 n=1").unwrap();
    let v2 = waveform_value(&r, "v(2)");
    assert!((v2 - 0.6928).abs() <= 0.005, "v(2)={v2}");
    let id = waveform_value(&r, "i(D1)");
    assert!((id - 4.307e-3).abs() <= 5e-5, "i(D1)={id}");
}

#[test]
fn s2_gmin_visible() {
    // Anode at ground, cathode through 1 MΩ: the diode's gmin term is the
    // only DC path, v2 = 5·gmin/(1e-6 + gmin) ≈ 2.5 for gmin = 1e-6.
    let r = simulate(
        ".op\n.options gmin=1e-6\nV1 1 0 5\nR1 1 2 1M\nD1 0 2 DM\n.model DM d is=1e-14 n=1",
    )
    .unwrap();
    let v2 = waveform_value(&r, "v(2)");
    assert!((v2 - 2.5).abs() <= 0.01, "v(2)={v2}");
    let id = waveform_value(&r, "i(D1)");
    assert!((id - (-2.5e-6)).abs() <= 1e-9, "i(D1)={id}");
}

#[test]
fn s2_diode_hard_convergence() {
    // Zener breakdown: the fixed-point branch gives tBrkdwnV ≈ 4.3449
    // (not bv = 5), so the clamp sits at about 5.04 V with a few mA.
    let r =
        simulate(".op\nV1 1 0 10\nR1 1 2 1k\nD1 0 2 DM\n.model DM d is=1e-14 n=1 bv=5").unwrap();
    let v2 = waveform_value(&r, "v(2)");
    assert!((5.02..=5.065).contains(&v2), "v(2)={v2}");
    let id = waveform_value(&r, "i(D1)");
    assert!(id < 0.0, "i(D1)={id}");
    assert!((1e-3..=1.3e-2).contains(&id.abs()), "i(D1)={id}");
    // KCL residual: convergence tolerance, not machine precision.
    let i_r1 = waveform_value(&r, "i(R1)");
    assert!((i_r1 + id).abs() <= 2e-3, "i(R1)={i_r1} i(D1)={id}");
}

#[test]
fn s2_diode_ikf_ikr_too_small() {
    // Strict `< 1e-28`: 1e-30 and 0 are rejected, 1e-28 parses. The model
    // line is line 3.
    expect_err(
        ".op\nD1 1 0 DM\n.model DM d ikf=1e-30",
        "ikf too small in model 'DM'",
        Some(3),
    );
    expect_err(
        ".op\nD1 1 0 DM\n.model DM d ikr=0",
        "ikr too small in model 'DM'",
        Some(3),
    );
    // The `ik` alias maps to `ikf`.
    expect_err(
        ".op\nD1 1 0 DM\n.model DM d ik=1e-30",
        "ikf too small in model 'DM'",
        Some(3),
    );
    // The boundary value parses; the diode then solves. With such a small
    // `ikf` the knee correction limits the forward current to ~`ikf`, so
    // the clamp sits far above the normal drop (self-consistent at
    // (5−v2)/1k ≈ sqrt(is·ikf·e^{v2/vte})).
    let r =
        simulate(".op\nV1 1 0 5\nR1 1 2 1k\nD1 2 0 DM\n.model DM d is=1e-14 ikf=1e-28").unwrap();
    let v2 = waveform_value(&r, "v(2)");
    assert!((v2 - 2.1973).abs() <= 0.02, "v(2)={v2}");
}
