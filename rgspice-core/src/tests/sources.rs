//! Independent, functional and controlled sources (V/I, SIN/PULSE/..., E/G/F/H).

use super::common::{close, expect_err, waveform_value};
use crate::simulate;

#[test]
fn op_02_source_load() {
    let r = simulate(".op\nV1 1 0 5\nR1 1 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "i(R1)"), 5e-3));
    // Sign convention lock: a source delivering power reads negative a->b.
    assert!(close(waveform_value(&r, "i(V1)"), -5e-3));
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, vec!["v(1)", "v(0)", "i(V1)", "i(R1)"]);
}

#[test]
fn op_03_isrc_load() {
    let r = simulate(".op\nI1 1 0 2m\nR1 1 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 2.0));
    assert!(close(waveform_value(&r, "i(I1)"), 2e-3));
    assert!(close(waveform_value(&r, "i(R1)"), 2e-3));
}

#[test]
fn op_12_ac_ignored_in_op() {
    let r = simulate(".op\nV1 1 0 DC 5 AC 10\nR1 1 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
}

#[test]
fn op_24_func_source_t0() {
    // Row 24: the functional source is evaluated at t = 0 (C
    // `vsrcload.c:85-91`): `SINE(0 1 1k 0 0 90)` -> `Vo + Va*sin(90 deg)`
    // = 1 V, matching LTspice's `.op` behaviour.
    let r = simulate(".op\nV1 1 0 SINE(0 1 1k 0 0 90)\nR1 1 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 1.0));
    assert!(close(waveform_value(&r, "i(R1)"), 1e-3));
    assert!(close(waveform_value(&r, "i(V1)"), -1e-3));
}

#[test]
fn op_25_func_source_dc_wins() {
    // Row 25: an explicit `DC <v>` wins over the function (C
    // `vsrcload.c:75-83`, `VSRCdcGiven`).
    let r = simulate(".op\nV1 1 0 DC 5 SINE(0 1 1k)\nR1 1 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "i(R1)"), 5e-3));
    assert!(close(waveform_value(&r, "i(V1)"), -5e-3));
}

#[test]
fn ac_only_source_zero_dc() {
    // `V 1 0 AC 5` → dc value 0 → v(1) = 0.
    let r = simulate(".op\nV1 1 0 AC 5\nR1 1 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 0.0));
    assert!(close(waveform_value(&r, "i(V1)"), 0.0));
    assert!(close(waveform_value(&r, "i(R1)"), 0.0));
}

#[test]
fn t1a_vcvs_e_gain() {
    let r = simulate(".op\nV1 1 0 5\nR1 1 2 1k\nR2 2 0 1k\nE1 3 0 2 0 2\nR3 3 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(2)"), 2.5));
    assert!(close(waveform_value(&r, "v(3)"), 5.0));
    assert!(close(waveform_value(&r, "i(E1)"), -5e-3));
    assert!(close(waveform_value(&r, "i(R3)"), 5e-3));
    assert!(close(waveform_value(&r, "i(V1)"), -2.5e-3));
}

#[test]
fn t1a_vccs_g_gain() {
    let r = simulate(".op\nV1 1 0 5\nR1 1 0 1k\nG1 2 0 1 0 2m\nR2 2 0 500\n").unwrap();
    assert!(close(waveform_value(&r, "i(G1)"), 1e-2));
    // The G source absorbs the current (passive sign convention, n+ → n−):
    // node 2 is pulled negative.
    assert!(close(waveform_value(&r, "v(2)"), -5.0));
    assert!(close(waveform_value(&r, "i(R2)"), -1e-2));
    assert!(close(waveform_value(&r, "i(V1)"), -5e-3));
}

#[test]
fn t1a_cccs_f_gain() {
    let r = simulate(".op\nV1 1 0 5\nR1 1 0 1k\nF1 2 0 V1 2\nR2 2 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "i(V1)"), -5e-3));
    assert!(close(waveform_value(&r, "i(F1)"), -1e-2));
    // i(F1) < 0: current actually flows into node 2, pulling it positive.
    assert!(close(waveform_value(&r, "v(2)"), 10.0));
    assert!(close(waveform_value(&r, "i(R2)"), 1e-2));
}

#[test]
fn t1a_ccvs_h_gain() {
    let r = simulate(".op\nV1 1 0 5\nR1 1 0 1k\nH1 2 0 V1 2\nR2 2 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "i(V1)"), -5e-3));
    // v(2) = gain · i(V1).
    assert!(close(waveform_value(&r, "v(2)"), -0.01));
    assert!(close(waveform_value(&r, "i(R2)"), -1e-5));
    assert!(close(waveform_value(&r, "i(H1)"), 1e-5));
}

#[test]
fn t1a_forward_ref() {
    // The controlling branch source V1 is declared after H1.
    let r = simulate(".op\nH1 2 0 V1 2\nV1 1 0 5\nR1 1 0 1k\nR2 2 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "i(V1)"), -5e-3));
    assert!(close(waveform_value(&r, "v(2)"), -0.01));
    assert!(close(waveform_value(&r, "i(H1)"), 1e-5));
    assert!(close(waveform_value(&r, "i(R2)"), -1e-5));
}

#[test]
fn t1a_ccvs_controls_ccvs() {
    let r = simulate(".op\nV1 1 0 5\nR1 1 0 1k\nH1 2 0 V1 2\nR2 2 0 1k\nH2 3 0 H1 3\nR3 3 0 1k\n")
        .unwrap();
    assert!(close(waveform_value(&r, "i(V1)"), -5e-3));
    assert!(close(waveform_value(&r, "v(2)"), -0.01));
    assert!(close(waveform_value(&r, "i(H1)"), 1e-5));
    // v(3) = 3 · i(H1); the chain stays in the microampere range.
    assert!(close(waveform_value(&r, "v(3)"), 3e-5));
    assert!(close(waveform_value(&r, "i(H2)"), -3e-8));
    assert!(close(waveform_value(&r, "i(R3)"), 3e-8));
}

#[test]
fn t1a_ctrl_by_inductor_error() {
    // Inductors carry no branch (documented divergence vs C's CKTfndBranch).
    expect_err(
        "V1 1 0 5\nL1 2 3 1\nR1 2 0 1k\nR2 3 0 1k\nF1 4 0 L1 1\nR3 4 0 1k\n.op",
        "'F1': unknown controlling source 'L1'",
        Some(5),
    );
}

#[test]
fn t1a_ctrl_unknown_error() {
    expect_err(
        "V1 1 0 5\nR1 1 0 1k\nH1 2 0 XX 2\n.op",
        "'H1': unknown controlling source 'XX'",
        Some(3),
    );
}

#[test]
fn t1a_shorted_ccvs_error() {
    expect_err(
        "V1 1 0 5\nR1 1 0 1k\nH1 2 2 V1 2\n.op",
        "instance 'H1' is a shorted CCVS",
        Some(3),
    );
}

#[test]
fn t1a_shorted_vcvs_error() {
    expect_err(
        "V1 1 0 5\nR1 1 0 1k\nE1 2 2 1 0 2\n.op",
        "instance 'E1' is a shorted VCVS",
        Some(3),
    );
}

#[test]
fn t1a_missing_gain_error() {
    expect_err(
        "V1 1 0 5\nR1 1 0 1k\nH1 2 0 V1\n.op",
        "'H1': missing gain",
        Some(3),
    );
}

#[test]
fn t1a_ctrl_extra_param_error() {
    expect_err(
        "V1 1 0 5\nR1 1 0 1k\nH1 2 0 V1 2 m=1\n.op",
        "'H1': unknown parameter 'm=1'",
        Some(3),
    );
}

#[test]
fn t1a_nlin_path_vcvs() {
    let r = simulate(
        ".op\nV1 1 0 5\nR1 1 2 1k\nD1 2 0 DM\nE1 3 0 2 0 2\nR3 3 0 1k\n.model DM d is=1e-14 n=1\n",
    )
    .unwrap();
    // Nonlinear path: the E branch row rides on the base MNA matrix.
    let v2 = waveform_value(&r, "v(2)");
    assert!((v2 - 0.6928).abs() <= 0.005, "v(2)={v2}");
    let v3 = waveform_value(&r, "v(3)");
    assert!((v3 - 1.3856).abs() <= 0.01, "v(3)={v3}");
    let ie = waveform_value(&r, "i(E1)");
    assert!((ie + 1.3856e-3).abs() <= 5e-5, "i(E1)={ie}");
    let id = waveform_value(&r, "i(D1)");
    assert!((id - 4.307e-3).abs() <= 5e-5, "i(D1)={id}");
}

#[test]
fn t1a_nlin_path_ccvs() {
    let r = simulate(
        ".op\nV1 1 0 5\nR1 1 2 1k\nD1 2 0 DM\nH1 3 0 V1 2\nR3 3 0 1k\n.model DM d is=1e-14 n=1\n",
    )
    .unwrap();
    let v2 = waveform_value(&r, "v(2)");
    assert!((v2 - 0.6928).abs() <= 0.005, "v(2)={v2}");
    let iv = waveform_value(&r, "i(V1)");
    assert!((iv + 4.307e-3).abs() <= 5e-5, "i(V1)={iv}");
    // v(3) = 2 · i(V1) ≈ −8.614 mV (millivolt, not volt).
    let v3 = waveform_value(&r, "v(3)");
    assert!((v3 + 8.614e-3).abs() <= 1e-4, "v(3)={v3}");
    let ih = waveform_value(&r, "i(H1)");
    assert!((ih - 8.614e-6).abs() <= 1e-7, "i(H1)={ih}");
}

#[test]
fn t1a_v_line_stays_independent() {
    // The C `V`-ccvs 4-node form is rejected; CCVS is `H`-only.
    expect_err(
        "V1 1 0 V2 5\n.op",
        "invalid source value: 'V2 5' (expected '<v>', 'DC <v> [AC <v>]', or '<v> AC <v>')",
        Some(1),
    );
}
