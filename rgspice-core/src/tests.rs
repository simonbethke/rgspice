//! Stage S1 required test cases — the 22 rows of `docs/netlist-subset.md`
//! ("S1 — required test cases"), plus the remaining error-table rows.
//! All values are hand-computed closed forms (no C toolchain on this host).
//!
//! S2.1: the two-pass parser (model statements, parameter classification,
//! D/Q/S device lines) — structural assertions on `crate::parser::parse`.

use crate::{simulate, simulate_collect, Error, SimulationResult};

/// Relative/absolute mixed comparison with a 1e-9 band — ample for an exact
/// linear solve (LU error is ~1e-15).
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * (1.0 + a.abs().max(b.abs()))
}

/// Value of waveform `name` (panic message includes the name on failure).
fn waveform_value(r: &SimulationResult, name: &str) -> f64 {
    r.waveforms
        .iter()
        .find(|waveform| waveform.name == name)
        .map(|waveform| waveform.points[0])
        .unwrap_or_else(|| {
            panic!(
                "waveform '{name}' missing (have {:?})",
                r.waveforms
                    .iter()
                    .map(|waveform| &waveform.name)
                    .collect::<Vec<_>>()
            )
        })
}

/// Panic message that includes both message and line for debugging.
fn detail(e: &Error) -> String {
    format!("message={} line={:?}", e.message, e.line)
}

fn expect_err(input: &str, msg: &str, line: Option<u32>) {
    let e = simulate(input).expect_err(&detail(&simulate(input).unwrap_err()));
    let d = detail(&e);
    assert_eq!(e.message, msg, "{}", d);
    assert_eq!(e.line, line, "{}", d);
}

// ── 1–13: result cases ────────────────────────────────────────────────────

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
fn op_04_inductor_dc() {
    let r = simulate(".op\nV1 1 0 5\nL1 1 2 1m\nR1 2 0 250\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "v(2)"), 5.0));
    assert!(close(waveform_value(&r, "i(L1)"), 2e-2));
    assert!(close(waveform_value(&r, "i(V1)"), -2e-2));
}

#[test]
fn op_05_cap_op_open() {
    let r = simulate(".op\nV1 1 0 3\nC1 1 2 10u\nR1 2 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 3.0));
    assert!(close(waveform_value(&r, "v(2)"), 0.0));
    assert!(close(waveform_value(&r, "i(C1)"), 0.0));
    assert!(close(waveform_value(&r, "i(V1)"), 0.0));
    assert!(close(waveform_value(&r, "i(R1)"), 0.0));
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
fn op_09_suffix_midnumber() {
    // Continuation (`+`) joins `V1 1 0` with `5`; `1k5`/`3k5` are mid-number
    // units (1500 / 3500 ohms). v2 = 5 * 3500 / 5000 = 3.5.
    let r = simulate(".op\nV1 1 0\n+ 5\nR1 1 2 1k5\nR2 2 0 3k5\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "v(2)"), 3.5));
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
fn op_12_ac_ignored_in_op() {
    let r = simulate(".op\nV1 1 0 DC 5 AC 10\nR1 1 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
}

#[test]
fn op_13_options_ok() {
    let r = simulate(".op\n.options reltol=1e-4 abstol=1e-12 gminfactor=20\nV1 1 0 5\nR1 1 0 1k\n")
        .unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
}

// ── 14–19, 22: parse-time error table rows ───────────────────────────────

#[test]
fn op_14_options_unknown_key() {
    expect_err(
        ".op\n.options bogus=1\n",
        "unknown .options key 'bogus'",
        Some(2),
    );
}

#[test]
fn op_15_unsupported_statement() {
    expect_err(
        ".control\n",
        "unsupported statement '.control' (not yet implemented)",
        Some(1),
    );
}

#[test]
fn op_16_multiplier_rejected() {
    expect_err(
        ".op\nV1 1 0 5 m=2\n",
        "multiplier 'm=' is not yet implemented",
        Some(2),
    );
}

#[test]
fn op_17_zero_resistance() {
    expect_err(
        ".op\nV1 1 0 5\nR1 1 0 0\n",
        "R1: resistance value must be > 0",
        Some(3),
    );
}

#[test]
fn op_18_duplicate_name() {
    expect_err(
        ".op\nR1 1 0 1k\nR1 2 0 2k\nV1 1 0 5\n",
        "duplicate device name 'R1'",
        Some(3),
    );
}

#[test]
fn op_19_no_op() {
    expect_err(
        "R1 1 0 1k\n",
        "no analysis specified — stage S1 supports only '.op'",
        None,
    );
}

#[test]
fn op_20_end_stops_parsing() {
    let r = simulate(".op\nR1 1 0 1k\nV1 1 0 5\n.end\nV2 9 0 9\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, vec!["v(1)", "v(0)", "i(R1)", "i(V1)"]);
    assert!(!names.contains(&"v(9)"));
}

#[test]
fn op_21_title() {
    let r = simulate(".title My circuit\n.op\nV1 1 0 5\nR1 1 0 1k\n").unwrap();
    assert_eq!(r.title.as_deref(), Some("My circuit"));
    assert!(r.warnings.is_empty());
}

#[test]
fn op_22_malformed_line() {
    // Two tokens only — a node, not a value. `1k` is a legal node name.
    let e = simulate(".op\nR1 1 1k\n").unwrap_err();
    assert_eq!(e.message, "not a valid device line: 'R1 1 1k'");
    assert_eq!(e.line, Some(2));
}

#[test]
fn op_23_suffix_trailing_junk() {
    // `10PF` = 10p = 1e-11: the trailing `F` is ignored after the scale
    // char (C `inpeval.c:143-193` `default: break`). i(R1) = 5 / 1e-11.
    let r = simulate(".op\nV1 1 0 5\nR1 1 0 10PF\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "i(R1)"), 5e11));
    assert!(close(waveform_value(&r, "i(V1)"), -5e11));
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

// ── 21 row variants + remaining error-table rows ─────────────────────────

#[test]
fn err_ops_twice() {
    expect_err(
        ".op\nV1 1 0 5\nR1 1 0 1k\n.op\n",
        ".op given more than once",
        Some(4),
    );
}

#[test]
fn err_title_twice() {
    expect_err(
        ".title A\n.title B\n.op\n",
        ".title given more than once",
        Some(2),
    );
}

#[test]
fn err_op_arguments() {
    expect_err(
        ".op 5V\n",
        "unsupported arguments to '.op' (not yet implemented in stage S1)",
        Some(1),
    );
}

#[test]
fn err_title_empty() {
    expect_err(
        ".title\n.op\n",
        "'.title' requires a text argument",
        Some(1),
    );
}

#[test]
fn err_bad_node() {
    expect_err(".op\nV1 1 @ 0 5\n", "invalid node name '@'", Some(2));
}

#[test]
fn err_unrecognized_device() {
    // `X` is a subcircuit-instance prefix from T1b; a truly unknown prefix
    // is `Y`.
    expect_err(".op\nY1 1 0 5\n", "unrecognized device 'Y1'", Some(2));
}

#[test]
fn err_invalid_value() {
    expect_err(".op\nR1 1 0 abc\n", "invalid value 'abc'", Some(2));
}

#[test]
fn err_source_shape() {
    expect_err(
        ".op\nV1 1 0 DC DC 5\n",
        "invalid source value: 'DC DC 5' (expected '<v>', 'DC <v> [AC <v>]', or '<v> AC <v>')",
        Some(2),
    );
}

#[test]
fn err_unknown_source_function() {
    // `PULSE(0 5 1n 1n 1n 1 1)` is valid (t=0 -> V1); an unknown function
    // name is rejected instead (docs "Functional sources (t=0
    // evaluation)").
    expect_err(
        ".op\nV1 1 0 TRNOISE(0 1 1k)\nR1 1 0 1k\n",
        "unknown source function 'TRNOISE'",
        Some(2),
    );
    expect_err(
        ".op\nV1 1 0 PULSE(1)\nR1 1 0 1k\n",
        "source function 'PULSE' requires at least 2 arguments",
        Some(2),
    );
    expect_err(
        ".op\nV1 1 0 PULSE(0\nR1 1 0 1k\n",
        "unbalanced parentheses in source value 'PULSE(0'",
        Some(2),
    );
}

#[test]
fn err_extra_param() {
    expect_err(
        ".op\nR1 1 0 1k tc=25\n",
        "unsupported parameter 'tc=25' (not yet implemented in stage S1)",
        Some(2),
    );
}

#[test]
fn err_option_malformed() {
    expect_err(
        ".op\n.options notakeyvalue\n",
        "invalid .options entry 'notakeyvalue' (expected 'key=value')",
        Some(2),
    );
}

#[test]
fn err_option_bad_value() {
    expect_err(
        ".op\n.options reltol=abc\n",
        "invalid option value 'abc' for key 'reltol'",
        Some(2),
    );
}

#[test]
fn err_continuation_first() {
    expect_err(
        "\n+ V1 1 0 5\n",
        "continuation '+' with no preceding line",
        Some(2),
    );
}

#[test]
fn continuation_with_comment_in_between() {
    // Comment lines are transparent: they do not break the chain.
    let r = simulate(".op\nV1 1 0\n* still building\n+ 5\nR1 1 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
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
fn value_suffixes() {
    let v = crate::value::parse_value;
    assert!(close(v("1k5", 1).unwrap(), 1.5e3));
    assert!(close(v("100u4", 1).unwrap(), 100.4e-6));
    assert!(close(v("-5k", 1).unwrap(), -5e3));
    assert!(close(v("0.47M", 1).unwrap(), 0.47e6));
    assert!(close(v("2f", 1).unwrap(), 2e-15));
    assert!(close(v("3p", 1).unwrap(), 3e-12));
    assert!(close(v("4n", 1).unwrap(), 4e-9));
    assert!(close(v("5T", 1).unwrap(), 5e12));
    assert!(close(v("1.5e3", 1).unwrap(), 1.5e3));
    assert_eq!(v("abc", 1).unwrap_err().message, "invalid value 'abc'");
    assert!(v("5k.", 1).is_err());
}

#[test]
fn unit_case_insensitive_prefixes() {
    // Device prefixes are case-insensitive; the name remainder is not.
    let r = simulate(".op\nv1 1 0 5\nr2 1 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "i(v1)"), -5e-3));
    assert!(close(waveform_value(&r, "i(r2)"), 5e-3));
    // `V1` already defined as `v1`? No — different names, fine.
}

#[test]
fn case_sensitive_names_distinct() {
    // `V1` and `v1` are distinct device names.
    assert!(simulate(".op\nV1 1 0 5\nR1 1 0 1k\n").is_ok());
    assert!(simulate(".op\nv1 1 0 5\nR1 1 0 1k\n").is_ok());
    let e = simulate(".op\nV1 1 0 5\nV1 1 0 3\n").unwrap_err();
    assert_eq!(e.message, "duplicate device name 'V1'");
}

// ── S2.1: the two-pass parser (models, classification, D/Q/S lines) ─────

use crate::netlist::{
    Bjt, BjtModel, Circuit, Device, Diode, DiodeModel, Jfet, ModelDef, NodeRef, Switch, SwitchModel,
};
use crate::parser;

fn parsed(input: &str) -> Circuit {
    parser::parse(input).unwrap_or_else(|e| panic!("parse failed: {}", detail(&e)))
}

fn expect_parse_err(input: &str, msg: &str, line: Option<u32>) {
    let e = parser::parse(input).unwrap_err();
    let d = detail(&e);
    assert_eq!(e.message, msg, "{}", d);
    assert_eq!(e.line, line, "{}", d);
}

fn diode_of<'a>(circuit: &'a Circuit, name: &str) -> &'a Diode {
    match circuit.devices.iter().find(|d| d.name() == name) {
        Some(Device::Diode(d)) => d,
        Some(other) => panic!("device '{name}' is not a diode: {other:?}"),
        None => panic!("device '{name}' not found"),
    }
}

fn bjt_of<'a>(circuit: &'a Circuit, name: &str) -> &'a Bjt {
    match circuit.devices.iter().find(|d| d.name() == name) {
        Some(Device::Bjt(b)) => b,
        Some(other) => panic!("device '{name}' is not a bjt: {other:?}"),
        None => panic!("device '{name}' not found"),
    }
}

fn jfet_of<'a>(circuit: &'a Circuit, name: &str) -> &'a Jfet {
    match circuit.devices.iter().find(|d| d.name() == name) {
        Some(Device::Jfet(j)) => j,
        Some(other) => panic!("device '{name}' is not a jfet: {other:?}"),
        None => panic!("device '{name}' not found"),
    }
}

fn switch_of<'a>(circuit: &'a Circuit, name: &str) -> &'a Switch {
    match circuit.devices.iter().find(|d| d.name() == name) {
        Some(Device::Switch(s)) => s,
        Some(other) => panic!("device '{name}' is not a switch: {other:?}"),
        None => panic!("device '{name}' not found"),
    }
}

fn diode_model_of<'a>(circuit: &'a Circuit, name: &str) -> &'a DiodeModel {
    match circuit.models.iter().find(|m| m.name == name) {
        Some(m) => match &m.def {
            ModelDef::Diode(d) => d,
            other => panic!("model '{name}' is not a diode model: {other:?}"),
        },
        None => panic!("model '{name}' not found"),
    }
}

fn bjt_model_of<'a>(circuit: &'a Circuit, name: &str) -> &'a BjtModel {
    match circuit.models.iter().find(|m| m.name == name) {
        Some(m) => match &m.def {
            ModelDef::Bjt(b) => b,
            other => panic!("model '{name}' is not a bjt model: {other:?}"),
        },
        None => panic!("model '{name}' not found"),
    }
}

