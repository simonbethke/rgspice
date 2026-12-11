//! Passive elements: R/C/L behaviour, `K` mutual inductances, `Rser`.

use super::common::{close, expect_collect_errs, expect_err, nl, waveform_value};
use crate::{simulate, simulate_collect, SimulationResult};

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

/// The hand-computed base circuit as deck lines (no K line).
fn mutual_base() -> Vec<&'static str> {
    vec![".op", "V1 1 0 5", "R1 1 2 100", "L1 2 0 1m", "L2 3 0 1m"]
}

#[test]
fn mutual_op_coupled_inductors_no_effect() {
    // Row 1: identical results with and without the K line; no `i(K1)`.
    let mut deck = mutual_base();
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
fn mutual_k_boundaries_accepted() {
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
fn mutual_k_out_of_range() {
    // Row 3: |k| > 1 is an error (divergence from C's warn-only check).
    let mut deck = mutual_base();
    deck.push("K1 L1 L2 1.5");
    expect_err(
        &nl(&deck),
        "K1: coupling coefficient '1.5' out of range (-1..1)",
        Some(6),
    );
}

#[test]
fn mutual_unknown_inductor_reference() {
    // Row 4: a reference that is not a device name at all.
    let mut deck = mutual_base();
    deck.push("K1 L1 LX 0.5");
    expect_err(
        &nl(&deck),
        "K1: coupling to non-existent inductor LX",
        Some(6),
    );
}

#[test]
fn mutual_reference_not_an_inductor() {
    // Row 5: the reference names a device, but not an `L` — an `R` and a
    // `K` (forward-referenced, itself valid).
    let mut deck = mutual_base();
    deck.push("K1 R1 L2 0.5");
    expect_err(
        &nl(&deck),
        "K1: coupling to non-existent inductor R1",
        Some(6),
    );
    let mut deck = mutual_base();
    deck.push("K1 K2 L2 0.5");
    deck.push("K2 L1 L2 0.5");
    expect_err(
        &nl(&deck),
        "K1: coupling to non-existent inductor K2",
        Some(6),
    );
}

#[test]
fn mutual_wrong_token_count() {
    // Row 6: fewer than 3 tokens is still `not a valid device
    // line`; `K1 L1 L2` (missing k) and `K1 L1 L2 0.5 extra` now fail via
    // the last-token rule as `invalid value '<last-token>'` instead.
    let mut deck = mutual_base();
    deck.push("K1 L1 0.99");
    expect_err(&nl(&deck), "not a valid device line: 'K1 L1 0.99'", Some(6));
    let mut deck = mutual_base();
    deck.push("K1 L1 L2");
    expect_err(&nl(&deck), "invalid value 'L2'", Some(6));
    let mut deck = mutual_base();
    deck.push("K1 L1 L2 0.5 extra");
    expect_err(&nl(&deck), "invalid value 'extra'", Some(6));
}

#[test]
fn mutual_forward_reference() {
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
fn mutual_duplicate_k_name() {
    // Row 8: K names live in the shared device namespace.
    let mut deck = mutual_base();
    deck.push("K1 L1 L2 0.5");
    deck.push("K1 L2 L1 0.5");
    expect_err(&nl(&deck), "duplicate device name 'K1'", Some(7));
}

#[test]
fn mutual_k_param_substitution() {
    // Row 9: `k` is a value position — bare and `{braced}` param forms.
    let mut deck = vec![".param kc=0.75"];
    deck.extend(mutual_base());
    deck.push("K1 L1 L2 kc");
    deck.push("K2 L1 L2 {kc}");
    let r = simulate(&nl(&deck)).unwrap();
    assert!(close(waveform_value(&r, "i(L1)"), 5e-2));
}

#[test]
fn mutual_collect_mode_per_line() {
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
fn mutual_subckt_k_renamed() {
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

/// The hand-computed circuit with the given `L1` line.
fn rser_deck(l1: &str) -> String {
    nl(&[".op", "V1 1 0 5", "R1 1 2 95", l1])
}

#[test]
fn rser_op_dc_drop() {
    // Row 1: `Rser` shifts the operating point (series drop in the branch).
    let r = simulate(&rser_deck("L1 2 0 10 Rser=5")).unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "v(2)"), 0.25));
    assert!(close(waveform_value(&r, "i(R1)"), 5e-2));
    assert!(close(waveform_value(&r, "i(L1)"), 5e-2));
    assert!(close(waveform_value(&r, "i(V1)"), -5e-2));
}

#[test]
fn rser_zero_is_noop() {
    // Row 2: `Rser=0` is accepted and changes nothing vs. no `Rser`.
    let r = simulate(&rser_deck("L1 2 0 10 Rser=0")).unwrap();
    assert!(close(waveform_value(&r, "v(2)"), 0.0));
    assert!(close(waveform_value(&r, "i(L1)"), 5.0 / 95.0));
    let plain = simulate(&rser_deck("L1 2 0 10")).unwrap();
    assert!(close(
        waveform_value(&r, "i(L1)"),
        waveform_value(&plain, "i(L1)")
    ));
}

#[test]
fn rser_case_insensitive() {
    // Row 3: the key is matched case-insensitively ASCII.
    for token in ["Rser=5", "rser=5", "RSER=5"] {
        let r = simulate(&rser_deck(&format!("L1 2 0 10 {token}"))).unwrap();
        assert!(close(waveform_value(&r, "v(2)"), 0.25), "variant {token}");
    }
}

#[test]
fn rser_param_substitution() {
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
fn rser_negative() {
    // Row 5: a negative (or non-finite) `Rser` is rejected.
    expect_err(
        &rser_deck("L1 2 0 10 Rser=-1"),
        "L1: Rser value must be >= 0",
        Some(4),
    );
}

#[test]
fn rser_other_param_rejected() {
    // Row 6: `Rser` is the only accepted `=`-parameter; R/C lines keep the
    // `unsupported parameter` error for any `=`-token.
    expect_err(
        &rser_deck("L1 1 2 10 IC=1"),
        "unsupported parameter 'IC=1' (not yet implemented)",
        Some(4),
    );
    expect_err(
        &rser_deck("R2 1 0 1k Rser=5"),
        "unsupported parameter 'Rser=5' (not yet implemented)",
        Some(4),
    );
}

#[test]
fn rser_malformed_positions() {
    // Row 7: `Rser=` in the value slot, and two `=`-tokens, are malformed
    // device lines.
    expect_err(
        &rser_deck("L1 1 2 Rser=5"),
        "not a valid device line: 'L1 1 2 Rser=5'",
        Some(4),
    );
    expect_err(
        &rser_deck("L1 1 2 10 Rser=5 Rser=5"),
        "not a valid device line: 'L1 1 2 10 Rser=5 Rser=5'",
        Some(4),
    );
}

#[test]
fn rser_subckt_renamed() {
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

/// All points of waveform `name` (panic message includes the name).
fn pts<'a>(r: &'a SimulationResult, name: &str) -> &'a [f64] {
    r.waveforms
        .iter()
        .find(|waveform| waveform.name == name)
        .map(|waveform| waveform.points.as_slice())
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

#[test]
fn rser_tran_matches_explicit_series() {
    // Row 9 (R20): `Rser` in `.tran` — identical to an explicit series
    // resistor. RL step from the uic zero state: i(t) = 0.1·(1 − e^(−t/τ))
    // with τ = L/(Rser + R1) = 1/100 s. Ignoring `Rser` in the companion
    // stamp would give τ = 1/90 and miss the analytic curve.
    let deck = nl(&[
        ".tran 100u 50m uic",
        "V1 1 0 10",
        "R1 2 0 90",
        "L1 1 2 1 Rser=10",
    ]);
    let split = nl(&[
        ".tran 100u 50m uic",
        "V1 1 0 10",
        "R1 2 0 90",
        "R2 1 3 10",
        "L1 3 2 1",
    ]);
    let r = simulate(&deck).unwrap();
    let r_split = simulate(&split).unwrap();
    let i = pts(&r, "i(L1)");
    let i_split = pts(&r_split, "i(L1)");
    assert_eq!(i.len(), i_split.len());
    for ((t, &a), &b) in r.times.iter().zip(i).zip(i_split) {
        assert!(close(a, b), "t={t}: Rser deck i(L1)={a}, split deck={b}");
        let analytic = 0.1 * (1.0 - (-100.0 * t).exp());
        assert!(
            (a - analytic).abs() <= 1e-5,
            "t={t}: i(L1)={a}, analytic={analytic}"
        );
    }
}

/// The base circuit plus `L3` (a third coupled inductor).
fn mutual_multi_base() -> Vec<&'static str> {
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
fn mutual_multi_op_no_effect() {
    // Row 1: a 3-inductor K line parses and changes nothing in `.op`;
    // no `i(K1)` waveform.
    let mut deck = mutual_multi_base();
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
fn mutual_multi_lumex_shape() {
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
fn mutual_multi_unknown_name() {
    // Row 3: an unknown name anywhere in the list errors, naming that
    // inductor.
    let mut deck = mutual_multi_base();
    deck.push("K1 L1 L2 LX 1");
    expect_err(
        &nl(&deck),
        "K1: coupling to non-existent inductor LX",
        Some(7),
    );
}

#[test]
fn mutual_multi_reference_not_an_inductor() {
    // Row 4: a mid-list name that is a device but not an `L`.
    let mut deck = mutual_multi_base();
    deck.push("K1 L1 L2 R1 1");
    expect_err(
        &nl(&deck),
        "K1: coupling to non-existent inductor R1",
        Some(7),
    );
}

#[test]
fn mutual_multi_out_of_range() {
    // Row 5: |k| > 1 still errors on the last token.
    let mut deck = mutual_multi_base();
    deck.push("K1 L1 L2 L3 1.5");
    expect_err(
        &nl(&deck),
        "K1: coupling coefficient '1.5' out of range (-1..1)",
        Some(7),
    );
}

#[test]
fn mutual_duplicate_ind_within_line() {
    // Row 6: the same inductor twice in one K line is rejected — and only
    // after the k range check (`K1 L1 L1 1.5` still reports the range
    // error, see mutual_collect_mode_per_line).
    let mut deck = mutual_multi_base();
    deck.push("K1 L1 L1 0.5");
    expect_err(&nl(&deck), "K1: duplicate inductor reference 'L1'", Some(7));
}

#[test]
fn mutual_too_few_tokens() {
    // Row 7: fewer than 3 tokens stays `not a valid device line`.
    let mut deck = mutual_multi_base();
    deck.push("K1 L1 0.99");
    expect_err(&nl(&deck), "not a valid device line: 'K1 L1 0.99'", Some(7));
}

#[test]
fn mutual_multi_k_param_substitution() {
    // Row 8: `k` keeps parameter substitution (bare and {braced}).
    let mut deck = vec![".param kc=0.5"];
    deck.extend(mutual_multi_base());
    deck.push("K1 L1 L2 L3 {kc}");
    let r = simulate(&nl(&deck)).unwrap();
    assert!(close(waveform_value(&r, "i(L1)"), 5e-2));
}

#[test]
fn mutual_multi_subckt_renamed() {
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
