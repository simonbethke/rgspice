//! Cross-device `.model` grammar: parameter rules, level dispatch, ordering.

use super::common::{
    bjt_model_of, close, diode_model_of, diode_of, expect_err, expect_parse_err, parsed,
    switch_model_of, waveform_value,
};
use crate::netlist::ModelDef;
use crate::simulate;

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
