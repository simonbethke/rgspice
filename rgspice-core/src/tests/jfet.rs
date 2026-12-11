//! JFET njf/pjf: model parsing, instance rules, channel behaviour.

use super::common::{close, expect_parse_err, jfet_of, nl, parsed, waveform_value};
use crate::simulate;

#[test]
fn jfet_njf_saturation() {
    // Row 1: NJF, vgs = −2, vto = −3 → vgst = 1; vgd = −5, vds = 3.
    // vgst (1) < vds (3) → saturation. b = 1, b_fac = (1−b)/(pb−vt0) = 0
    // → cdrain = beta·vgst²·(b + 0) = 1e-4·1·1 = 1e-4.
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ",
        ".model MODJ NJF VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), 1e-4));
    assert!(close(waveform_value(&r, "v(1)"), -2.0));
    assert!(close(waveform_value(&r, "v(2)"), 5.0));
    assert!(close(waveform_value(&r, "i(VDD)"), -1e-4));
}

#[test]
fn jfet_njf_linear() {
    // Row 2: vgs = −2 → vgst = 1; vgd = −2.5, vds = 0.5. vgst (1) >= vds
    // (0.5) → linear region. apart = 2b = 2 (b_fac = 0);
    // cpart = vds·(vds·(0 − b) + vgst·apart) = 0.5·(−0.5 + 2) = 0.75
    // → i = 7.5e-5.
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 0.5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ",
        ".model MODJ NJF VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), 7.5e-5));
}

#[test]
fn jfet_njf_inverse() {
    // Row 3: drain below source → vds = −0.5 < 0 → inverse mode.
    // vgd = −1.5, vgdt = vgd − vto = 1.5; vgdt + vds = 1 >= 0 → inverse
    // linear. apart = 2b = 2; cpart = vds·(−vds·(0 − b) + vgdt·apart)
    // = −0.5·(0.5 + 3) = −1.25 → i = −1.25e-4 (inverted sign).
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 -0.5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ",
        ".model MODJ NJF VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), -1.25e-4));
}

#[test]
fn jfet_cutoff() {
    // Row 4: vgs = −4 < vto = −3 → vgst = −1 <= 0 → cutoff (normal mode),
    // cdrain = 0; both ideal sources hold the node voltages.
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -4",
        "J1 2 1 0 MODJ",
        ".model MODJ NJF VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), 0.0));
    assert!(close(waveform_value(&r, "v(1)"), -4.0));
    assert!(close(waveform_value(&r, "v(2)"), 5.0));
}

#[test]
fn jfet_pjf_polarity() {
    // Row 5: PJF → type_ = −1 flips vgs/vgd: vgs = −(1 − 0) = −1,
    // vgd = −(1 − 0.5) = −0.5, vds = −0.5 → inverse mode; vgdt = vgd − vto
    // = 1.5, vgdt + vds = 1 >= 0 → inverse linear, cpart = −1.25 → i = −1.25e-4.
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 0.5",
        "VGS 1 0 1",
        "J1 2 1 0 MPJ",
        ".model MPJ PJF VTO=-2 BETA=1E-4",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), -1.25e-4));
}

#[test]
fn jfet_gate_diode_reverse() {
    // Row 6: gate strongly reverse-biased (−5 V through the R1/R2 divider).
    // vgst = −2.5 − (−2) = −0.5 → cutoff; node 2 sits at the divider
    // midpoint (−2.5 V) and node 4 at 5 V, each up to the gmin-scale
    // gate-diode corrections (~1e-9 V with R3 = 100). The gate current is
    // not reported, so only the divider voltages and i(J1) = 0 are checked.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 -5",
        "R1 1 2 100",
        "R2 2 0 100",
        "VDD 3 0 5",
        "R3 3 4 100",
        "J1 4 2 0 MODJ",
        ".model MODJ NJF",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), 0.0));
    // The gmin-scale gate-diode currents shift node 2 by ~5e-10 V plus the
    // diag-gmin perturbation; the manual 1e-7 band absorbs them (the
    // `close()` band is too tight for this node).
    assert!((waveform_value(&r, "v(2)") - (-2.5)).abs() < 1e-7);
    assert!(close(waveform_value(&r, "v(4)"), 5.0));
    assert!(close(waveform_value(&r, "i(R3)"), 0.0));
}

