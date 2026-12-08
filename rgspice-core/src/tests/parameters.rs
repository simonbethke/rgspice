//! Simple `.param` values and substitution.

use super::common::{close, expect_err, waveform_value};
use crate::simulate;

#[test]
fn t1a_param_subst_values() {
    let r = simulate(".param Rv=1k\n.param Vv=5\n.op\nV1 1 0 Vv\nR1 1 0 Rv\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "i(R1)"), 5e-3));
}

#[test]
fn t1a_param_subst_gain() {
    let r = simulate(".param g=2\n.op\nV1 1 0 5\nR1 1 2 1k\nR2 2 0 1k\nE1 3 0 2 0 g\nR3 3 0 1k\n")
        .unwrap();
    assert!(close(waveform_value(&r, "v(3)"), 5.0));
    assert!(close(waveform_value(&r, "i(E1)"), -5e-3));
}

#[test]
fn t1a_param_redef_last_wins() {
    let r = simulate(".param Rv=1k\n.param Rv=2k\n.op\nV1 1 0 4\nR1 1 0 Rv\n").unwrap();
    assert!(close(waveform_value(&r, "i(R1)"), 2e-3));
}

#[test]
fn t1a_param_undefined_error() {
    expect_err("V1 1 0 5\nR1 1 0 Rv\n.op", "invalid value 'Rv'", Some(2));
}

#[test]
fn t1a_param_multi_pair_semicolon() {
    let r = simulate(".param Ra=1k ; Rb=2k\n.op\nV1 1 0 3\nR1 1 0 Ra\nR2 1 0 Rb\n").unwrap();
    assert!(close(waveform_value(&r, "i(R1)"), 3e-3));
    assert!(close(waveform_value(&r, "i(R2)"), 1.5e-3));
}

#[test]
fn t1a_param_malformed_line_error() {
    expect_err(".param Rv\n", "invalid .param line: '.param Rv'", Some(1));
}

#[test]
fn t1a_param_bad_name_error() {
    expect_err(".param 1Rv=1k\n", "invalid parameter name '1Rv'", Some(1));
}

#[test]
fn t1a_param_in_model() {
    let r = simulate(".param Is=1e-14\n.op\nV1 1 0 5\nR1 1 2 1k\nD1 2 0 DM\n.model DM d is=Is\n")
        .unwrap();
    // Identical operating point to `s2_diode_clamp` (is = 1e-14, n = 1).
    let v2 = waveform_value(&r, "v(2)");
    assert!((v2 - 0.6928).abs() <= 0.005, "v(2)={v2}");
    let id = waveform_value(&r, "i(D1)");
    assert!((id - 4.307e-3).abs() <= 5e-5, "i(D1)={id}");
}

#[test]
fn t1a_param_in_options() {
    let r = simulate(".param pt=1e-13\n.options pivtol=pt\n.op\nV1 1 0 5\nR1 1 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
}

#[test]
fn t1a_param_in_instance() {
    let r = simulate(
        ".param A=10\n.op\nV1 1 0 5\nR1 1 2 1k\nD1 2 0 DM area=A\n.model DM d is=1e-14 n=1\n",
    )
    .unwrap();
    // area 10 ⇒ is·10 = 1e-13: the drop is lower (−vt·ln 10 ≈ −0.0595).
    let v2 = waveform_value(&r, "v(2)");
    assert!((v2 - 0.6337).abs() <= 0.005, "v(2)={v2}");
    let id = waveform_value(&r, "i(D1)");
    assert!((id - 4.366e-3).abs() <= 5e-5, "i(D1)={id}");
}
