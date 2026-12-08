//! Subcircuits (`.subckt`/`X`), includes, subcircuit pin currents.

use super::common::{close, expect_err, nl, waveform_value};
use crate::simulate;

#[test]
fn subckt_basic() {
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
    // The pin currents are appended after the device currents.
    let names: Vec<&str> = r.waveforms.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["v(1)", "v(0)", "i(V1)", "i(R.x1.R1)", "i(x1:1)", "i(x1:2)"]
    );
}

#[test]
fn subckt_internal_node() {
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
fn subckt_two_instances() {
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
fn subckt_nested() {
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
fn subckt_ground_not_renamed() {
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
fn subckt_model_rename() {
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
    // series diode clamps with the same bands as the 5 V clamp case.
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
fn subckt_model_rename_distinct() {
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
fn subckt_param_override() {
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
fn subckt_param_default_beats_global() {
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
fn subckt_param_instance_beats_global() {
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
fn subckt_param_global_fallback() {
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
fn subckt_body_param_local() {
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
fn subckt_body_param_no_leak() {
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
fn subckt_inline_pair_form() {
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
fn subckt_no_value_error() {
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
fn subckt_unmatched_param_inert() {
    // Row 16: `Q` is not a formal → injected into the instance scope;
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
fn subckt_misplaced_ends() {
    expect_err(
        &nl(&[".op", "V1 1 0 5", "R1 1 0 1k", ".ends"]),
        "misplaced .ends line",
        Some(4),
    );
}

#[test]
fn subckt_missing_ends() {
    expect_err(
        &nl(&[".op", "V1 1 0 5", ".subckt r a b", "R1 a b 1k"]),
        "no .ends line for subcircuit 'r'",
        Some(3),
    );
}

#[test]
fn subckt_duplicate_name() {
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
fn subckt_unknown() {
    expect_err(
        &nl(&[".op", "V1 1 0 5", "x1 1 0 nosuch"]),
        "unknown subcircuit 'nosuch'",
        Some(3),
    );
}

// The subcircuit-existence check precedes the pair validation, so an
// instance of an undefined subcircuit that also carries parameters reports
// the root cause, not the parameter error.
#[test]
fn subckt_unknown_before_param_error() {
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
fn subckt_too_few_ports() {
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
fn subckt_too_many_ports() {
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
fn subckt_infinite_recursion() {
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
fn subckt_digit_start_param_name() {
    // Formal parameter names follow the C rules — any non-empty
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
fn subckt_maxtubes_style_names() {
    // MaxTubes.lib-style subcircuit names (digit start, hyphen,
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
fn subckt_injected_param_in_body() {
    // Row 28: MaxTubes pattern — the subcircuit declares no formals,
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
fn subckt_injected_param_beats_global() {
    // Row 29: injection beats a global `.param` of the same name and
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
fn subckt_injected_valueless_no_value() {
    // Row 30: a valueless unmatched token after `params:` is injected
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
fn subckt_x_prefix_rejected_elsewhere() {
    // A bare `x` (no name remainder) is not an instance token; it falls
    // through to the device classifier and is rejected there.
    expect_err(
        &nl(&[".op", "V1 1 0 5", "x 1 0 r"]),
        "unrecognized device 'x'",
        Some(3),
    );
}

/// Fresh fixture directory: `<temp>/rgspice_r4_tests/<name>` (removed and
/// recreated so stale files never leak between runs).
fn fixture_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join("rgspice_r4_tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn include_splices_netlist() {
    // Row 1: the included file is spliced in and solves like the inline
    // deck (1 V over 1 kΩ: v(in) = 1, i(R1) = 1 mA).
    let dir = fixture_dir("splice");
    let inc = dir.join("inc.inc");
    std::fs::write(&inc, "R1 in 0 1k\nV1 in 0 1\n").unwrap();
    let r = simulate(&format!(".op\n.include {}\n", inc.display())).unwrap();
    assert!(close(waveform_value(&r, "v(in)"), 1.0));
    assert!(close(waveform_value(&r, "i(R1)"), 1e-3));
}

#[test]
fn include_nested_relative_to_including_file() {
    // Row 2: the nested relative include resolves against the including
    // file's directory (`sub/`), not the cwd.
    let dir = fixture_dir("nested");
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
fn include_missing_file_errors() {
    // Row 3: a missing include file errors at the include line, with the
    // path as written.
    expect_err(
        ".include does_not_exist_at_all_xyz.inc\n.op\n",
        "include file not found 'does_not_exist_at_all_xyz.inc'",
        Some(1),
    );
}

#[test]
fn include_quoted_path_and_lib_alias() {
    // Row 4: a double-quoted filename token and the `.lib` alias behave
    // like `.include` (forward-slash absolute path).
    let dir = fixture_dir("quoted_lib");
    let lib = dir.join("devs.lib");
    std::fs::write(&lib, "R1 in 0 1k\nV1 in 0 1\n").unwrap();
    let quoted = lib.display().to_string().replace('\\', "/");
    let r = simulate(&format!(".op\n.lib \"{}\"\n", quoted)).unwrap();
    assert!(close(waveform_value(&r, "v(in)"), 1.0));
    assert!(close(waveform_value(&r, "i(R1)"), 1e-3));
}

#[test]
fn include_cycle_errors() {
    // Row 5: an include whose resolved path is already on the include stack
    // is an error. The nested `.include inc.inc` is line 2 of the combined
    // deck (the main include line stays as one placeholder line).
    let dir = fixture_dir("cycle");
    let inc = dir.join("inc.inc");
    std::fs::write(&inc, ".include inc.inc\n").unwrap();
    expect_err(
        &format!(".include {}\n.op\n", inc.display()),
        &format!("circular include: '{}'", inc.display()),
        Some(2),
    );
}

#[test]
fn pin_current_resistive_divider_exact() {
    // Row 1: 5 V across 1k + 4k = 1 mA. The pin current is the sum of the
    // internal devices' terminal currents at the pin net:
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
fn pin_current_kcl_nonlinear() {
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
    // convergence jitter (see the pin-current cases above).
    let pin1 = waveform_value(&r, "i(x1:1)");
    assert!((pin1 - id1).abs() <= 1e-5, "pin1={pin1} id1={id1}");
    // Pin 8's net carries no internal-device terminal (only the external
    // R2, D2): the sum is empty, so the pin current is 0.
    assert!(waveform_value(&r, "i(x1:8)").abs() <= 1e-9);
}

#[test]
fn pin_current_nested_chain() {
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
fn pin_current_dangling_pin_zero() {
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
fn pin_current_existing_waveforms_unchanged() {
    // Row 5: the v()/i() waveforms of a deck with subcircuits are exactly
    // the hand-computed ones (names, values, order) — the same the deck
    // produces without any pin-current consumption; the pin currents are only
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