fn switch_model_of<'a>(circuit: &'a Circuit, name: &str) -> &'a SwitchModel {
    match circuit.models.iter().find(|m| m.name == name) {
        Some(m) => match &m.def {
            ModelDef::Switch(s) => s,
            other => panic!("model '{name}' is not a switch model: {other:?}"),
        },
        None => panic!("model '{name}' not found"),
    }
}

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
fn s2_bjt_model_defaults() {
    let circuit = parsed(".model BM npn");
    let m = bjt_model_of(&circuit, "BM");
    assert_eq!(m.type_, 1);
    assert_eq!(m.subs, 1);
    assert_eq!(m.tnom, 300.15);
    assert_eq!(m.is, 1e-16);
    assert_eq!(m.ibe, None);
    assert_eq!(m.ibc, None);
    assert_eq!(m.bf, 100.0);
    assert_eq!(m.nf, 1.0);
    assert_eq!(m.vaf, None);
    assert_eq!(m.ikf, None);
    assert_eq!(m.ise, None);
    assert_eq!(m.ne, 1.5);
    assert_eq!(m.br, 1.0);
    assert_eq!(m.nr, 1.0);
    assert_eq!(m.var, None);
    assert_eq!(m.ikr, None);
    assert_eq!(m.isc, None);
    assert_eq!(m.nc, 2.0);
    assert_eq!(m.rb, 0.0);
    assert_eq!(m.re, 0.0);
    assert_eq!(m.rc, 0.0);
    assert_eq!(m.cje, 0.0);
    assert_eq!(m.cjc, 0.0);
    assert_eq!(m.cjs, 0.0);
    assert_eq!(m.tf, 0.0);
    assert_eq!(m.tr, 0.0);
    assert_eq!(m.vje, 0.75);
    assert_eq!(m.mje, 0.33);
    assert_eq!(m.vjc, 0.75);
    assert_eq!(m.mjc, 0.33);
    assert_eq!(m.xcjc, 1.0);
    assert_eq!(m.vjs, 0.75);
    assert_eq!(m.mjs, 0.0);
    assert_eq!(m.xtb, 0.0);
    assert_eq!(m.eg, 1.11);
    assert_eq!(m.xti, 3.0);
    assert_eq!(m.fc, 0.0);
    assert_eq!(m.iss, None);
    assert_eq!(m.ns, 1.0);
    assert_eq!(m.nkf, None);
    assert_eq!(m.def_area, None);
    assert_eq!(m.def_areab, None);
    assert_eq!(m.def_areac, None);
    assert!(!m.def_off);
    assert_eq!(m.def_ic, None);
    assert_eq!(m.def_icvbe, None);
    assert_eq!(m.def_icvce, None);
}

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
fn s2_bjt_aliases() {
    let circuit = parsed(
        ".model BM npn va 100 ik 1e-3 c2 1e-9 vb 50 c4 2e-9 pe 0.8 me 0.5 \
         pc 0.7 mc 0.4 csub 1p ps 0.7 ms 0.1 nk 0.5 iss 1e-15 ns 2",
    );
    let m = bjt_model_of(&circuit, "BM");
    assert_eq!(m.vaf, Some(100.0));
    assert_eq!(m.ikf, Some(1e-3));
    assert_eq!(m.ise, Some(1e-9));
    assert_eq!(m.var, Some(50.0));
    assert_eq!(m.isc, Some(2e-9));
    assert_eq!(m.vje, 0.8);
    assert_eq!(m.mje, 0.5);
    assert_eq!(m.vjc, 0.7);
    assert_eq!(m.mjc, 0.4);
    assert_eq!(m.cjs, 1e-12);
    assert_eq!(m.vjs, 0.7);
    assert_eq!(m.mjs, 0.1);
    assert_eq!(m.nkf, Some(0.5));
    assert_eq!(m.iss, Some(1e-15));
    assert_eq!(m.ns, 2.0);
}

#[test]
fn s2_tnom_celsius_to_kelvin() {
    // `tref`/`tnom` are parsed in °C (+273.15); diode default is 300.15 K.
    assert_eq!(
        diode_model_of(&parsed(".model DM d tref 25"), "DM").tnom,
        298.15
    );
    assert_eq!(
        diode_model_of(&parsed(".model DM d tnom=25"), "DM").tnom,
        298.15
    );
    // BJT: same; the default is `.options tnom` as stored (already K).
    assert_eq!(
        bjt_model_of(&parsed(".model BM npn tref 25"), "BM").tnom,
        298.15
    );
    assert_eq!(
        bjt_model_of(&parsed(".options tnom=298\n.model BM npn"), "BM").tnom,
        298.0
    );
    assert_eq!(bjt_model_of(&parsed(".model BM npn"), "BM").tnom, 300.15);
}

#[test]
fn s2_level_dispatch() {
    // Diode: level ≠ 1 is an error (0.4 truncates to 0).
    expect_parse_err(
        ".model DM d level=2",
        "diode model level 2 not supported in stage S2",
        Some(1),
    );
    expect_parse_err(
        ".model DM d level 0.4",
        "diode model level 0 not supported in stage S2",
        Some(1),
    );
    assert!(matches!(
        parsed(".model DM d level=1").models[0].def,
        ModelDef::Diode(_)
    ));
    // BJT: 0/1/2 and out-of-range (→1) are OK; 4/9 are VBIC; the rest errors.
    expect_parse_err(
        ".model BM npn level=4",
        "model level 4 (VBIC) not supported in stage S2",
        Some(1),
    );
    expect_parse_err(
        ".model BM npn level 9",
        "model level 9 (VBIC) not supported in stage S2",
        Some(1),
    );
    expect_parse_err(
        ".model BM npn level=5",
        "model level 5 not supported in stage S2",
        Some(1),
    );
    for lv in [
        "level=0",
        "level=1",
        "level=2",
        "level=0.4",
        "level=100",
        "level=-3",
    ] {
        assert!(
            matches!(
                parsed(&format!(".model BM npn {lv}")).models[0].def,
                ModelDef::Bjt(_)
            ),
            "{lv}"
        );
    }
    // Switch: `level`/`m` are parsed and discarded. BJT `m` is discarded.
    assert!(matches!(
        parsed(".model SM sw level=7 m=3").models[0].def,
        ModelDef::Switch(_)
    ));
    assert!(matches!(
        parsed(".model BM npn m=5").models[0].def,
        ModelDef::Bjt(_)
    ));
    // Diode `m` is the grading coefficient.
    assert_eq!(diode_model_of(&parsed(".model DM d m=0.3"), "DM").mj, 0.3);
}

#[test]
fn s2_model_param_rules_3_4_5() {
    // Rule 4: the full token as written is quoted.
    expect_parse_err(
        ".model DM d jsw=1",
        "parameter 'jsw=1' not supported in stage S2",
        Some(1),
    );
    expect_parse_err(
        ".model DM d temp=300",
        "parameter 'temp=300' not supported in stage S2",
        Some(1),
    );
    expect_parse_err(
        ".model BM npn quasimod=1",
        "parameter 'quasimod=1' not supported in stage S2",
        Some(1),
    );
    expect_parse_err(
        ".model SM sw gon=1e-3",
        "parameter 'gon=1e-3' not supported in stage S2",
        Some(1),
    );
    // Rule 5: not in any C table.
    expect_parse_err(
        ".model DM d foo=1",
        "unrecognized parameter 'foo=1'",
        Some(1),
    );
    expect_parse_err(".model BM npn zz 2", "unrecognized parameter 'zz'", Some(1));
    // Rule 3: instance defaults, first occurrence wins.
    let cd = parsed(".model DM d ic=1e-10 ic=2e-10 off");
    let dm = diode_model_of(&cd, "DM");
    assert_eq!(dm.def_ic, Some(1e-10));
    assert!(dm.def_off);
    let cb = parsed(".model BM npn area=2 areab=3 areac=4 off ic=1e-9 icvbe=0.6 icvce=0.7");
    let bm = bjt_model_of(&cb, "BM");
    assert_eq!(bm.def_area, Some(2.0));
    assert_eq!(bm.def_areab, Some(3.0));
    assert_eq!(bm.def_areac, Some(4.0));
    assert!(bm.def_off);
    assert_eq!(bm.def_ic, Some(1e-9));
    assert_eq!(bm.def_icvbe, Some(0.6));
    assert_eq!(bm.def_icvce, Some(0.7));
    assert_eq!(
        switch_model_of(&parsed(".model SM sw on off"), "SM").def_state,
        Some(true)
    );
}

#[test]
fn s2_type_flags_and_subs() {
    // The last `npn`/`pnp` token wins; `subs` follows the final type.
    let ca = parsed(".model BM npn pnp");
    let a = bjt_model_of(&ca, "BM");
    assert_eq!((a.type_, a.subs), (-1, -1));
    let cb = parsed(".model BM pnp npn");
    let b = bjt_model_of(&cb, "BM");
    assert_eq!((b.type_, b.subs), (1, 1));
    // `subs`: only exact ±1 are used, else the type default.
    assert_eq!(bjt_model_of(&parsed(".model BM npn subs=1"), "BM").subs, 1);
    assert_eq!(
        bjt_model_of(&parsed(".model BM pnp subs=-1"), "BM").subs,
        -1
    );
    assert_eq!(bjt_model_of(&parsed(".model BM npn subs=0"), "BM").subs, 1);
    assert_eq!(bjt_model_of(&parsed(".model BM pnp subs=2"), "BM").subs, -1);
    assert_eq!(
        bjt_model_of(&parsed(".model BM pnp subs=1.4"), "BM").subs,
        1
    );
}

#[test]
fn s2_flag_values_and_warnings() {
    // A flag with an attached value: parsed (validated) and discarded.
    assert!(diode_model_of(&parsed(".model DM d off=1"), "DM").def_off);
    assert!(bjt_model_of(&parsed(".model BM npn off=0"), "BM").def_off);
    expect_parse_err(".model DM d off=abc", "invalid value 'abc'", Some(1));
    // BJT `is <= 0` → warning + reset to the default.
    let circuit = parsed(".model BM npn is=0");
    let m = bjt_model_of(&circuit, "BM");
    assert_eq!(m.is, 1e-16);
    assert_eq!(
        circuit.warnings,
        vec!["non-positive saturation current, using default 1e-16".to_string()]
    );
    // `nkf` > 1 is clamped; `iss=0` still counts as given.
    assert_eq!(
        bjt_model_of(&parsed(".model BM npn nkf=2"), "BM").nkf,
        Some(1.0)
    );
    assert_eq!(
        bjt_model_of(&parsed(".model BM npn nk=0.8"), "BM").nkf,
        Some(0.8)
    );
    assert_eq!(
        bjt_model_of(&parsed(".model BM npn iss=0"), "BM").iss,
        Some(0.0)
    );
}

#[test]
fn s2_bjt_tlev_must_be_zero() {
    // Rounded 0 is accepted (0.4 → 0).
    assert!(matches!(
        parsed(".model BM npn tlev=0 tlevc 0.4").models[0].def,
        ModelDef::Bjt(_)
    ));
    expect_parse_err(
        ".model BM npn tlev=0.6",
        "parameter 'tlev=0.6' must be 0 in stage S2",
        Some(1),
    );
    expect_parse_err(
        ".model BM npn tlevc 1",
        "parameter 'tlevc' must be 0 in stage S2",
        Some(1),
    );
}

#[test]
fn s2_model_line_errors() {
    expect_parse_err(".model A-B d", "invalid model name 'A-B'", Some(1));
    expect_parse_err(
        ".model DM d\n.model DM d",
        "duplicate model name 'DM'",
        Some(2),
    );
    expect_parse_err(".model", "not a valid model line: '.model'", Some(1));
    expect_parse_err(".model A", "not a valid model line: 'A'", Some(1));
    expect_parse_err(
        ".model DM d is",
        "not a valid model line: 'DM d is'",
        Some(1),
    );
    expect_parse_err(".model X x", "unknown model type 'x'", Some(1));
    expect_parse_err(".model X d=1", "unknown model type 'd=1'", Some(1));
    // The type token matches case-insensitively (R7): `D` parses (see
    // `s2_model_case_and_parens`); unknown types are quoted as written.
    expect_parse_err(".model X DIO", "unknown model type 'DIO'", Some(1));
    // R8: `njf`/`pjf` are now valid JFET model types (case-insensitive),
    // so `.model X njf` parses instead of erroring.
    assert!(matches!(
        parsed(".model X njf").models[0].def,
        ModelDef::Jfet(_)
    ));
    assert!(matches!(
        parsed(".model X Pjf").models[0].def,
        ModelDef::Jfet(_)
    ));
}