#[test]
fn jfet_rd_rs_prime_nodes() {
    // Row 7: RD/RS ≠ 0 → drain/source prime nodes. Series path
    // 5 V → R3(1k) → node 2 → RD(200) → channel → RS(100) → 0.
    // vgst_int = 1 − 100·i (RS feedback), vds_int ≈ 4.87 → saturation →
    // the self-consistency i = 1e-4·(1 − 100 i)² is the quadratic
    // i² − 1.02 i + 1e-4 = 0, i = (1.02 − √1.04)/2 ≈ 9.804864072e-5.
    let i = (1.02 - 1.04f64.sqrt()) / 2.0;
    let r = simulate(&nl(&[
        ".op",
        "VDD 5 0 5",
        "R3 5 2 1k",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ",
        ".model MODJ NJF VTO=-3 BETA=1E-4 RD=200 RS=100",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), i));
    assert!(close(waveform_value(&r, "i(R3)"), i));
    assert!(close(waveform_value(&r, "v(1)"), -2.0));
    // v(2) = 5 − 1000·i; the solver's node-voltage corrections (~1e-8) are
    // larger than the `close()` band, so a manual 1e-7 tolerance.
    assert!((waveform_value(&r, "v(2)") - (5.0 - 1000.0 * i)).abs() < 1e-7);
}

#[test]
fn jfet_no_prime_nodes_when_rd_rs_zero() {
    // Row 8: RD/RS = 0 → no prime nodes in the matrix; the waveforms
    // contain only the external nodes (first-appearance order, v(0)
    // included) and the device currents in netlist order.
    let r = simulate(&nl(&[
        ".op",
        "VDD 5 0 5",
        "R3 5 2 1k",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ",
        ".model MODJ NJF VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["v(5)", "v(0)", "v(2)", "v(1)", "i(VDD)", "i(R3)", "i(VGS)", "i(J1)"]
    );
    assert!(close(waveform_value(&r, "i(J1)"), 1e-4));
    assert!(close(waveform_value(&r, "i(R3)"), 1e-4));
    // v(2) = 5 − 1k·1e-4 = 4.9; manual band (solver node corrections).
    assert!((waveform_value(&r, "v(2)") - 4.9).abs() < 1e-7);
}

#[test]
fn jfet_m_scaling() {
    // Row 9: `m=3` scales the stamped current: i(J1) = m·cdrain = 3e-4.
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ m=3",
        ".model MODJ NJF VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), 3e-4));
}

#[test]
fn jfet_leading_value_area() {
    // Row 10: the leading value (first token after the model token) is the
    // area → i = 2·1e-4. An explicit `area=` is still parsed but the
    // leading value overrides it (`leading.or(area)`).
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ 2",
        ".model MODJ NJF VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), 2e-4));
    let circuit = parsed(
        ".op\nVDD 2 0 5\nVGS 1 0 -2\nJ1 2 1 0 MODJ 2 area=5\n.model MODJ NJF VTO=-3 BETA=1E-4",
    );
    assert_eq!(jfet_of(&circuit, "J1").area, 2.0);
}

#[test]
fn jfet_off() {
    // Row 11: `off` only zeroes the Jct/Fix init (vgs = vgd = 0); FLOAT
    // takes the normal rhsOld + limits path, so an off JFET conducts at
    // the solved operating point (diode/BJT pattern, R9). This deck is
    // row 1: vgs = −2 → vgst = 1, vds = 5 → saturation → i = 1e-4.
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ off=1",
        ".model MODJ NJF VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), 1e-4));
    let r2 = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ off",
        ".model MODJ NJF VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r2, "i(J1)"), 1e-4));
}

#[test]
fn jfet_temperature() {
    // Row 12: instance `temp=50` (°C) → T = 323.15 K; with TCV = 0.01 and
    // tnom = 300.15: t_threshold = −3 − 0.01·23 = −3.23, vgst = −2 −
    // (−3.23) = 1.23 → saturation i = 1e-4·1.23² = 1.5129e-4. Expected
    // value recomputed here with the same f64 formula (t6 pattern).
    let t = 50.0 + 273.15;
    let t_threshold = -3.0 - 0.01 * (t - 300.15);
    let vgst = -2.0 - t_threshold;
    let i = 1e-4 * vgst * vgst;
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ temp=50",
        ".model MODJ NJF VTO=-3 BETA=1E-4 TCV=0.01",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), i));
}

