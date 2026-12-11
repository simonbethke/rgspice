//! Deck-level statements, `.options`, the error table, multi-error collection.

use super::common::{close, detail, expect_collect_errs, expect_err, nl, waveform_value};
use crate::{simulate, simulate_collect};

#[test]
fn op_13_options_ok() {
    let r = simulate(".op\n.options reltol=1e-4 abstol=1e-12 gminfactor=20\nV1 1 0 5\nR1 1 0 1k\n")
        .unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
}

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
fn title_line_first_line() {
    // The first deck line is the title (LTspice/ngspice convention): a
    // plain-text title is skipped and the devices on the following lines
    // are simulated.
    let r = simulate("My amplifier\nV1 1 0 5\nR1 1 0 1k\n.op\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));

    // A `*` comment on line 1 is consumed too; the line-2 device runs.
    let r = simulate("* my comment\nV1 1 0 5\nR1 1 0 1k\n.op\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));

    // A device on line 1 is the title — it is NOT simulated (matches
    // LTspice/ngspice, which skip line 1 unconditionally). Node 1 only
    // reaches ground through R1, so it sits at 0.
    let r = simulate("V1 1 0 5\nR1 1 0 1k\n.op\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 0.0));

    // A dot-statement on line 1 is not the title (lenient rgspice
    // extension): `.op` runs and the devices are simulated.
    let r = simulate(".op\nV1 1 0 5\nR1 1 0 1k\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
}

#[test]
fn op_22_malformed_line() {
    // Two tokens only — a node, not a value. `1k` is a legal node name.
    let e = simulate(".op\nR1 1 1k\n").unwrap_err();
    assert_eq!(e.message, "not a valid device line: 'R1 1 1k'");
    assert_eq!(e.line, Some(2));
}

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
        "unsupported arguments to '.op' (not yet implemented)",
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
    // `X` is a subcircuit-instance prefix; a truly unknown prefix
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
        "unsupported parameter 'tc=25' (not yet implemented)",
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
fn collect_multiple_syntax_errors_in_line_order() {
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
fn collect_three_error_classes() {
    // Row 2: one error each from `.param` finalization, the JFET model
    // lookup (pass 2b) and the subcircuit expansion (Expander) — collected
    // together and sorted by deck line. `320V4`: digit tail on a
    // no-suffix value stays invalid; `1abc` would be a valid value.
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
fn collect_missing_include_collected_line_numbers_deck_based() {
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
fn collect_single_error_identical_to_fail_fast() {
    // Row 4: a single-error netlist produces the identical message and line
    // in both modes.
    let deck = nl(&["deck", "R1 1 0 1k", "R1 2 0 2k", "V1 1 0 5", ".op"]);
    let errs = simulate_collect(&deck).expect_err("expected collected errors");
    assert_eq!(
        errs.len(),
        1,
        "got {:?}",
        errs.iter().map(detail).collect::<Vec<_>>()
    );
    assert_eq!(errs[0].message, "duplicate device name 'R1'");
    assert_eq!(errs[0].line, Some(3));
    // Identical to the fail-fast error.
    let ff = simulate(&deck).expect_err("expected fail-fast error");
    assert_eq!(ff.message, errs[0].message);
    assert_eq!(ff.line, errs[0].line);
}

#[test]
fn collect_solver_error_single() {
    // Row 5: solver errors are not collected — a singular `.op` matrix is
    // returned as a one-element `Vec` with `line: None`.
    let errs =
        simulate_collect(&nl(&["deck", "I1 1 0 1m", ".op"])).expect_err("expected a solver error");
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
fn collect_fail_fast_default_unchanged() {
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
fn collect_error_cap_50() {
    // Row 7: 55 malformed device lines yield 55 distinct errors, but the
    // collected list is capped at 50 (parsing continues, the deck is
    // discarded either way).
    let mut deck = String::from("deck\n");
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
    assert_eq!(errs[0].line, Some(2));
    assert_eq!(errs[49].line, Some(51));
    assert_eq!(errs[0].message, "not a valid device line: 'R1 1 0'");
    assert_eq!(errs[49].message, "not a valid device line: 'R50 50 0'");
}