#[test]
fn s2_model_case_and_parens() {
    // R7: `.model` lines accept the LTspice writing style — case-insensitive
    // type tokens and parameter names, `(`/`)` as token separators.
    // Upper-case type, lower-case params (space form).
    assert_eq!(
        diode_model_of(&parsed(".model DM D is=1e-14"), "DM").is,
        1e-14
    );
    // LTspice paren form, upper-case everything.
    assert_eq!(diode_model_of(&parsed(".model DM D(IS=1N)"), "DM").is, 1e-9);
    // Mixed: paren form, upper-case type, mixed-case param names.
    assert_eq!(
        diode_model_of(&parsed(".model DM D(Is=1E-14 N=2)"), "DM").is,
        1e-14
    );
    assert_eq!(
        diode_model_of(&parsed(".model DM D(Is=1E-14 N=2)"), "DM").n,
        2.0
    );
    // Upper-case `name value` form.
    assert_eq!(diode_model_of(&parsed(".model DM D IS 1N"), "DM").is, 1e-9);
    // `+`-continuation-joined paren form (split runs after the join).
    assert_eq!(
        diode_model_of(&parsed(".model DM d\n+ (is=1e-14)"), "DM").is,
        1e-14
    );
    // Values keep their case: SI units are case-sensitive.
    assert_eq!(diode_model_of(&parsed(".model DM D RS=1M"), "DM").rs, 1e6);
    assert_eq!(diode_model_of(&parsed(".model DM D RS=1m"), "DM").rs, 1e-3);
    // The model name token is never split (name validation preserved).
    expect_parse_err(".model X(d d", "invalid model name 'X(d'", Some(1));
    // BJT: upper-case type token, pnp detection.
    let circuit = parsed(".model BM PNP bf=50");
    assert_eq!(bjt_model_of(&circuit, "BM").type_, -1);
    assert_eq!(bjt_model_of(&circuit, "BM").bf, 50.0);
    // Switch: upper-case type and param name.
    assert_eq!(switch_model_of(&parsed(".model SM SW VT=1"), "SM").vt, 1.0);
    // Parens elsewhere are untouched: `.param` expressions keep their
    // tokenization, and `VALUE={expr}` sources (E/G only, R3) may contain
    // parens inside the braces.
    let r = simulate(".op\n.param x=(1+2)*3\nV1 1 0 {x}\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 9.0));
    let r = simulate(".op\nE1 1 0 VALUE={(1+2)*3}\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 9.0));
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
fn s2_bjt_instance() {
    // Substrate absent → Ground; fewer than 4 tokens is invalid.
    assert_eq!(
        bjt_of(&parsed(".model BM npn\nQ1 2 3 0 BM"), "Q1").node_subst,
        NodeRef::Ground
    );
    expect_parse_err("Q1 b c e", "not a valid device line: 'Q1 b c e'", Some(1));
    // Substrate node present.
    assert_eq!(
        bjt_of(&parsed(".model BM npn\nQ1 2 3 0 s BM"), "Q1").node_subst,
        NodeRef::Named("s".into())
    );
    // Area resolution: model default, explicit, leading value.
    let c1 = parsed(".model BM npn area=2\nQ1 2 3 0 BM");
    let q1 = bjt_of(&c1, "Q1");
    assert_eq!((q1.area, q1.areab, q1.areac), (2.0, 2.0, 2.0));
    let c2 = parsed(".model BM npn\nQ1 2 3 0 BM area=3 areab=4");
    let q2 = bjt_of(&c2, "Q1");
    assert_eq!((q2.area, q2.areab, q2.areac), (3.0, 4.0, 3.0));
    let c3 = parsed(".model BM npn\nQ1 2 3 0 BM 5");
    let q3 = bjt_of(&c3, "Q1");
    assert_eq!((q3.area, q3.areab, q3.areac), (5.0, 5.0, 5.0));
    // Model-line `off` default.
    assert!(bjt_of(&parsed(".model BM npn off\nQ1 2 3 0 BM"), "Q1").off);
    // Ambiguity: a declared BJT model in the 4th slot is always the model.
    let c4 = parsed(".model 4 npn\nQ1 4 3 0 4");
    let q4 = bjt_of(&c4, "Q1");
    assert_eq!(q4.model, "4");
    assert_eq!(q4.node_subst, NodeRef::Ground);
    // 5th slot: wrong type or undeclared → `unknown model`.
    expect_parse_err(".model DM d\nQ1 2 3 0 s DM", "unknown model 'DM'", Some(2));
    expect_parse_err("Q1 2 3 0 s NOPE", "unknown model 'NOPE'", Some(1));
    // A declared wrong-type model in the 4th slot is the substrate; without
    // a 5th token the line is invalid.
    expect_parse_err(
        ".model DM d\nQ1 2 3 0 DM",
        "not a valid device line: 'Q1 2 3 0 DM'",
        Some(2),
    );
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
fn s2_two_pass_ordering() {
    // Models may appear after the device lines that use them.
    let circuit = parsed("D1 1 0 DM\n.model DM d is=2e-14");
    assert_eq!(diode_of(&circuit, "D1").model, "DM");
    assert_eq!(circuit.models.len(), 1);
    // Pass 1 line order: an `.options` error precedes a device error.
    expect_parse_err(
        ".options bogus=1\nD1 1 0 NOPE",
        "unknown .options key 'bogus'",
        Some(1),
    );
    // Pass 2a (models) precedes pass 2b (devices).
    expect_parse_err(
        ".model DM d foo=1\nD1 1 0 NOPE",
        "unrecognized parameter 'foo=1'",
        Some(1),
    );
    // An undeclared model token on a D line is C's (3rd) thermal node.
    expect_parse_err(
        ".model DM d\nD1 1 0 NOPE",
        "diode thermal (3rd) node not supported in stage S2",
        Some(2),
    );
    // A declared model of the wrong type.
    expect_parse_err(".model SM sw\nD1 1 0 SM", "unknown model 'SM'", Some(2));
    // Too few tokens.
    expect_parse_err("D1 1 0", "not a valid device line: 'D1 1 0'", Some(1));
}

#[test]
fn s2_error_precedence() {
    // The `.op` check fires before the solve (parses fine).
    expect_err(
        "V1 1 0 5\nD1 1 0 DM\n.model DM d",
        "no analysis specified — stage S1 supports only '.op'",
        None,
    );
    // Parse errors still win over the checks.
    expect_err(
        ".op\nD1 1 0 NOPE",
        "diode thermal (3rd) node not supported in stage S2",
        Some(2),
    );
}

// ── S2.2: diode solver tests (docs "S2 — required test cases", 1, 3, 5) ─

// ── T1a: controlled sources H/E/G/F and .param (docs "T1a — required
// test cases") ────────────────────────────────────────────────────────────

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
fn s2_model_case_paren() {
    // Required case 6 (`model_case_paren`, netlist-subset.md "S2 — required
    // test cases"): the LTspice writing style (upper-case type/param names,
    // paren form, upper-case value suffix) must give the same operating
    // point as `s2_diode_clamp`.
    let r = simulate(".op\nV1 1 0 5\nR1 1 2 1k\nD1 2 0 DM\n.model DM D(IS=1E-14 N=1)").unwrap();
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

// ── S2.3: BJT solver tests (docs "S2 — required test cases", test 2) ──

#[test]
fn s2_bjt_bias() {
    // Hand-computed: iB ≈ (10 − vbe)/1M, vbe ≈ 0.772, ic ≈ β·ib ≈ 9.1e-4,
    // v(3) = 10 − ic·1k ≈ 9.08.
    let r = simulate(
        ".op\nVcc 1 0 10\nRb 1 2 1M\nRc 1 3 1k\nQ1 2 3 0 QM\n.model QM npn is=1e-16 bf=100 ne=1",
    )
    .unwrap();
    let v2 = waveform_value(&r, "v(2)");
    assert!((v2 - 0.772).abs() <= 0.01, "v(2)={v2}");
    let iq = waveform_value(&r, "i(Q1)");
    assert!((iq - 9.1e-4).abs() <= 1e-4, "i(Q1)={iq}");
    let v3 = waveform_value(&r, "v(3)");
    assert!((v3 - 9.08).abs() <= 0.05, "v(3)={v3}");
    // Waveform order: nodes first appearance, then device currents.
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["v(1)", "v(0)", "v(2)", "v(3)", "i(Vcc)", "i(Rb)", "i(Rc)", "i(Q1)"]
    );
    // KCL at node 3 closes to the convergence tolerance: i(Rc) flows into
    // node 3, i(Q1) (collector) flows out.
    let i_rc = waveform_value(&r, "i(Rc)");
    assert!((i_rc - iq).abs() <= 2e-3, "i(Rc)={i_rc} i(Q1)={iq}");
}

// ── S2.4: switch solver test (docs "S2 — required test cases", test 4) ──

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

// ── T1b: subcircuits (the 30 rows of "T1b — required test cases") ─────────
// All values are hand-derived (no C toolchain on this host).

/// Join netlist lines — keeps the multi-line T1b netlists readable.
fn nl(lines: &[&str]) -> String {
    lines.join("\n")
}

#[test]
fn t1b_basic_subckt() {
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt r a b",
        "R1 a b 1k",
        ".ends",
        "x1 1 0 r",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 5e-3));
    // Flattened: both ports map to 1/0, so no `x1.…` node survives.
    // R17: the pin currents are appended after the device currents.
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["v(1)", "v(0)", "i(V1)", "i(R.x1.R1)", "i(x1:1)", "i(x1:2)"]
    );
}

#[test]
fn t1b_subckt_internal_node() {
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt d a b",
        "R1 a m 1k",
        "R2 m b 1k",
        ".ends",
        "x1 1 0 d",
    ]))
    .unwrap();
    // Internal node `m` lives in the `x1` body → renamed `x1.m`, mid-divider.
    assert!(close(waveform_value(&r, "v(x1.m)"), 2.5));
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 2.5e-3));
    assert!(close(waveform_value(&r, "i(R.x1.R2)"), 2.5e-3));
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "v(1)",
            "v(0)",
            "v(x1.m)",
            "i(V1)",
            "i(R.x1.R1)",
            "i(R.x1.R2)",
            "i(x1:1)",
            "i(x1:2)"
        ]
    );
}

#[test]
fn t1b_two_instances() {
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        "V2 2 0 10",
        ".subckt d a b",
        "R1 a m 1k",
        "R2 m b 1k",
        ".ends",
        "x1 1 0 d",
        "x2 2 0 d",
    ]))
    .unwrap();
    // The two instances are independent: distinct renamed nodes/devices.
    assert!(close(waveform_value(&r, "v(x1.m)"), 2.5));
    assert!(close(waveform_value(&r, "v(x2.m)"), 5.0));
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 2.5e-3));
    assert!(close(waveform_value(&r, "i(R.x2.R1)"), 5e-3));
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "v(1)",
            "v(0)",
            "v(2)",
            "v(x1.m)",
            "v(x2.m)",
            "i(V1)",
            "i(V2)",
            "i(R.x1.R1)",
            "i(R.x1.R2)",
            "i(R.x2.R1)",
            "i(R.x2.R2)",
            "i(x1:1)",
            "i(x1:2)",
            "i(x2:1)",
            "i(x2:2)"
        ]
    );
}

#[test]
fn t1b_nested_subckt() {
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt in a b",
        "R1 a b 1k",
        ".ends",
        ".subckt out a b",
        "x1 a m in",
        "R2 m b 1k",
        ".ends",
        "x9 1 0 out",
    ]))
    .unwrap();
    // Node `m` lives in the `out` body → chain `x9`; the inner device gets
    // the full chain `x9.x1`. 5 V across R1 + R2 = 2 kΩ → 2.5 mA, midpoint
    // at `x9.m`.
    assert!(close(waveform_value(&r, "v(x9.m)"), 2.5));
    assert!(close(waveform_value(&r, "i(R.x9.x1.R1)"), 2.5e-3));
    assert!(close(waveform_value(&r, "i(R.x9.R2)"), 2.5e-3));
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    // R17: parents before children — `x9`, then the inner `x9.x1`.
    assert_eq!(
        names,
        vec![
            "v(1)",
            "v(0)",
            "v(x9.m)",
            "i(V1)",
            "i(R.x9.x1.R1)",
            "i(R.x9.R2)",
            "i(x9:1)",
            "i(x9:2)",
            "i(x9.x1:1)",
            "i(x9.x1:2)"
        ]
    );
}

#[test]
fn t1b_ground_not_renamed() {
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt r a",
        "R1 a 0 1k",
        ".ends",
        "x1 1 r",
    ]))
    .unwrap();
    // Ground is checked before the port table: `0` stays `0` (no `x1.0`).
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 5e-3));
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["v(1)", "v(0)", "i(V1)", "i(R.x1.R1)", "i(x1:1)"]
    );
}

#[test]
fn t1b_model_rename() {
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt s a b",
        ".model md d is=1e-14 n=1",
        "D1 a m md",
        "R1 m b 1k",
        ".ends",
        "x1 1 0 s",
    ]))
    .unwrap();
    // The body `.model` becomes `x1:md` and D1's reference follows; the
    // series diode clamps with the same bands as the S2 5 V clamp case.
    let drop = waveform_value(&r, "v(1)") - waveform_value(&r, "v(x1.m)");
    assert!((drop - 0.6928).abs() <= 0.005, "drop={drop}");
    let vm = waveform_value(&r, "v(x1.m)");
    assert!((vm - 4.3072).abs() <= 0.005, "v(x1.m)={vm}");
    let id = waveform_value(&r, "i(D.x1.D1)");
    assert!((id - 4.307e-3).abs() <= 5e-5, "i(D.x1.D1)={id}");
    let ir = waveform_value(&r, "i(R.x1.R1)");
    assert!((ir - id).abs() <= 1e-6, "i(R.x1.R1)={ir} i(D.x1.D1)={id}");
    // Waveform order: the body splices in at the `X` line, after `V1`.
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "v(1)",
            "v(0)",
            "v(x1.m)",
            "i(V1)",
            "i(D.x1.D1)",
            "i(R.x1.R1)",
            "i(x1:1)",
            "i(x1:2)"
        ]
    );
}

#[test]
fn t1b_model_rename_distinct() {
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        "V2 2 0 10",
        ".subckt s a b",
        ".model md d is=1e-14 n=1",
        "D1 a m md",
        "R1 m b 1k",
        ".ends",
        "x1 1 0 s",
        "x2 2 0 s",
    ]))
    .unwrap();
    // Two distinct models `x1:md` / `x2:md`; both diodes conduct
    // independently (drops differ by vt·ln(i2/i1) ≈ 20 mV).
    let d1 = waveform_value(&r, "v(1)") - waveform_value(&r, "v(x1.m)");
    let d2 = waveform_value(&r, "v(2)") - waveform_value(&r, "v(x2.m)");
    assert!((d1 - 0.6928).abs() <= 0.005, "drop1={d1}");
    assert!((d2 - 0.7127).abs() <= 0.005, "drop2={d2}");
    let vm1 = waveform_value(&r, "v(x1.m)");
    let vm2 = waveform_value(&r, "v(x2.m)");
    assert!((vm1 - 4.3072).abs() <= 0.005, "v(x1.m)={vm1}");
    assert!((vm2 - 9.2873).abs() <= 0.005, "v(x2.m)={vm2}");
    let id1 = waveform_value(&r, "i(D.x1.D1)");
    let id2 = waveform_value(&r, "i(D.x2.D1)");
    assert!((id1 - 4.307e-3).abs() <= 5e-5, "i(D.x1.D1)={id1}");
    assert!((id2 - 9.287e-3).abs() <= 1e-4, "i(D.x2.D1)={id2}");
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "v(1)",
            "v(0)",
            "v(2)",
            "v(x1.m)",
            "v(x2.m)",
            "i(V1)",
            "i(V2)",
            "i(D.x1.D1)",
            "i(R.x1.R1)",
            "i(D.x2.D1)",
            "i(R.x2.R1)",
            "i(x1:1)",
            "i(x1:2)",
            "i(x2:1)",
            "i(x2:2)"
        ]
    );
}