#[test]
fn jfet_instance_temp_dtemp_resolution() {
    // Row 13: structural check of the parse-time folding (instance wins
    // over the model default; `temp`/`dtemp` are stored independently and
    // the `temp` branch wins at solve time).
    // Instance `temp=` beats the model default.
    let circuit = parsed(".model M NJF temp=25\nJ1 2 1 0 M temp=50");
    assert_eq!(jfet_of(&circuit, "J1").temp, Some(50.0));
    // Model default alone.
    let circuit = parsed(".model M NJF temp=25\nJ1 2 1 0 M");
    assert_eq!(jfet_of(&circuit, "J1").temp, Some(25.0));
    // Instance `dtemp=` beats the model default.
    let circuit = parsed(".model M NJF dtemp=20\nJ1 2 1 0 M dtemp=5");
    assert_eq!(jfet_of(&circuit, "J1").dtemp, Some(5.0));
    // `dtemp=` alone: `temp` stays None (solve falls back to CKTtemp + dtemp).
    let circuit = parsed(".model M NJF\nJ1 2 1 0 M dtemp=10");
    let j = jfet_of(&circuit, "J1");
    assert_eq!(j.temp, None);
    assert_eq!(j.dtemp, Some(10.0));
    // Model `temp` + instance `dtemp`: the `temp` branch wins at solve.
    let circuit = parsed(".model M NJF temp=25\nJ1 2 1 0 M dtemp=10");
    let j = jfet_of(&circuit, "J1");
    assert_eq!(j.temp, Some(25.0));
    assert_eq!(j.dtemp, Some(10.0));
}

#[test]
fn jfet_model_rule3_defaults() {
    // Row 14: model-line rule-3 instance defaults (first occurrence wins),
    // overridden by the instance line.
    // Model `AREA=2` default → i = 2·1e-4.
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ",
        ".model MODJ NJF VTO=-3 BETA=1E-4 AREA=2",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), 2e-4));
    // Duplicate: the first occurrence wins (AREA=2, not 5).
    let circuit = parsed(".model M NJF AREA=2 AREA=5\nJ1 2 1 0 M");
    assert_eq!(jfet_of(&circuit, "J1").area, 2.0);
    // Model `off` default.
    let circuit = parsed(".model M NJF off\nJ1 2 1 0 M");
    assert!(jfet_of(&circuit, "J1").off);
    // Instance `area=3` overrides the model `AREA=2` → i = 3e-4.
    let r2 = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ area=3",
        ".model MODJ NJF VTO=-3 BETA=1E-4 AREA=2",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r2, "i(J1)"), 3e-4));
}

#[test]
fn jfet_model_m_level_discarded() {
    // Row 15: `m=` and `level=` on the model line parse and are discarded
    // (the device multiplier comes from the instance line; level 1 is the
    // only JFET module, absent/0/1 all select it).
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ",
        ".model MODJ NJF M=3 LEVEL=1 VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), 1e-4));
    let r2 = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ",
        ".model MODJ NJF LEVEL=0 VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r2, "i(J1)"), 1e-4));
}

#[test]
fn jfet_short_line_error() {
    // Row 16: fewer than four tokens after the name → the generic invalid
    // device line error (checked before the model lookup).
    expect_parse_err("deck\nJ1 2 1", "not a valid device line: 'J1 2 1'", Some(2));
    expect_parse_err(
        "deck\nJ1 2 1 0",
        "not a valid device line: 'J1 2 1 0'",
        Some(2),
    );
}

#[test]
fn jfet_unknown_model_errors() {
    // Row 17: a wrong-type or undeclared model on the `J` line is one error
    // (`unknown model '<tok>'`; the C auto-default divergence is recorded).
    expect_parse_err(".model BJ npn\nJ1 2 1 0 BJ", "unknown model 'BJ'", Some(2));
    expect_parse_err("deck\nJ1 2 1 0 NOPE", "unknown model 'NOPE'", Some(2));
}

