//! Numeric value and unit-suffix tokens.

use super::common::{close, expect_err, waveform_value};
use crate::simulate;

#[test]
fn op_09_suffix_midnumber() {
    // Continuation (`+`) joins `V1 1 0` with `5`; `1k5`/`3k5` are mid-number
    // units (1500 / 3500 ohms). v2 = 5 * 3500 / 5000 = 3.5.
    let r = simulate(".op\nV1 1 0\n+ 5\nR1 1 2 1k5\nR2 2 0 3k5\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "v(2)"), 3.5));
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
fn op_23_suffix_trailing_junk() {
    // `10PF` = 10p = 1e-11: the trailing `F` is ignored after the scale
    // char (C `inpeval.c:143-193` `default: break`). i(R1) = 5 / 1e-11.
    let r = simulate(".op\nV1 1 0 5\nR1 1 0 10PF\n").unwrap();
    assert!(close(waveform_value(&r, "v(1)"), 5.0));
    assert!(close(waveform_value(&r, "i(R1)"), 5e11));
    assert!(close(waveform_value(&r, "i(V1)"), -5e11));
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