#[test]
fn t1b_param_override() {
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt r a b params: R=1k",
        "R1 a b R",
        ".ends",
        "x1 1 0 r",
        "x2 1 0 r R=2k",
    ]))
    .unwrap();
    // Instance value beats the subckt default; x1 keeps the default.
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 5e-3));
    assert!(close(waveform_value(&r, "i(R.x2.R1)"), 2.5e-3));
}

#[test]
fn t1b_param_default_beats_global() {
    let r = simulate(&nl(&[
        ".op",
        ".param R=100",
        "V1 1 0 5",
        ".subckt r a b params: R=1k",
        "R1 a b R",
        ".ends",
        "x1 1 0 r",
    ]))
    .unwrap();
    // The subckt default (1k) wins over the global `.param R=100`.
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 5e-3));
}

#[test]
fn t1b_param_instance_beats_global() {
    let r = simulate(&nl(&[
        ".op",
        ".param R=100",
        "V1 1 0 5",
        ".subckt r a b params: R",
        "R1 a b R",
        ".ends",
        "x1 1 0 r R=1k",
    ]))
    .unwrap();
    // The instance value beats the global `.param R=100`.
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 5e-3));
}

#[test]
fn t1b_param_global_fallback() {
    let r = simulate(&nl(&[
        ".op",
        ".param R=100",
        "V1 1 0 10",
        ".subckt r a b params: R",
        "R1 a b R",
        ".ends",
        "x1 1 0 r",
    ]))
    .unwrap();
    // No instance value and no default → the global `.param R=100` applies.
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 1e-1));
}

#[test]
fn t1b_body_param_local() {
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt r a b",
        ".param K=2k",
        "R1 a b K",
        ".ends",
        "x1 1 0 r",
    ]))
    .unwrap();
    // A body `.param` is applied in the instance scope (K = 2 kΩ).
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 2.5e-3));
}

#[test]
fn t1b_body_param_no_leak() {
    // Divergence from C: C hoists body `.param` lines globally
    // (`inp_reorder_params`); rgspice keeps them subcircuit-local, so the
    // top-level `K` below is undefined.
    expect_err(
        &nl(&[
            ".op",
            "V1 1 0 5",
            ".subckt r a b",
            ".param K=2k",
            "R1 a b K",
            ".ends",
            "x1 1 0 r",
            "R9 1 0 K",
        ]),
        "invalid value 'K'",
        Some(8),
    );
}

#[test]
fn t1b_inline_pair_form() {
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt r a b R=1k",
        "R1 a b R",
        ".ends",
        "x1 1 0 r R=2k",
    ]))
    .unwrap();
    // Inline `pname=value` formal + instance override.
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 2.5e-3));
}

#[test]
fn t1b_no_value_error() {
    expect_err(
        &nl(&[
            ".op",
            "V1 1 0 5",
            ".subckt r a b params: R",
            "R1 a b R",
            ".ends",
            "x1 1 0 r",
        ]),
        "subcircuit 'r' parameter 'R' has no value (instance 'x1')",
        Some(6),
    );
}

#[test]
fn t1b_unmatched_param_inert() {
    // Row 16 (R5): `Q` is not a formal → injected into the instance scope;
    // the body never references it, so nothing changes.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt r a b params: R=1k",
        "R1 a b R",
        ".ends",
        "x1 1 0 r Q=2k",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 5e-3));
}

#[test]
fn t1b_misplaced_ends() {
    expect_err(
        &nl(&[".op", "V1 1 0 5", "R1 1 0 1k", ".ends"]),
        "misplaced .ends line",
        Some(4),
    );
}

#[test]
fn t1b_missing_ends() {
    expect_err(
        &nl(&[".op", "V1 1 0 5", ".subckt r a b", "R1 a b 1k"]),
        "no .ends line for subcircuit 'r'",
        Some(3),
    );
}

#[test]
fn t1b_duplicate_name() {
    expect_err(
        &nl(&[
            ".op",
            ".subckt r a b",
            "R1 a b 1k",
            ".ends",
            ".subckt r a b",
            "R1 a b 2k",
            ".ends",
        ]),
        "duplicate subcircuit name 'r'",
        Some(5),
    );
}

#[test]
fn t1b_unknown_subckt() {
    expect_err(
        &nl(&[".op", "V1 1 0 5", "x1 1 0 nosuch"]),
        "unknown subcircuit 'nosuch'",
        Some(3),
    );
}

// R1: the subcircuit-existence check precedes the pair validation, so an
// instance of an undefined subcircuit that also carries parameters reports
// the root cause, not the parameter error.
#[test]
fn t1b_unknown_subckt_before_param_error() {
    expect_err(
        &nl(&[".op", "V1 1 0 5", "x1 1 0 nosuch params: R=250k"]),
        "unknown subcircuit 'nosuch'",
        Some(3),
    );
    // A bare (non-`params:`) pair token takes the same path.
    expect_err(
        &nl(&[".op", "V1 1 0 5", "XOVERDRIVE 7 11 11 nosub MU=100"]),
        "unknown subcircuit 'nosub'",
        Some(3),
    );
}

#[test]
fn t1b_too_few_ports() {
    expect_err(
        &nl(&[
            ".op",
            "V1 1 0 5",
            ".subckt r a b",
            "R1 a b 1k",
            ".ends",
            "x1 1 r",
        ]),
        "too few actual ports for subcircuit 'r' (instance 'x1')",
        Some(6),
    );
}

#[test]
fn t1b_too_many_ports() {
    expect_err(
        &nl(&[
            ".op",
            "V1 1 0 5",
            ".subckt r a b",
            "R1 a b 1k",
            ".ends",
            "x1 1 0 2 r",
        ]),
        "too many actual ports for subcircuit 'r' (instance 'x1')",
        Some(6),
    );
}

#[test]
fn t1b_infinite_recursion() {
    // rgspice detects the cycle directly at the inner `x1` line (C would
    // burn its MAXNEST passes and report `unknown subckt` — divergence).
    expect_err(
        &nl(&[
            ".op",
            "V1 1 0 5",
            ".subckt r a b",
            "R1 a b 1k",
            "x1 a b r",
            ".ends",
            "x9 1 0 r",
        ]),
        "infinite subcircuit recursion: 'r' (instance 'x1')",
        Some(5),
    );
}

#[test]
fn t1b_digit_start_param_name() {
    // R2: formal parameter names follow the C rules — any non-empty
    // whitespace-free token (`1R` is acceptable; C has no character-class
    // validation, `inpcom.c:3762`). A bare `1R` in the body would parse as
    // a number (the bare-name substitution trigger requires a letter start),
    // so the body uses the literal `1k`; the override `1R=2k` must bind by
    // name without error.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt r a b 1R=1k",
        "R1 a b 1k",
        ".ends",
        "x1 1 0 r 1R=2k",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 5e-3));
}

#[test]
fn t1b_maxtubes_style_names() {
    // R2: MaxTubes.lib-style subcircuit names (digit start, hyphen,
    // underscore) are valid C-faithful names.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt 6N2P-EV a b",
        "R1 a b 1k",
        ".ends",
        ".subckt 12L8GT_180V a b",
        "R2 a b 2k",
        ".ends",
        "x1 1 0 6N2P-EV",
        "x2 1 0 12L8GT_180V",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 5e-3));
    assert!(close(waveform_value(&r, "i(R.x2.R2)"), 2.5e-3));
}

#[test]
fn t1b_injected_param_in_body() {
    // Row 28 (R5): MaxTubes pattern — the subcircuit declares no formals,
    // the X line carries `MU=2k`; the unmatched pair is injected into the
    // instance scope and the body references it by bare name. 5 V / 2 kΩ.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt tri a b",
        "R1 a b MU",
        ".ends",
        "x1 1 0 tri MU=2k",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 2.5e-3));
}

#[test]
fn t1b_injected_param_beats_global() {
    // Row 29 (R5): injection beats a global `.param` of the same name and
    // is instance-local — x1 injects MU=2k (5/2k = 2.5 mA), x2 has no
    // injection and falls back to the global MU=100 (10/100 = 100 mA).
    let r = simulate(&nl(&[
        ".op",
        ".param MU=100",
        "V1 1 0 5",
        "V2 2 0 10",
        ".subckt tri a b",
        "R1 a b MU",
        ".ends",
        "x1 1 0 tri MU=2k",
        "x2 2 0 tri",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 2.5e-3));
    assert!(close(waveform_value(&r, "i(R.x2.R1)"), 1e-1));
}

#[test]
fn t1b_injected_valueless_no_value() {
    // Row 30 (R5): a valueless unmatched token after `params:` is injected
    // as a valueless scope parameter; a body reference without a global
    // value errors like a valueless formal, at the `X` line.
    expect_err(
        &nl(&[
            ".op",
            "V1 1 0 5",
            ".subckt tri a b",
            "R1 a b MU",
            ".ends",
            "x1 1 0 tri params: MU",
        ]),
        "subcircuit 'tri' parameter 'MU' has no value (instance 'x1')",
        Some(6),
    );
}

#[test]
fn t1b_x_prefix_rejected_elsewhere() {
    // A bare `x` (no name remainder) is not an instance token; it falls
    // through to the device classifier and is rejected there.
    expect_err(
        &nl(&[".op", "V1 1 0 5", "x 1 0 r"]),
        "unrecognized device 'x'",
        Some(3),
    );
}

// ── R4: includes (the 5 rows of "Includes — required test cases") ──────────
// Fixtures are written to the system temp dir; all netlists include `.op`.

/// Fresh fixture directory: `<temp>/rgspice_r4_tests/<name>` (removed and
/// recreated so stale files never leak between runs).
fn r4_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join("rgspice_r4_tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn t1b_include_splices_netlist() {
    // Row 1: the included file is spliced in and solves like the inline
    // deck (1 V over 1 kΩ: v(in) = 1, i(R1) = 1 mA).
    let dir = r4_dir("splice");
    let inc = dir.join("inc.inc");
    std::fs::write(&inc, "R1 in 0 1k\nV1 in 0 1\n").unwrap();
    let r = simulate(&format!(".op\n.include {}\n", inc.display())).unwrap();
    assert!(close(waveform_value(&r, "v(in)"), 1.0));
    assert!(close(waveform_value(&r, "i(R1)"), 1e-3));
}

#[test]
fn t1b_include_nested_relative_to_including_file() {
    // Row 2: the nested relative include resolves against the including
    // file's directory (`sub/`), not the cwd.
    let dir = r4_dir("nested");
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("inner.inc"), "R1 in 0 1k\n").unwrap();
    std::fs::write(sub.join("outer.inc"), ".include inner.inc\nV1 in 0 1\n").unwrap();
    let r = simulate(&format!(
        ".op\n.include {}\n",
        sub.join("outer.inc").display()
    ))
    .unwrap();
    assert!(close(waveform_value(&r, "v(in)"), 1.0));
    assert!(close(waveform_value(&r, "i(R1)"), 1e-3));
}

#[test]
fn t1b_include_missing_file_errors() {
    // Row 3: a missing include file errors at the include line, with the
    // path as written.
    expect_err(
        ".include does_not_exist_at_all_xyz.inc\n.op\n",
        "include file not found 'does_not_exist_at_all_xyz.inc'",
        Some(1),
    );
}

#[test]
fn t1b_include_quoted_path_and_lib_alias() {
    // Row 4: a double-quoted filename token and the `.lib` alias behave
    // like `.include` (forward-slash absolute path).
    let dir = r4_dir("quoted_lib");
    let lib = dir.join("devs.lib");
    std::fs::write(&lib, "R1 in 0 1k\nV1 in 0 1\n").unwrap();
    let quoted = lib.display().to_string().replace('\\', "/");
    let r = simulate(&format!(".op\n.lib \"{}\"\n", quoted)).unwrap();
    assert!(close(waveform_value(&r, "v(in)"), 1.0));
    assert!(close(waveform_value(&r, "i(R1)"), 1e-3));
}

#[test]
fn t1b_include_cycle_errors() {
    // Row 5: an include whose resolved path is already on the include stack
    // is an error. The nested `.include inc.inc` is line 2 of the combined
    // deck (the main include line stays as one placeholder line).
    let dir = r4_dir("cycle");
    let inc = dir.join("inc.inc");
    std::fs::write(&inc, ".include inc.inc\n").unwrap();
    expect_err(
        &format!(".include {}\n.op\n", inc.display()),
        &format!("circular include: '{}'", inc.display()),
        Some(2),
    );
}

// ── R3: `{param}` brace substitution (rows 1 + 6 of "R3 — required test
// cases", brace part) — docs "R3 — brace substitution". All values are
// hand-derived (no C toolchain on this host).

#[test]
fn t3_brace_subst_global() {
    // Row 1 (global scope): `{Rv}` in a resistor value and `{g}` in an E
    // source gain resolve from the global `.param` table; the bare-name
    // form (T1a) coexists in the same deck.
    let r = simulate(".param Rv=2k\n.param g=10\n.op\nV1 1 0 5\nR1 1 0 {Rv}\nR2 1 0 Rv\nE1 2 0 1 0 {g}\nR3 2 0 1k\n")
        .unwrap();
    assert!(close(waveform_value(&r, "i(R1)"), 2.5e-3)); // 5 V / 2k (brace form)
    assert!(close(waveform_value(&r, "i(R2)"), 2.5e-3)); // bare form still works
    assert!(close(waveform_value(&r, "v(2)"), 50.0)); // gain 10 * v(1) = 50 V
    assert!(close(waveform_value(&r, "i(R3)"), 50e-3));
}