#[test]
fn jfet_level2_error() {
    // Row 18: only level 1 is ported; any other level is rejected at parse
    // time (one message for everything, recorded divergence).
    expect_parse_err(
        ".model X NJF LEVEL=2\nJ1 2 1 0 X",
        "jfet model level 2 not supported",
        Some(1),
    );
}

#[test]
fn jfet_unknown_param_error() {
    // Row 19: model-line rules 4/5 quote the full token as written; the
    // instance-line rule 3 quotes the bare name. Model params are
    // case-insensitive (`vgs` ∈ JFET_MODEL_RULE4), instance params
    // case-sensitive (`vgs` ∈ JFET_INST_RULE4).
    expect_parse_err(
        ".model MODJ NJF XX=1",
        "unrecognized parameter 'XX=1'",
        Some(1),
    );
    expect_parse_err(
        ".model MODJ NJF VGS=1",
        "parameter 'VGS=1' not supported",
        Some(1),
    );
    expect_parse_err(
        ".model MODJ NJF\nJ1 2 1 0 MODJ XX=1",
        "unknown instance parameter 'XX'",
        Some(2),
    );
    expect_parse_err(
        ".model MODJ NJF\nJ1 2 1 0 MODJ vgs=1",
        "parameter 'vgs=1' not supported",
        Some(2),
    );
}

#[test]
fn jfet_m_nonpositive_warning() {
    // Row 20: `m=0` → warning + reset to 1 (same rule as the `D` line);
    // the current is the unmultiplied saturation value.
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ m=0",
        ".model MODJ NJF VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    assert_eq!(
        r.warnings,
        vec!["m must be positive, using 1 instead".to_string()]
    );
    assert!(close(waveform_value(&r, "i(J1)"), 1e-4));
}

#[test]
fn jfet_fc_too_large_warning() {
    // Row 21: `fc > 0.95` (strict) → one clamp warning per model at solve
    // time; `fc` is inert in `.op` otherwise, so the current is unchanged.
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ",
        ".model MODJ NJF VTO=-3 BETA=1E-4 FC=0.99",
    ]))
    .unwrap();
    assert_eq!(
        r.warnings,
        vec!["'MODJ': Depletion cap. coefficient too large, limited to .95".to_string()]
    );
    assert!(close(waveform_value(&r, "i(J1)"), 1e-4));
    // `fc = 0.95` exactly is not "too large".
    let r2 = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ",
        ".model MODJ NJF VTO=-3 BETA=1E-4 FC=0.95",
    ]))
    .unwrap();
    assert!(r2.warnings.is_empty());
}

#[test]
fn jfet_golden_fixture() {
    // Row 22: the ngspice fixture `tests/jfet/jfet_vds-vgs.cir` (2N4221 at
    // the `.op` point VD=25, VG=-2; the fixture's `.dc`/`.print` are not
    // supported, so this is the same netlist in `.op` form). RD=200 puts a
    // drain prime node between the source and the channel, so the channel
    // sees `vds = 25 - 200*i`; the expected current is the fixed point of
    // that self-consistency (contraction factor 3.7e-4, saturating in a
    // few iterations). C's own `.out` prints 9.68268e-4.
    let mut i = 9.7e-4;
    for _ in 0..20 {
        i = 4.1e-4 * 1.5 * 1.5 * (1.0 + 0.002 * (25.0 - 200.0 * i));
    }
    let r = simulate(&nl(&[
        ".op",
        "j1 2 1 0 MODJ",
        "VD 2 0 25",
        "VG 1 0 -2",
        ".model MODJ NJF LEVEL=1 VTO=-3.5 BETA=4.1E-4 LAMBDA=0.002 RD=200",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "v(1)"), -2.0));
    assert!(close(waveform_value(&r, "v(2)"), 25.0));
    assert!(close(waveform_value(&r, "i(j1)"), i));
    assert!(close(waveform_value(&r, "i(VD)"), -i));
    // Gate current: only the reverse-biased gate diode (~1e-11 A, dominated
    // by the gmin conductance); too small to hand-derive to 1e-9.
    assert!(waveform_value(&r, "i(VG)").abs() < 1e-9);
}
