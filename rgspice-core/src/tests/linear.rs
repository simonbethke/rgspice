//! Linear `.op` path and MNA singularities.

use super::common::{close, expect_err, waveform_value};
use crate::simulate;

#[test]
fn op_01_vdivider() {
    let r = simulate(".op\nV1 1 0 5\nR1 1 2 1k\nR2 2 0 4k\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "v(2)"), 4.0));
    assert!(close(waveform_value(&r, "i(R1)"), 1e-3));
    assert!(close(waveform_value(&r, "i(R2)"), 1e-3));
    assert!(close(waveform_value(&r, "i(V1)"), -1e-3));
    // Node order: first appearance 1, 0, 2 — reference reported where it appears.
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["v(1)", "v(0)", "v(2)", "i(V1)", "i(R1)", "i(R2)"]
    );
}

#[test]
fn op_06_floating_node_singular() {
    expect_err(
        ".op\nV1 1 0 5\nC1 1 2 10u\n",
        "singular matrix in .op — a node has no DC path to the reference, or ideal voltage sources form a loop without resistance",
        None,
    );
}

#[test]
fn op_06b_singular_with_zero_thresholds() {
    // pivtol = 0: the pivot test is off; the finiteness fallback
    // must still catch the break (zero row/col at node 2).
    expect_err(
        ".op\n.options pivtol=0 pivrel=0\nV1 1 0 5\nC1 1 2 10u\n",
        "singular matrix in .op — a node has no DC path to the reference, or ideal voltage sources form a loop without resistance",
        None,
    );
}

#[test]
fn op_07_no_reference() {
    expect_err(
        ".op\nR1 1 2 1k\n",
        "circuit has no reference node '0' (or 'gnd')",
        None,
    );
}

#[test]
fn op_08_vsource_loop_singular() {
    expect_err(
        ".op\nV1 1 0 5\nV2 1 0 3\n",
        "singular matrix in .op — a node has no DC path to the reference, or ideal voltage sources form a loop without resistance",
        None,
    );
}

#[test]
fn op_10_gnd_alias() {
    let r = simulate(".op\nV1 out gnd 5\nR1 out gnd 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(out)"), 5.0));
    // Canonical node set contains `0`.
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert!(names.contains(&"v(0)"));
    assert!(!names.contains(&"v(gnd)"));
}

#[test]
fn op_11_negative_source() {
    let r = simulate(".op\nV1 1 0 -5\nR1 1 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), -5.0));
    assert!(close(waveform_value(&r, "i(R1)"), -5e-3));
    assert!(close(waveform_value(&r, "i(V1)"), 5e-3));
}

#[test]
fn op_19_no_op() {
    expect_err(
        "R1 1 0 1k\n",
        "no analysis specified — stage S1 supports only '.op'",
        None,
    );
}