#[test]
fn t3_brace_subckt_scope() {
    // Row 1 (subckt scope): `{Rv}` in the body resolves with the scope
    // order — the X-line override beats the global `.param`; without an
    // override the global value is the fallback.
    let r = simulate(&nl(&[
        ".op",
        ".param Rv=1k",
        "V1 1 0 5",
        ".subckt r a b",
        "R1 a b {Rv}",
        ".ends",
        "x1 1 0 r Rv=4k",
        "x2 1 0 r",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 1.25e-3)); // 5 V / 4k override
    assert!(close(waveform_value(&r, "i(R.x2.R1)"), 5e-3)); // 5 V / 1k global fallback
}

#[test]
fn t3_brace_formal_default() {
    // Row 1: a subckt-local formal default referenced through braces beats
    // a global `.param` of the same name.
    let r = simulate(&nl(&[
        ".op",
        ".param Rv=1k",
        "V1 1 0 5",
        ".subckt r a b params: Rv=2k",
        "R1 a b {Rv}",
        ".ends",
        "x1 1 0 r",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 2.5e-3)); // 5 V / 2k formal default
}

#[test]
fn t3_brace_digit_start_name() {
    // Row 1: braces are the only form that can reference a digit-start
    // name — the bare-name trigger requires a letter start.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt r a b params: 5k",
        "R1 a b {5k}",
        ".ends",
        "x1 1 0 r 5k=1k",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 5e-3)); // 5 V / 1k
}

#[test]
fn t3_brace_unknown_global_error() {
    // Row 6 (unknown parameter, global scope): the same error as a
    // bare-name reference — `invalid value '<tok>'` with the token as
    // written.
    expect_err(
        ".op\nV1 1 0 5\nR1 1 0 {Rv}\n",
        "invalid value '{Rv}'",
        Some(3),
    );
}

#[test]
fn t3_brace_valueless_formal_error() {
    // Row 6 (unknown parameter, subckt scope): a valueless formal
    // referenced through braces reports the has-no-value error at the
    // `X` line, quoting the bare name.
    expect_err(
        &nl(&[
            ".op",
            "V1 1 0 5",
            ".subckt r a b params: Rp",
            "R1 a b {Rp}",
            ".ends",
            "x1 1 0 r",
        ]),
        "subcircuit 'r' parameter 'Rp' has no value (instance 'x1')",
        Some(6),
    );
}

#[test]
fn t3_brace_unterminated_error() {
    // Row 6 (unterminated brace): `{name` without `}` is its own error,
    // before any lookup.
    expect_err(
        ".op\nV1 1 0 5\nR1 1 0 {Rv\n",
        "unterminated '{' in value '{Rv'",
        Some(3),
    );
}

#[test]
fn t3_brace_in_param_def_rejected() {
    // R6: braces are transparent in the expression fallback, so a `{B}` in
    // a `.param` definition resolves as the name `B` (docs "R6 —
    // divergences"): an undefined `B` gives the unknown-parameter error,
    // not `invalid value '{B}'`.
    expect_err(
        ".param A={B}\n.op\n",
        "unknown parameter 'B' in expression",
        Some(1),
    );
}

#[test]
fn t3_brace_options_value() {
    // A brace reference works at the `.options` value position (T1a
    // substitution applies there); the resolved value passes the option's
    // own numeric grammar.
    let r = simulate(".param t=27\n.options temp={t}\n.op\nV1 1 0 5\nR1 1 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "i(R1)"), 5e-3));
}

#[test]
fn t3_brace_options_unterminated_error() {
    // The unterminated-brace error applies at the `.options` value
    // position too.
    expect_err(
        ".param t=27\n.options temp={t\n.op\n",
        "unterminated '{' in value '{t'",
        Some(2),
    );
}

// ── R3: `VALUE={expr}` behavioral E/G sources (rows 2–7 of "R3 — required
// test cases") — docs "R3 — `VALUE={expr}` expression sources". All values
// are hand-derived (no C toolchain on this host).

#[test]
fn t3_expr_e_equiv_linear() {
    // Row 2: `VALUE={10*V(in)}` is numerically equivalent to the linear E
    // with gain 10. Hand-derived: v(in) = 5 pinned by V1; both outputs are
    // 50 V; each 1k load carries 50 mA out of its node, so the branch
    // current (positive n+→n− through the source) is −0.05 A for both E
    // sources and the resistor currents are +0.05 A.
    let r =
        simulate(".op\nV1 in 0 5\nE1 a 0 VALUE={10*V(in)}\nE2 b 0 in 0 10\nR1 a 0 1k\nR2 b 0 1k\n")
            .unwrap();
    assert!(close(waveform_value(&r, "v(a)"), 50.0));
    assert!(close(waveform_value(&r, "v(b)"), 50.0));
    assert!(close(waveform_value(&r, "i(E1)"), -0.05));
    assert!(close(waveform_value(&r, "i(E2)"), -0.05));
    assert!(close(waveform_value(&r, "i(R1)"), 0.05));
    assert!(close(waveform_value(&r, "i(R2)"), 0.05));
}

#[test]
fn t3_expr_maxtubes_g() {
    // Row 3 ("R3 — required test cases"): a behavioral G source with the
    // MaxTubes function set (`PWR` + `PWRS`) and `.param`-folded
    // exponents. Hand-derived: v(7) = 4 pinned by V1;
    // f = (PWR(4,1.5) + PWRS(4,1.5))/KG1 = (8+8)/1000 = 0.016 A flows
    // n+ → n− (node 8 → 0) through G1; the only path back is R1, so
    // 0.01·v(8) = −0.016 → v(8) = −1.6, i(R1) = −0.016. i(G1) is f
    // re-evaluated at the final solution. An inverted G RHS sign gives
    // v(8) = −3.2 instead (the Jacobian row hides nothing: J·v7 = 0.024
    // enters the row either way).
    let r = simulate(".param EX=1.5\n.param KG1=1000\n.op\nV1 7 0 4\nG1 8 0 VALUE={(PWR(V(7,0),EX)+PWRS(V(7,0),EX))/KG1}\nR1 8 0 100\n").unwrap();
    assert!(close(waveform_value(&r, "i(G1)"), 0.016));
    assert!(close(waveform_value(&r, "v(8)"), -1.6));
    assert!(close(waveform_value(&r, "i(R1)"), -0.016));
}

#[test]
fn t3_expr_triode_log() {
    // Row 4: the MaxTubes TRIODE equation form (`LOG(1+EXP(...))`) at a
    // hand-computed .op point. G1 0 out: f = 1e-3·ln(1+e²) flows ground →
    // out (n+ → n−); R1 out 0 1k carries the same current back, so
    // v(out) = 1k·f = ln(1+e²) ≈ 2.1269 V. v(g) is pinned to exactly 2 by
    // V1, so the expectation below is the same op sequence the evaluator
    // runs (LOG is the natural log, `pt_log`).
    let r =
        simulate(".op\nV1 g 0 2\nG1 0 out VALUE={1e-3*LOG(1+EXP(V(g)))}\nR1 out 0 1k\n").unwrap();
    let f = 1e-3 * (1.0 + 2.0f64.exp()).ln();
    assert!(close(waveform_value(&r, "v(out)"), 1000.0 * f));
    assert!(close(waveform_value(&r, "i(G1)"), f));
    assert!(close(waveform_value(&r, "i(R1)"), f));
}

#[test]
fn t3_expr_ternary_if() {
    // Row 5: branch selection by ternary, `IF`, and comparison operators
    // at the operating point; v(in) = 3 pinned by V1. The four E sources
    // are loadless (branch current 0, output held at the expression value).
    let r = simulate(
        ".op\nV1 in 0 3\nE1 x 0 VALUE={IF(V(in)>5,1e-3,-1e-3)}\nE2 y 0 VALUE={V(in)>2 ? 2e-3 : -2e-3}\nE3 z 0 VALUE={V(in)>=3}\nE4 w 0 VALUE={V(in)!=3}\n",
    )
    .unwrap();
    assert!(close(waveform_value(&r, "v(x)"), -1e-3)); // IF: 3 > 5 false → else branch
    assert!(close(waveform_value(&r, "v(y)"), 2e-3)); // ternary: 3 > 2 true → then branch
    assert!(close(waveform_value(&r, "v(z)"), 1.0)); // 3 >= 3 → 1
    assert!(close(waveform_value(&r, "v(w)"), 0.0)); // 3 != 3 → 0 (cmp0 exact-zero)
}

#[test]
fn t3_expr_errors() {
    // Row 6 (the R3 error table): each error at its source line (line 3
    // of the respective deck).
    // Unknown function: the parser accepts any `NAME(...)`; the error
    // surfaces at evaluation time, attributed to the source line.
    expect_err(
        ".op\nV1 1 0 5\nE1 2 0 VALUE={FOO(V(1))}\n",
        "unknown function 'FOO' in expression",
        Some(3),
    );
    // Unknown parameter: folded at parse time (scope-resolved).
    expect_err(
        ".op\nV1 1 0 5\nE1 2 0 VALUE={NOPE+1}\n",
        "unknown parameter 'NOPE' in expression",
        Some(3),
    );
    // Out-of-range result: LOG(-1) → +∞ → the call-site check.
    expect_err(
        ".op\nV1 1 0 5\nG1 2 0 VALUE={LOG(-1)}\n",
        "inf out of range for 'LOG'",
        Some(3),
    );
    // Malformed expression: wrapped as `invalid expression '<body>'`
    // with the post-brace-strip body.
    expect_err(
        ".op\nV1 1 0 5\nE1 2 0 VALUE={1+}\n",
        "invalid expression '1+'",
        Some(3),
    );
    // `VALUE` without `=`: not the R3 form (the `=` must follow the
    // keyword immediately) → the T1a arity errors.
    expect_err(
        ".op\nV1 1 0 5\nE1 2 0 VALUE {10}\n",
        "'E1': missing gain",
        Some(3),
    );
    expect_err(
        ".op\nV1 1 0 5\nE1 2 0 VALUE\n",
        "not a valid device line: 'E1 2 0 VALUE'",
        Some(3),
    );
    // Divergence (no error): an unterminated outer `{` is not stripped
    // (both braces are required), but the expression tokenizer treats
    // braces transparently, so the body parses and evaluates — v(2) =
    // 10·v(1) = 50.
    let r = simulate(".op\nV1 1 0 5\nE1 2 0 VALUE={10*V(1)\n").unwrap();
    assert!(close(waveform_value(&r, "v(2)"), 50.0));
}

#[test]
fn t3_expr_maxtubes_subckt() {
    // Row 7: the full MaxTubes-style path — a mini tube subcircuit with a
    // brace-valued resistor and E/G expression sources, instantiated with
    // parameters. The subckt declares no formals, so all three pairs are
    // injected into the instance scope (R5) and resolve in both the
    // `{RL}` value and the `VALUE={expr}` bodies. Two instances share the
    // subcircuit with different MU.
    //
    // Hand-derived (x1): v(g) = 0.5 pinned by V1; E1 holds
    // v(x1.e) = MU·V(g,k) = 40·0.5 = 20 V; R2 carries 20/10k = 2 mA;
    // G1: f1 = KG·PWR(20,1.5) = 1e-5·89.4427191 = 8.94427191e-4 A flows
    // p → 0 (n+ → n−); KCL at p: (v(p)−10)/10k + f1 = 0 →
    // v(p) = 10 − 10k·f1 = 1.05572809 V. Branch currents:
    // i(E.x1.E1) = −2 mA (the source sinks the R2 current at x1.e),
    // i(G.x1.G1) = f1 (re-evaluated at the final solution). x2 (MU=20):
    // v(x2.e) = 10 V, f2 = 1e-5·10^1.5 = 3.16227766e-4, v(p2) =
    // 10 − 10k·f2 = 6.83772234 V, i(R.x2.R2) = 1 mA.
    let r = simulate(
        ".op\n.subckt tube g p k\nR2 e 0 {RL}\nE1 e 0 VALUE={MU*V(g,k)}\nG1 p k VALUE={KG*PWR(V(e,0),1.5)}\n.ends\nV1 g 0 0.5\nV2 vc 0 10\nRp vc p 10k\nx1 g p 0 tube MU=40 KG=0.00001 RL=10000\nV3 g2 0 0.5\nRp2 vc p2 10k\nx2 g2 p2 0 tube MU=20 KG=0.00001 RL=10000\n",
    )
    .unwrap();
    assert!(close(waveform_value(&r, "v(x1.e)"), 20.0));
    assert!(close(waveform_value(&r, "i(R.x1.R2)"), 2e-3));
    assert!(close(waveform_value(&r, "i(E.x1.E1)"), -2e-3));
    assert!(close(waveform_value(&r, "i(G.x1.G1)"), 8.94427191e-4));
    assert!(close(waveform_value(&r, "v(p)"), 1.05572809));
    assert!(close(waveform_value(&r, "v(x2.e)"), 10.0));
    assert!(close(waveform_value(&r, "i(R.x2.R2)"), 1e-3));
    assert!(close(waveform_value(&r, "i(G.x2.G1)"), 3.16227766e-4));
    assert!(close(waveform_value(&r, "v(p2)"), 6.83772234));
}

// ── R6: `.param` expressions (the 12 rows of "R6 — required test cases" plus
// the `pot_log` integration case from "R6 — `.param` expressions") ──────────

#[test]
fn t6_param_expr_mul() {
    // Row 1: a `.param` value may be a constant expression over earlier
    // parameters; the result is usable like any plain value.
    let r = simulate(&nl(&[
        ".op",
        ".param y=3",
        ".param x=y*2",
        ".param z=x+1",
        "V1 1 0 5",
        "R1 1 0 {x}",
        "R2 1 0 {z}",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "i(R1)"), 5.0 / 6.0));
    assert!(close(waveform_value(&r, "i(R2)"), 5.0 / 7.0));
}

#[test]
fn t6_param_reverse_order() {
    // Row 2: declaration order is irrelevant — the table resolves to a fixed
    // point, so `a=b` before `b=2` works.
    let r = simulate(&nl(&[
        ".op",
        ".param a=b",
        ".param b=2",
        "V1 1 0 5",
        "R1 1 0 {a}",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(R1)"), 2.5));
}

#[test]
fn t6_formal_default_instance_value() {
    // Row 3: a body `.param` default may reference an instance-provided
    // value. `a` is a port, so `params: a=5` is an R5 injection; the default
    // `x=a*2` resolves against it in phase 2 → x = 10 → 5 V / 10 Ω.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt s a b",
        ".param x=a*2",
        "R1 a b {x}",
        ".ends",
        "x1 1 0 s params: a=5",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 0.5));
}

#[test]
fn t6_formal_default_global_param() {
    // Row 4: a formal default may reference a global `.param` (phase-2 scope
    // includes globals) → x = 4*3 = 12 → 5 V / 12 Ω.
    let r = simulate(&nl(&[
        ".op",
        ".param g=4",
        "V1 1 0 5",
        ".subckt s a b",
        ".param x=g*3",
        "R1 a b {x}",
        ".ends",
        "x1 1 0 s params: a=5",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 5.0 / 12.0));
}

#[test]
fn t6_param_cycle() {
    // Row 5: mutually recursive parameters are a parametric cycle, reported
    // alphabetically at the line of the first cycle member in deck order.
    expect_err(
        &nl(&[".op", ".param a=b", ".param b=a"]),
        "parametric cycle involving 'a', 'b'",
        Some(2),
    );
}

#[test]
fn t6_param_unknown_ref() {
    // Row 6: an expression referencing an undefined parameter reports the
    // R3 unknown-parameter wording.
    expect_err(
        &nl(&[".op", ".param x=zz*2"]),
        "unknown parameter 'zz' in expression",
        Some(2),
    );
}

#[test]
fn t6_param_plain_suffix_unchanged() {
    // Row 7 (backward compat): a plain S1 value with a unit suffix stays
    // valid — stage 1 accepts it unchanged.
    let r = simulate(&nl(&[".op", ".param p=1Meg", "V1 1 0 5", "R1 1 0 {p}"])).unwrap();
    assert!(close(waveform_value(&r, "i(R1)"), 5e-6));
}

#[test]
fn t6_param_suffix_in_expr_rejected() {
    // Row 8 (recorded divergence): unit suffixes are NOT allowed inside
    // expressions — `1k*2` fails both grammars, keeping the stage-1 error.
    expect_err(
        &nl(&[".op", ".param p=1k*2"]),
        "invalid value '1k*2'",
        Some(2),
    );
}

#[test]
fn t6_param_voltage_rejected() {
    // Error-table row: `V(...)` has no circuit context inside a `.param`.
    expect_err(
        &nl(&[".op", ".param x=V(1)*2"]),
        "node voltage '1' is not allowed in .param expressions",
        Some(2),
    );
}

#[test]
fn t6_pot_log_body_expressions() {
    // The webspice `pot_log` block (docs "R6 — `.param` expressions"): a
    // subcircuit whose body `.param` lines are expression formulas over
    // instance overrides. R=1Meg, Val=50 → Valmin=50.01,
    // Ra = 1e6·(0.5001)^2.7179, Rb = 1e6·(1−(0.5001)^2.7179). Port 3 ties to
    // ground, so R2 ∥ R3 hang off `out`: v(out) = (5/ra)/(1/ra+1/rb+1/1k).
    // Expected values recomputed here with the same f64 formula.
    let valmin: f64 = 50.0 + 0.01;
    let frac = (valmin / 100.0).powf(2.7179);
    let ra = 1e6 * frac;
    let rb = 1e6 * (1.0 - frac);
    let v_out = 5.0 * (1.0 / ra) / (1.0 / ra + 1.0 / rb + 1.0 / 1000.0);
    let r = simulate(&nl(&[
        ".op",
        "V1 in 0 5",
        ".subckt pot_log 1 2 3",
        ".param Ra=R*((Valmin/100)**2.7179)",
        ".param Rb=R*(1-((Valmin/100)**2.7179))",
        ".param Valmin=Val+0.01",
        "R1 1 2 {Ra}",
        "R2 2 3 {Rb}",
        "R3 2 0 1k",
        ".ends",
        "x1 in out 0 pot_log params: R=1Meg Val=50",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "v(out)"), v_out));
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), (5.0 - v_out) / ra));
    assert!(close(waveform_value(&r, "i(R.x1.R2)"), v_out / rb));
    assert!(close(waveform_value(&r, "i(R.x1.R3)"), v_out / 1000.0));
}

