//! BJT npn/pnp: model parsing, instance rules, biasing.

use super::common::{bjt_model_of, bjt_of, expect_parse_err, parsed, waveform_value};
use crate::netlist::{ModelDef, NodeRef};
use crate::simulate;

#[test]
fn bjt_model_defaults() {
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
fn bjt_aliases() {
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
fn bjt_tlev_must_be_zero() {
    // Rounded 0 is accepted (0.4 → 0).
    assert!(matches!(
        parsed(".model BM npn tlev=0 tlevc 0.4").models[0].def,
        ModelDef::Bjt(_)
    ));
    expect_parse_err(
        ".model BM npn tlev=0.6",
        "parameter 'tlev=0.6' must be 0",
        Some(1),
    );
    expect_parse_err(
        ".model BM npn tlevc 1",
        "parameter 'tlevc' must be 0",
        Some(1),
    );
}

#[test]
fn bjt_instance() {
    // Substrate absent → Ground; fewer than 4 tokens is invalid.
    assert_eq!(
        bjt_of(&parsed(".model BM npn\nQ1 2 3 0 BM"), "Q1").node_subst,
        NodeRef::Ground
    );
    expect_parse_err(
        "deck\nQ1 b c e",
        "not a valid device line: 'Q1 b c e'",
        Some(2),
    );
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
    expect_parse_err("deck\nQ1 2 3 0 s NOPE", "unknown model 'NOPE'", Some(2));
    // A declared wrong-type model in the 4th slot is the substrate; without
    // a 5th token the line is invalid.
    expect_parse_err(
        ".model DM d\nQ1 2 3 0 DM",
        "not a valid device line: 'Q1 2 3 0 DM'",
        Some(2),
    );
}

#[test]
fn bjt_bias() {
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
