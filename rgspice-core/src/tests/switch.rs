//! Voltage-controlled switch: model parsing, on/off states.

use super::common::{expect_parse_err, parsed, switch_model_of, switch_of, waveform_value};
use crate::simulate;

#[test]
fn s2_switch_model_defaults() {
    let circuit = parsed(".model SM sw");
    let m = switch_model_of(&circuit, "SM");
    assert_eq!(m.vt, 0.0);
    assert_eq!(m.vh, 0.0);
    assert_eq!(m.ron, None);
    assert_eq!(m.roff, None);
    assert_eq!(m.def_state, None);
}

#[test]
fn s2_switch_instance() {
    // `on`/`off` on the instance line: last occurrence wins.
    assert_eq!(
        switch_of(&parsed(".model SM sw\nS1 1 0 2 3 SM on off"), "S1").initial_state,
        Some(false)
    );
    assert_eq!(
        switch_of(&parsed(".model SM sw\nS1 1 0 2 3 SM off on"), "S1").initial_state,
        Some(true)
    );
    // Model-line defaults: first occurrence wins.
    assert_eq!(
        switch_of(&parsed(".model SM sw off on\nS1 1 0 2 3 SM"), "S1").initial_state,
        Some(false)
    );
    assert_eq!(
        switch_of(&parsed(".model SM sw on off\nS1 1 0 2 3 SM"), "S1").initial_state,
        Some(true)
    );
    // No state → None; the leading value is consumed and ignored.
    assert_eq!(
        switch_of(&parsed(".model SM sw\nS1 1 0 2 3 SM"), "S1").initial_state,
        None
    );
    assert_eq!(
        switch_of(&parsed(".model SM sw\nS1 1 0 2 3 SM 7 on"), "S1").initial_state,
        Some(true)
    );
    // Instance rule 4 (full token) / rule 3 (bare name).
    expect_parse_err(
        ".model SM sw\nS1 1 0 2 3 SM vt=1",
        "parameter 'vt=1' not supported in stage S2",
        Some(2),
    );
    expect_parse_err(
        ".model SM sw\nS1 1 0 2 3 SM foo=1",
        "unknown instance parameter 'foo'",
        Some(2),
    );
    // Four nodes and a declared model are required.
    expect_parse_err(
        "S1 1 2 3 SM",
        "not a valid device line: 'S1 1 2 3 SM'",
        Some(1),
    );
    expect_parse_err("S1 1 0 2 3 NOPE", "unknown model 'NOPE'", Some(1));
}

#[test]
fn s2_switch_on_off() {
    // On: v_ctrl = 5 > vt = 0 → REALLY_ON (g = 1/1k): the 1k/1k divider
    // gives v(2) = 5, i(S1) = 5 mA.
    let r = simulate(
        ".op\nV1 1 0 10\nR1 1 2 1k\nVc 3 0 5\nS1 2 0 3 0 M\n.model M sw vt=0 vh=0 ron=1k roff=1T",
    )
    .unwrap();
    let v2 = waveform_value(&r, "v(2)");
    assert!((v2 - 5.0).abs() <= 0.01, "v(2)={v2}");
    let is = waveform_value(&r, "i(S1)");
    assert!((is - 5e-3).abs() <= 5e-5, "i(S1)={is}");
    // Waveform order: nodes first appearance, then device currents.
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["v(1)", "v(0)", "v(2)", "v(3)", "i(V1)", "i(R1)", "i(Vc)", "i(S1)"]
    );

    // Off: v_ctrl = 0 < vt = 1 → REALLY_OFF (g = 1/1T): the 1 kΩ /
    // 1 TΩ divider sits 1e-8 below 10 V, i(S1) ≈ 1e-11.
    let r = simulate(
        ".op\nV1 1 0 10\nR1 1 2 1k\nVc 3 0 0\nS1 2 0 3 0 M\n.model M sw vt=1 vh=0 ron=1k roff=1T",
    )
    .unwrap();
    let v2 = waveform_value(&r, "v(2)");
    assert!((v2 - 10.0).abs() <= 0.01, "v(2)={v2}");
    let is = waveform_value(&r, "i(S1)");
    assert!((is - 1e-11).abs() <= 5e-11, "i(S1)={is}");
}