#[test]
fn t6_builtin_gmin_default() {
    // Row 9: the built-in `gmin` resolves to the LTspice default 1e-12,
    // case-insensitively (`GMIN`); x = gmin·1e12 = 1 Ω, y = 1e-12 Ω.
    let r = simulate(&nl(&[
        ".op",
        ".param x=gmin*1e12",
        ".param y=GMIN",
        "V1 1 0 5",
        "R1 1 0 {x}",
        "R2 1 0 {y}",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(R1)"), 5.0));
    assert!(close(waveform_value(&r, "i(R2)"), 5e12));
}

#[test]
fn t6_builtin_user_param_wins() {
    // Row 10: a user `.param` of the same name shadows the built-in —
    // gmin = 2 → y = 6 → 5 V / 6 Ω.
    let r = simulate(&nl(&[
        ".op",
        ".param gmin=2",
        ".param y=gmin*3",
        "V1 1 0 5",
        "R1 1 0 {y}",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(R1)"), 5.0 / 6.0));
}

#[test]
fn t6_builtin_instance_scope_gmin() {
    // Row 11: the webspice `pot` body — the built-in is visible in the
    // instance scope. R=100k, Val=50 → Ra = 100k·(50+1e-12)/100,
    // Rb = 100k·(1−(50+1e-12)/100); port 3 ties to ground via R3, so
    // v(out) = (5/ra)/(1/ra + 1/rb + 1/1k). Expected values recomputed
    // here with the same f64 formula.
    let ra = 100e3 * (50.0 + 1e-12) / 100.0;
    let rb = 100e3 * (1.0 - (50.0 + 1e-12) / 100.0);
    let v_out = 5.0 * (1.0 / ra) / (1.0 / ra + 1.0 / rb + 1.0 / 1000.0);
    let r = simulate(&nl(&[
        ".op",
        "V1 in 0 5",
        ".subckt pot 1 2 3",
        ".param Ra=R*((Val+gmin)/100)",
        ".param Rb=R*(1-((Val+gmin)/100))",
        "R1 1 2 {Ra}",
        "R2 2 3 {Rb}",
        ".ends",
        "x1 in out 0 pot params: R=100k Val=50",
        "R3 out 0 1k",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "v(out)"), v_out));
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), (5.0 - v_out) / ra));
    assert!(close(waveform_value(&r, "i(R.x1.R2)"), v_out / rb));
}

#[test]
fn t6_builtin_expr_source_fold() {
    // Row 12: the R3 parse-time fold sees the built-in too —
    // f = gmin·1e9·V(7,0) = 1e-3·4 = 4e-3 A flows n+ → n− (node 8 → 0),
    // so v(8) = −4 V across R1 8 0 1k (sign convention as in
    // t3_expr_maxtubes_g).
    let r = simulate(&nl(&[
        ".op",
        "V1 7 0 4",
        "G1 8 0 VALUE={gmin*1e9*V(7,0)}",
        "R1 8 0 1k",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(G1)"), 4e-3));
    assert!(close(waveform_value(&r, "v(8)"), -4.0));
}

// ── R8: JFET (J lines, `.model njf|pjf`) ───────────────────────────────────

#[test]
fn t8_jfet_njf_saturation() {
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
fn t8_jfet_njf_linear() {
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
fn t8_jfet_njf_inverse() {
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
fn t8_jfet_cutoff() {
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
fn t8_jfet_pjf_polarity() {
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
fn t8_jfet_gate_diode_reverse() {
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
fn t8_jfet_rd_rs_prime_nodes() {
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
fn t8_jfet_no_prime_nodes_when_rd_rs_zero() {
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
fn t8_jfet_m_scaling() {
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
fn t8_jfet_leading_value_area() {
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
fn t8_jfet_off() {
    // Row 11: `off=1` on the instance and the bare `off` flag both give
    // i(J1) = 0 (off forces vgs = vgd = 0 → vds = 0 → cdrain = 0).
    let r = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ off=1",
        ".model MODJ NJF VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(J1)"), 0.0));
    let r2 = simulate(&nl(&[
        ".op",
        "VDD 2 0 5",
        "VGS 1 0 -2",
        "J1 2 1 0 MODJ off",
        ".model MODJ NJF VTO=-3 BETA=1E-4",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r2, "i(J1)"), 0.0));
}

#[test]
fn t8_jfet_temperature() {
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
fn t8_jfet_instance_temp_dtemp_resolution() {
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
fn t8_jfet_model_rule3_defaults() {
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
fn t8_jfet_model_m_level_discarded() {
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
fn t8_jfet_short_line_error() {
    // Row 16: fewer than four tokens after the name → the generic invalid
    // device line error (checked before the model lookup).
    expect_parse_err("J1 2 1", "not a valid device line: 'J1 2 1'", Some(1));
    expect_parse_err("J1 2 1 0", "not a valid device line: 'J1 2 1 0'", Some(1));
}

#[test]
fn t8_jfet_unknown_model_errors() {
    // Row 17: a wrong-type or undeclared model on the `J` line is one error
    // (`unknown model '<tok>'`; the C auto-default divergence is recorded).
    expect_parse_err(".model BJ npn\nJ1 2 1 0 BJ", "unknown model 'BJ'", Some(2));
    expect_parse_err("J1 2 1 0 NOPE", "unknown model 'NOPE'", Some(1));
}

#[test]
fn t8_jfet_level2_error() {
    // Row 18: only level 1 is ported; any other level is rejected at parse
    // time (one message for everything, recorded divergence).
    expect_parse_err(
        ".model X NJF LEVEL=2\nJ1 2 1 0 X",
        "jfet model level 2 not supported",
        Some(1),
    );
}

#[test]
fn t8_jfet_unknown_param_error() {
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
        "parameter 'VGS=1' not supported in stage S2",
        Some(1),
    );
    expect_parse_err(
        ".model MODJ NJF\nJ1 2 1 0 MODJ XX=1",
        "unknown instance parameter 'XX'",
        Some(2),
    );
    expect_parse_err(
        ".model MODJ NJF\nJ1 2 1 0 MODJ vgs=1",
        "parameter 'vgs=1' not supported in stage S2",
        Some(2),
    );
}

#[test]
fn t8_jfet_m_nonpositive_warning() {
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
fn t8_jfet_fc_too_large_warning() {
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
fn t8_jfet_golden_fixture() {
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

// ── R10: multi-error collection (the 7 rows of "R10 — required test cases") ──
// Collect mode (`simulate_collect`) gathers every parse error (deck-line
// order, dedup by `(message, line)`, cap 50) instead of failing fast; the
// fail-fast `simulate` is unchanged. All values are hand-derived (no C
// toolchain on this host).

/// Assert a collected-error list: exact length, then each `(message, line)`
/// pair in order (the list is sorted by deck line, `None` first).
fn expect_collect_errs(errs: &[Error], expected: &[(&str, Option<u32>)]) {
    assert_eq!(
        errs.len(),
        expected.len(),
        "got {:?}, want {} error(s)",
        errs.iter()
            .map(|e| (&e.message, e.line))
            .collect::<Vec<_>>(),
        expected.len()
    );
    for (e, (msg, line)) in errs.iter().zip(expected) {
        let d = detail(e);
        assert_eq!(e.message, *msg, "{d}");
        assert_eq!(e.line, *line, "{d}");
    }
}

#[test]
fn t10_multiple_syntax_errors_in_line_order() {
    // Row 1: three parse errors across different classes. Collect mode sorts
    // them by deck line (not pass order): the `.foo` error is raised in pass
    // A but still lands at line 5, after the device errors at lines 2 and 3.
    let errs = simulate_collect(&nl(&[
        "R1 1 0 1k",
        "V1 1 0 xyz",
        "R2 2 0",
        "V2 2 0 5",
        ".foo bar",
    ]))
    .expect_err("expected collected errors");
    expect_collect_errs(
        &errs,
        &[
            ("invalid value 'xyz'", Some(2)),
            ("not a valid device line: 'R2 2 0'", Some(3)),
            (
                "unsupported statement '.foo' (not yet implemented)",
                Some(5),
            ),
        ],
    );
}

#[test]
fn t10_three_error_classes() {
    // Row 2: one error each from `.param` finalization, the JFET model
    // lookup (pass 2b) and the subcircuit expansion (Expander) — collected
    // together and sorted by deck line. `320V4`: digit tail on a
    // no-suffix value stays invalid (R13); `1abc` would be a valid value
    // since 2026-12-06.
    let errs = simulate_collect(&nl(&[
        ".param bad=320V4",
        "V1 1 0 5",
        "R1 1 0 1k",
        "J1 1 2 0 JMOD",
        "X1 1 2 SUBX",
        ".op",
    ]))
    .expect_err("expected collected errors");
    expect_collect_errs(
        &errs,
        &[
            ("invalid value '320V4'", Some(1)),
            ("unknown model 'JMOD'", Some(4)),
            ("unknown subcircuit 'SUBX'", Some(5)),
        ],
    );
}

#[test]
fn t10_missing_include_collected_line_numbers_deck_based() {
    // Row 3: a missing include is collected and the include line becomes a
    // 1:1 comment placeholder, so the device error keeps its deck line (2).
    let errs = simulate_collect(&nl(&[".include no_such.inc", "R1 1 0 bad"]))
        .expect_err("expected collected errors");
    expect_collect_errs(
        &errs,
        &[
            ("include file not found 'no_such.inc'", Some(1)),
            ("invalid value 'bad'", Some(2)),
        ],
    );
}

#[test]
fn t10_single_error_identical_to_fail_fast() {
    // Row 4: a single-error netlist produces the identical message and line
    // in both modes.
    let deck = nl(&["R1 1 0 1k", "R1 2 0 2k", "V1 1 0 5", ".op"]);
    let errs = simulate_collect(&deck).expect_err("expected collected errors");
    assert_eq!(
        errs.len(),
        1,
        "got {:?}",
        errs.iter().map(detail).collect::<Vec<_>>()
    );
    assert_eq!(errs[0].message, "duplicate device name 'R1'");
    assert_eq!(errs[0].line, Some(2));
    // Identical to the fail-fast error.
    let ff = simulate(&deck).expect_err("expected fail-fast error");
    assert_eq!(ff.message, errs[0].message);
    assert_eq!(ff.line, errs[0].line);
}

#[test]
fn t10_solver_error_single() {
    // Row 5: solver errors are not collected — a singular `.op` matrix is
    // returned as a one-element `Vec` with `line: None`.
    let errs = simulate_collect(&nl(&["I1 1 0 1m", ".op"])).expect_err("expected a solver error");
    assert_eq!(
        errs.len(),
        1,
        "got {:?}",
        errs.iter().map(detail).collect::<Vec<_>>()
    );
    assert_eq!(
        errs[0].message,
        "singular matrix in .op — a node has no DC path to the reference, or ideal voltage sources form a loop without resistance"
    );
    assert_eq!(errs[0].line, None);
}

#[test]
fn t10_fail_fast_default_unchanged() {
    // Row 6: the row-1 deck through `simulate` still fails fast. Pass A
    // (unsupported statements) runs before pass 2b (device values), so the
    // reported error is the `.foo` statement — not `invalid value 'xyz'`.
    let e = simulate(&nl(&[
        "R1 1 0 1k",
        "V1 1 0 xyz",
        "R2 2 0",
        "V2 2 0 5",
        ".foo bar",
    ]))
    .expect_err("expected fail-fast error");
    assert_eq!(
        e.message,
        "unsupported statement '.foo' (not yet implemented)",
        "{}",
        detail(&e)
    );
    assert_eq!(e.line, Some(5), "{}", detail(&e));
}

#[test]
fn t10_error_cap_50() {
    // Row 7: 55 malformed device lines yield 55 distinct errors, but the
    // collected list is capped at 50 (parsing continues, the deck is
    // discarded either way).
    let mut deck = String::new();
    for i in 1..=55 {
        deck.push_str(&format!("R{i} {i} 0\n"));
    }
    deck.push_str("V1 1 0 5\n.op\n");
    let errs = simulate_collect(&deck).expect_err("expected collected errors");
    assert_eq!(
        errs.len(),
        50,
        "got {:?}",
        errs.iter().map(detail).collect::<Vec<_>>()
    );
    assert_eq!(errs[0].line, Some(1));
    assert_eq!(errs[49].line, Some(50));
    assert_eq!(errs[0].message, "not a valid device line: 'R1 1 0'");
    assert_eq!(errs[49].message, "not a valid device line: 'R50 50 0'");
}

// ── R11: `K` mutual inductances (the 11 rows of "R11 — required test cases") ──
// In `.op` the coupled inductors are shorts and the coupling contributes
// nothing (C: `CKTag[0]` = 0 in DC), so a deck with and without the `K`
// line gives identical results. Hand-computed base circuit: `V1 1 0 5` /
// `R1 1 2 100` / `L1 2 0 1m` / `L2 3 0 1m` → v(1)=5, v(2)=v(3)=0,
// i(R1)=i(L1)=+50 mA, i(L2)=0.

/// The hand-computed base circuit as deck lines (no K line).
fn t11_base() -> Vec<&'static str> {
    vec![".op", "V1 1 0 5", "R1 1 2 100", "L1 2 0 1m", "L2 3 0 1m"]
}

#[test]
fn t11_op_coupled_inductors_no_effect() {
    // Row 1: identical results with and without the K line; no `i(K1)`.
    let mut deck = t11_base();
    deck.push("K1 L1 L2 0.5");
    let r = simulate(&nl(&deck)).unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "v(2)"), 0.0));
    assert!(close(waveform_value(&r, "v(3)"), 0.0));
    assert!(close(waveform_value(&r, "i(R1)"), 5e-2));
    assert!(close(waveform_value(&r, "i(L1)"), 5e-2));
    assert!(close(waveform_value(&r, "i(L2)"), 0.0));
    assert!(close(waveform_value(&r, "i(V1)"), -5e-2));
    assert!(
        !r.waveforms.iter().any(|x| x.name == "i(K1)"),
        "K devices emit no current waveform"
    );
}

#[test]
fn t11_k_boundaries_accepted() {
    // Row 2: k = 1 and k = -1 (inclusive bounds) are accepted.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        "R1 1 2 100",
        "L1 2 0 1m",
        "L2 3 0 1m",
        "L3 4 0 1m",
        "L4 5 0 1m",
        "K1 L1 L2 1",
        "K2 L3 L4 -1",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "i(R1)"), 5e-2));
}

#[test]
fn t11_k_out_of_range() {
    // Row 3: |k| > 1 is an error (divergence from C's warn-only, decided).
    let mut deck = t11_base();
    deck.push("K1 L1 L2 1.5");
    expect_err(
        &nl(&deck),
        "K1: coupling coefficient '1.5' out of range (-1..1)",
        Some(6),
    );
}

#[test]
fn t11_unknown_inductor_reference() {
    // Row 4: a reference that is not a device name at all.
    let mut deck = t11_base();
    deck.push("K1 L1 LX 0.5");
    expect_err(
        &nl(&deck),
        "K1: coupling to non-existent inductor LX",
        Some(6),
    );
}

#[test]
fn t11_reference_not_an_inductor() {
    // Row 5: the reference names a device, but not an `L` — an `R` and a
    // `K` (forward-referenced, itself valid).
    let mut deck = t11_base();
    deck.push("K1 R1 L2 0.5");
    expect_err(
        &nl(&deck),
        "K1: coupling to non-existent inductor R1",
        Some(6),
    );
    let mut deck = t11_base();
    deck.push("K1 K2 L2 0.5");
    deck.push("K2 L1 L2 0.5");
    expect_err(
        &nl(&deck),
        "K1: coupling to non-existent inductor K2",
        Some(6),
    );
}

#[test]
fn t11_wrong_token_count() {
    // Row 6 (R16 note): fewer than 3 tokens is still `not a valid device
    // line`; `K1 L1 L2` (missing k) and `K1 L1 L2 0.5 extra` now fail via
    // the last-token rule as `invalid value '<last-token>'` instead.
    let mut deck = t11_base();
    deck.push("K1 L1 0.99");
    expect_err(&nl(&deck), "not a valid device line: 'K1 L1 0.99'", Some(6));
    let mut deck = t11_base();
    deck.push("K1 L1 L2");
    expect_err(&nl(&deck), "invalid value 'L2'", Some(6));
    let mut deck = t11_base();
    deck.push("K1 L1 L2 0.5 extra");
    expect_err(&nl(&deck), "invalid value 'extra'", Some(6));
}

#[test]
fn t11_forward_reference() {
    // Row 7: the K line may precede the inductor lines (post-pass resolution).
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        "R1 1 2 100",
        "K1 L1 L2 0.5",
        "L1 2 0 1m",
        "L2 3 0 1m",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(L1)"), 5e-2));
}

#[test]
fn t11_duplicate_k_name() {
    // Row 8: K names live in the shared device namespace.
    let mut deck = t11_base();
    deck.push("K1 L1 L2 0.5");
    deck.push("K1 L2 L1 0.5");
    expect_err(&nl(&deck), "duplicate device name 'K1'", Some(7));
}

#[test]
fn t11_k_param_substitution() {
    // Row 9: `k` is a value position — bare and `{braced}` param forms.
    let mut deck = vec![".param kc=0.75"];
    deck.extend(t11_base());
    deck.push("K1 L1 L2 kc");
    deck.push("K2 L1 L2 {kc}");
    let r = simulate(&nl(&deck)).unwrap();
    assert!(close(waveform_value(&r, "i(L1)"), 5e-2));
}

#[test]
fn t11_collect_mode_per_line() {
    // Row 10: K errors are collected per line (pass-2b range error and
    // post-pass reference error), sorted by deck line.
    let errs = simulate_collect(&nl(&[
        ".op",
        "K1 L1 L1 1.5",
        "V1 1 0 5",
        "R1 1 0 1k",
        "L1 2 0 1m",
        "K2 L1 LX 0.5",
    ]))
    .expect_err("expected collected errors");
    expect_collect_errs(
        &errs,
        &[
            (
                "K1: coupling coefficient '1.5' out of range (-1..1)",
                Some(2),
            ),
            ("K2: coupling to non-existent inductor LX", Some(6)),
        ],
    );
}

#[test]
fn t11_subckt_k_renamed() {
    // Row 11: inside a subckt body the inductor refs are renamed per
    // instance (`inst_rename`, like the H/F control refs) and still bind.
    // L1 shorts a→m, L2 shorts a→n (dead end: i(L2)=0), R1 m→0 takes 5 mA.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt cp a b",
        "L1 a m 1m",
        "L2 a n 1m",
        "K1 L1 L2 0.9",
        "R1 m 0 1k",
        ".ends",
        "x1 1 0 cp",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "v(x1.m)"), 5.0));
    assert!(close(waveform_value(&r, "v(x1.n)"), 5.0));
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 5e-3));
    assert!(close(waveform_value(&r, "i(L.x1.L1)"), 5e-3));
    assert!(close(waveform_value(&r, "i(L.x1.L2)"), 0.0));
    assert!(
        !r.waveforms.iter().any(|x| x.name.starts_with("i(K")),
        "K devices emit no current waveform"
    );
}

// ============================================================================
// R15 — `Rser=` on `L` lines (LTspice ESR, stamp variant). Hand-computed
// circuit: `V1 1 0 5` / `R1 1 2 95` / `L1 2 0 10 Rser=5` → in `.op` the
// inductor is a short, so the branch row is v(2) = 5·i; KCL: (5 − 5i)/95 = i
// → i = 0.05, v(2) = 0.25, i(R1) = i(L1) = +0.05, i(V1) = −0.05.
// ============================================================================

/// The hand-computed R15 circuit with the given `L1` line.
fn t15_deck(l1: &str) -> String {
    nl(&[".op", "V1 1 0 5", "R1 1 2 95", l1])
}

#[test]
fn t15_op_rser_dc_drop() {
    // Row 1: `Rser` shifts the operating point (series drop in the branch).
    let r = simulate(&t15_deck("L1 2 0 10 Rser=5")).unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "v(2)"), 0.25));
    assert!(close(waveform_value(&r, "i(R1)"), 5e-2));
    assert!(close(waveform_value(&r, "i(L1)"), 5e-2));
    assert!(close(waveform_value(&r, "i(V1)"), -5e-2));
}

#[test]
fn t15_rser_zero_is_noop() {
    // Row 2: `Rser=0` is accepted and changes nothing vs. no `Rser`.
    let r = simulate(&t15_deck("L1 2 0 10 Rser=0")).unwrap();
    assert!(close(waveform_value(&r, "v(2)"), 0.0));
    assert!(close(waveform_value(&r, "i(L1)"), 5.0 / 95.0));
    let plain = simulate(&t15_deck("L1 2 0 10")).unwrap();
    assert!(close(
        waveform_value(&r, "i(L1)"),
        waveform_value(&plain, "i(L1)")
    ));
}

#[test]
fn t15_rser_case_insensitive() {
    // Row 3: the key is matched case-insensitively ASCII.
    for token in ["Rser=5", "rser=5", "RSER=5"] {
        let r = simulate(&t15_deck(&format!("L1 2 0 10 {token}"))).unwrap();
        assert!(close(waveform_value(&r, "v(2)"), 0.25), "variant {token}");
    }
}

#[test]
fn t15_rser_param_substitution() {
    // Row 4: the value is at a value position — `.param` substitution applies.
    let deck = nl(&[
        ".param Rs=5",
        ".op",
        "V1 1 0 5",
        "R1 1 2 95",
        "L1 2 0 10 Rser={Rs}",
    ]);
    let r = simulate(&deck).unwrap();
    assert!(close(waveform_value(&r, "v(2)"), 0.25));
    assert!(close(waveform_value(&r, "i(L1)"), 5e-2));
}

#[test]
fn t15_rser_negative() {
    // Row 5: a negative (or non-finite) `Rser` is rejected.
    expect_err(
        &t15_deck("L1 2 0 10 Rser=-1"),
        "L1: Rser value must be >= 0",
        Some(4),
    );
}

#[test]
fn t15_rser_other_param_rejected() {
    // Row 6: `Rser` is the only accepted `=`-parameter; R/C lines keep the
    // S1 error for any `=`-token.
    expect_err(
        &t15_deck("L1 1 2 10 IC=1"),
        "unsupported parameter 'IC=1' (not yet implemented in stage S1)",
        Some(4),
    );
    expect_err(
        &t15_deck("R2 1 0 1k Rser=5"),
        "unsupported parameter 'Rser=5' (not yet implemented in stage S1)",
        Some(4),
    );
}

#[test]
fn t15_rser_malformed_positions() {
    // Row 7: `Rser=` in the value slot, and two `=`-tokens, are malformed
    // device lines.
    expect_err(
        &t15_deck("L1 1 2 Rser=5"),
        "not a valid device line: 'L1 1 2 Rser=5'",
        Some(4),
    );
    expect_err(
        &t15_deck("L1 1 2 10 Rser=5 Rser=5"),
        "not a valid device line: 'L1 1 2 10 Rser=5 Rser=5'",
        Some(4),
    );
}

#[test]
fn t15_subckt_rser_renamed() {
    // Row 8: the `Rser=` token passes through device renaming unchanged.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        "R1 1 2 95",
        ".subckt cl a b",
        "L1 a b 10 Rser=5",
        ".ends",
        "x1 2 0 cl",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "v(2)"), 0.25));
    assert!(close(waveform_value(&r, "i(L.x1.L1)"), 5e-2));
}

// ============================================================================
// R16 — multi-inductor `K` lines (LTspice variable-length syntax). Same R11
// base circuit plus a third inductor `L3 4 0 1m` where a 3-name list is
// needed. The `.op` cases assert the R11 invariant: identical results with
// and without the multi-K line (validation-only, no stamp).
// ============================================================================

/// The R11 base circuit plus `L3` (a third coupled inductor).
fn t16_base() -> Vec<&'static str> {
    vec![
        ".op",
        "V1 1 0 5",
        "R1 1 2 100",
        "L1 2 0 1m",
        "L2 3 0 1m",
        "L3 4 0 1m",
    ]
}

#[test]
fn t16_op_multi_k_no_effect() {
    // Row 1: a 3-inductor K line parses and changes nothing in `.op`;
    // no `i(K1)` waveform.
    let mut deck = t16_base();
    deck.push("K1 L1 L2 L3 0.99");
    let r = simulate(&nl(&deck)).unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "v(2)"), 0.0));
    assert!(close(waveform_value(&r, "v(3)"), 0.0));
    assert!(close(waveform_value(&r, "v(4)"), 0.0));
    assert!(close(waveform_value(&r, "i(R1)"), 5e-2));
    assert!(close(waveform_value(&r, "i(L1)"), 5e-2));
    assert!(close(waveform_value(&r, "i(L2)"), 0.0));
    assert!(close(waveform_value(&r, "i(V1)"), -5e-2));
    assert!(
        !r.waveforms.iter().any(|x| x.name == "i(K1)"),
        "K devices emit no current waveform"
    );
}

#[test]
fn t16_multi_k_lumex_shape() {
    // Row 2: the webspice Lumex shape — two 3-inductor K lines, k bounds
    // inclusive.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        "R1 1 2 100",
        "L1 2 0 1m",
        "L2 3 0 1m",
        "L3 4 0 1m",
        "L4 5 0 1m",
        "L5 6 0 1m",
        "L6 7 0 1m",
        "K1 L1 L2 L5 1",
        "K2 L3 L4 L6 -1",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "i(R1)"), 5e-2));
}

#[test]
fn t16_multi_k_unknown_name() {
    // Row 3: an unknown name anywhere in the list errors, naming that
    // inductor.
    let mut deck = t16_base();
    deck.push("K1 L1 L2 LX 1");
    expect_err(
        &nl(&deck),
        "K1: coupling to non-existent inductor LX",
        Some(7),
    );
}

#[test]
fn t16_multi_k_reference_not_an_inductor() {
    // Row 4: a mid-list name that is a device but not an `L`.
    let mut deck = t16_base();
    deck.push("K1 L1 L2 R1 1");
    expect_err(
        &nl(&deck),
        "K1: coupling to non-existent inductor R1",
        Some(7),
    );
}

#[test]
fn t16_multi_k_out_of_range() {
    // Row 5: |k| > 1 still errors on the last token.
    let mut deck = t16_base();
    deck.push("K1 L1 L2 L3 1.5");
    expect_err(
        &nl(&deck),
        "K1: coupling coefficient '1.5' out of range (-1..1)",
        Some(7),
    );
}

#[test]
fn t16_duplicate_ind_within_line() {
    // Row 6: the same inductor twice in one K line is rejected — and only
    // after the k range check (`K1 L1 L1 1.5` still reports the range
    // error, see t11_collect_mode_per_line).
    let mut deck = t16_base();
    deck.push("K1 L1 L1 0.5");
    expect_err(&nl(&deck), "K1: duplicate inductor reference 'L1'", Some(7));
}

#[test]
fn t16_too_few_tokens() {
    // Row 7: fewer than 3 tokens stays `not a valid device line`.
    let mut deck = t16_base();
    deck.push("K1 L1 0.99");
    expect_err(&nl(&deck), "not a valid device line: 'K1 L1 0.99'", Some(7));
}

#[test]
fn t16_k_param_substitution() {
    // Row 8: `k` keeps T1a parameter substitution (bare and {braced}).
    let mut deck = vec![".param kc=0.5"];
    deck.extend(t16_base());
    deck.push("K1 L1 L2 L3 {kc}");
    let r = simulate(&nl(&deck)).unwrap();
    assert!(close(waveform_value(&r, "i(L1)"), 5e-2));
}

#[test]
fn t16_subckt_multi_k_renamed() {
    // Row 9: inside a subckt body all inductor names are renamed per
    // instance and still bind. L1 shorts a→m, R1 m→0 takes 5 mA; L2/L3 are
    // dead ends (i=0).
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt cm a b",
        "L1 a m 1m",
        "L2 a n 1m",
        "L3 a p 1m",
        "K1 L1 L2 L3 0.9",
        "R1 m 0 1k",
        ".ends",
        "x1 1 0 cm",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "i(R.x1.R1)"), 5e-3));
    assert!(close(waveform_value(&r, "i(L.x1.L1)"), 5e-3));
    assert!(close(waveform_value(&r, "i(L.x1.L2)"), 0.0));
    assert!(close(waveform_value(&r, "i(L.x1.L3)"), 0.0));
}

// ── R17: subcircuit pin currents (the 5 rows of "R17 — required test cases",
// docs/netlist-subset.md). All `.op`; values hand-derived (no C toolchain). ──

#[test]
fn t17_resistive_divider_exact() {
    // Row 1: 5 V across 1k + 4k = 1 mA. The pin current is the sum of the
    // internal devices' terminal currents at the pin net (docs R17):
    // +1 mA into pin 1 (Rp's `a` terminal at net 1), −1 mA out of pin 2
    // (Rn's `b` terminal at net 0); the two sum to zero.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt div a b",
        "Rp a m 1k",
        "Rn m b 4k",
        ".ends",
        "x1 1 0 div",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "v(x1.m)"), 4.0));
    assert!(close(waveform_value(&r, "i(R.x1.Rp)"), 1e-3));
    assert!(close(waveform_value(&r, "i(R.x1.Rn)"), 1e-3));
    assert!(close(waveform_value(&r, "i(x1:1)"), 1e-3));
    assert!(close(waveform_value(&r, "i(x1:2)"), -1e-3));
    // The pin currents are appended after all v()/i() waveforms.
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "v(1)",
            "v(0)",
            "v(x1.m)",
            "i(V1)",
            "i(R.x1.Rp)",
            "i(R.x1.Rn)",
            "i(x1:1)",
            "i(x1:2)"
        ]
    );
}

#[test]
fn t17_pin_kcl_nonlinear() {
    // Row 2: D/Q/J inside the subckt plus an external diode D2 at its own
    // pin net 13. Every terminal of the three internal devices (D1, Q1
    // incl. its grounded substrate, J1) sits on a pin net and the
    // re-stamped terminal currents sum to zero per device, so the pin
    // currents of x1 sum to zero (LU-exact). Pin 1's net hosts only D1
    // internally, exposing the re-stamped diode terminal current: it
    // equals the reported i(D.x1.D1) = cd within the convergence jitter.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        "R1 1 2 10k",
        "Vcc 3 0 10",
        "Rb 3 10 1M",
        "Rc 3 9 1k",
        "Re 11 0 1k",
        "Vdd 7 0 5",
        "Rd 7 12 10k",
        "Vgs 8 0 -2",
        "V2 14 0 5",
        "R2 14 13 100k",
        "D2 13 0 DM2",
        ".subckt nl a s b c eb g d p",
        "D1 a s DM",
        "Q1 c b eb QM",
        "J1 d g s MODJ",
        ".ends",
        "x1 2 0 9 10 11 8 12 13 nl",
        ".model DM d is=1e-14 n=1",
        ".model QM npn is=1e-16 bf=100 ne=1",
        ".model MODJ NJF VTO=-3 BETA=1E-4",
        ".model DM2 d is=1e-14 n=1",
    ]))
    .unwrap();
    // Sanity: all three nonlinear devices are in their active regions —
    // D1 clamps net 2 near 0.63 V → ≈ 0.44 mA; Q1 active (vbc < 0) →
    // ic ≈ (10 − 0.77)/(1M + 101·1k)·100 ≈ 0.84 mA; JFET saturated
    // (vgst = 1, vds = 4 > 1) → id = beta·vgst² = 1e-4 exactly.
    let id1 = waveform_value(&r, "i(D.x1.D1)");
    assert!((id1 - 4.4e-4).abs() <= 1e-4, "i(D.x1.D1)={id1}");
    let iq = waveform_value(&r, "i(Q.x1.Q1)");
    assert!((iq - 8.4e-4).abs() <= 1.5e-4, "i(Q.x1.Q1)={iq}");
    assert!(close(waveform_value(&r, "i(J.x1.J1)"), 1e-4));
    // Pin-current sum over the 8 pins of x1: zero to LU precision — every
    // internal device (D1, Q1 incl. its grounded substrate, J1) has all
    // its terminals on pin nets, and the terminal currents sum to zero
    // per device.
    let sum: f64 = (1..=8)
        .map(|p| waveform_value(&r, &format!("i(x1:{p})")))
        .sum();
    assert!(sum.abs() <= 1e-9, "pin sum={sum}");
    // Re-stamp check: the only internal device at pin 1's net is D1, so
    // the pin current is the re-stamped diode terminal current itself —
    // the reported i(D.x1.D1) = cd, within the last iteration's
    // convergence jitter (docs R17 table).
    let pin1 = waveform_value(&r, "i(x1:1)");
    assert!((pin1 - id1).abs() <= 1e-5, "pin1={pin1} id1={id1}");
    // Pin 8's net carries no internal-device terminal (only the external
    // R2, D2): the sum is empty, so the pin current is 0.
    assert!(waveform_value(&r, "i(x1:8)").abs() <= 1e-9);
}

#[test]
fn t17_nested_chain() {
    // Row 3: a subckt body instantiating another subckt — the inner
    // instance's pins report under the nested chain `x9.x1`. 5 V across
    // R1 + R2 = 2 kΩ → 2.5 mA; each instance's pin currents are its own
    // internal resistors' terminal currents at the pin nets, summing to
    // zero (R.x9.x1.R1 is internal to both x9 and x9.x1; its `m`-side
    // terminal sits on the internal node x9.m, whose KCL cancels it).
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        ".subckt in a b",
        "R1 a b 1k",
        ".ends",
        ".subckt out a b",
        "x1 a m in",
        "R2 m b 1k",
        ".ends",
        "x9 1 0 out",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "i(x9:1)"), 2.5e-3));
    assert!(close(waveform_value(&r, "i(x9:2)"), -2.5e-3));
    assert!(close(waveform_value(&r, "i(x9.x1:1)"), 2.5e-3));
    assert!(close(waveform_value(&r, "i(x9.x1:2)"), -2.5e-3));
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    // Parents before children — `x9`, then the inner `x9.x1`.
    assert_eq!(
        names,
        vec![
            "v(1)",
            "v(0)",
            "v(x9.m)",
            "i(V1)",
            "i(R.x9.x1.R1)",
            "i(R.x9.R2)",
            "i(x9:1)",
            "i(x9:2)",
            "i(x9.x1:1)",
            "i(x9.x1:2)"
        ]
    );
}

#[test]
fn t17_dangling_pin_zero() {
    // Row 4: pin 2 of the subckt sits on net 3, which carries no
    // internal-device terminal (the body leaves port `b` unconnected):
    // its current is 0 — the internal-device sum is empty. The other
    // pins carry the divider current unaffected: 5 V across R1 + R2 + R4
    // = 3 kΩ → 5/3 mA in at pin 1, out at pin 3.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        "R1 1 2 1k",
        "R4 4 0 1k",
        ".subckt d a b c",
        "R2 a c 1k",
        ".ends",
        "x1 2 3 4 d",
    ]))
    .unwrap();
    assert!(close(waveform_value(&r, "v(2)"), 10.0 / 3.0));
    assert!(close(waveform_value(&r, "v(4)"), 5.0 / 3.0));
    assert!(close(waveform_value(&r, "i(x1:1)"), 5.0 / 3e3));
    assert!(close(waveform_value(&r, "i(x1:2)"), 0.0));
    assert!(close(waveform_value(&r, "i(x1:3)"), -5.0 / 3e3));
}

#[test]
fn t17_existing_waveforms_unchanged() {
    // Row 5: the v()/i() waveforms of a deck with subcircuits are exactly
    // the hand-computed ones (names, values, order) — the same the deck
    // produces without any R17 consumption; the pin currents are only
    // appended after them. Two instances on independent rails (no shared
    // pin nets), so both instances' pin sums are zero. The floating V2
    // needs a DC path to ground: Rg is the island's only ground link, so
    // it carries 0 and v(6) = 0 — the divider still sees the full 10 V.
    let r = simulate(&nl(&[
        ".op",
        "V1 1 0 5",
        "V2 5 6 10",
        "Rg 6 0 1Meg",
        ".subckt dv a b",
        "Rp a m 1k",
        "Rn m b 4k",
        ".ends",
        "x1 1 0 dv",
        "x2 5 6 dv",
    ]))
    .unwrap();
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "v(1)",
            "v(0)",
            "v(5)",
            "v(6)",
            "v(x1.m)",
            "v(x2.m)",
            "i(V1)",
            "i(V2)",
            "i(Rg)",
            "i(R.x1.Rp)",
            "i(R.x1.Rn)",
            "i(R.x2.Rp)",
            "i(R.x2.Rn)",
            "i(x1:1)",
            "i(x1:2)",
            "i(x2:1)",
            "i(x2:2)"
        ]
    );
    // Pre-existing waveforms: hand-computed, unchanged.
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "v(5)"), 10.0));
    assert!(close(waveform_value(&r, "v(x1.m)"), 4.0));
    assert!(close(waveform_value(&r, "v(x2.m)"), 8.0));
    assert!(close(waveform_value(&r, "i(V1)"), -1e-3));
    assert!(close(waveform_value(&r, "i(V2)"), -2e-3));
    assert!(close(waveform_value(&r, "i(Rg)"), 0.0));
    assert!(close(waveform_value(&r, "i(R.x1.Rp)"), 1e-3));
    assert!(close(waveform_value(&r, "i(R.x1.Rn)"), 1e-3));
    assert!(close(waveform_value(&r, "i(R.x2.Rp)"), 2e-3));
    assert!(close(waveform_value(&r, "i(R.x2.Rn)"), 2e-3));
    // Appended pin currents, each instance summing to zero.
    assert!(close(waveform_value(&r, "i(x1:1)"), 1e-3));
    assert!(close(waveform_value(&r, "i(x1:2)"), -1e-3));
    assert!(close(waveform_value(&r, "i(x2:1)"), 2e-3));
    assert!(close(waveform_value(&r, "i(x2:2)"), -2e-3));
}
