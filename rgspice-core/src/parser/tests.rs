use std::collections::HashMap;

use super::{devices::*, models::*, params::*, sources::*, subcircuits::*};

use super::*;

/// An empty value-lookup context (T1a/T1b): no `.param` values and no
/// valueless formals.
fn no_params() -> ParamContext<'static> {
    static P: std::sync::OnceLock<HashMap<String, f64>> = std::sync::OnceLock::new();
    ParamContext {
        params: P.get_or_init(HashMap::new),
        unvalued: empty_set(),
        error: None,
    }
}

/// Parse one `.param` line (simple form, T1a) into `params` (last
/// definition wins); only the tests need this convenience wrapper.
fn parse_param_line(rest: &[String], line: u32, params: &mut HashMap<String, f64>) -> Result<()> {
    for (name, raw) in param_pairs(rest, line)? {
        params.insert(name, crate::value::parse_value(&raw, line)?);
    }
    Ok(())
}

#[test]
fn node_gnd_and_zero() {
    assert_eq!(node("gnd", 1).unwrap(), NodeRef::Ground);
    assert_eq!(node("0", 1).unwrap(), NodeRef::Ground);
    // `gnd` is exact lowercase; `GND` is an ordinary node name.
    assert_eq!(node("GND", 1).unwrap(), NodeRef::Named("GND".into()));
    // Device-shaped names are legal nodes (separate namespaces).
    assert_eq!(node("R1", 1).unwrap(), NodeRef::Named("R1".into()));
}

#[test]
fn node_invalid() {
    assert!(node("$", 1).is_err());
    assert!(node("-5", 1).is_err());
    assert_eq!(node("$", 2).unwrap_err().message, "invalid node name '$'");
}

#[test]
fn classify_prefixes() {
    assert_eq!(classify("R1").unwrap().0, DevicePrefix::Lin(ElementKind::R));
    assert_eq!(classify("v2").unwrap().0, DevicePrefix::Lin(ElementKind::V));
    assert_eq!(classify("I9x").unwrap().1, "9x");
    assert_eq!(classify("D1").unwrap().0, DevicePrefix::Diode);
    assert_eq!(classify("q2").unwrap().0, DevicePrefix::Bjt);
    assert_eq!(classify("S3").unwrap().0, DevicePrefix::Switch);
    assert_eq!(classify("H4").unwrap().0, DevicePrefix::Cvcs);
    assert_eq!(classify("e5").unwrap().0, DevicePrefix::Vvcs);
    assert_eq!(classify("G6").unwrap().0, DevicePrefix::Vccs);
    assert_eq!(classify("f7").unwrap().0, DevicePrefix::Cccs);
    // Flattened (T1b) instance-chain names carry `.` in the tail.
    assert_eq!(
        classify("R.x1.R1").unwrap().0,
        DevicePrefix::Lin(ElementKind::R)
    );
    assert_eq!(classify("R.x1.R1").unwrap().1, ".x1.R1");
    // `x`/`X` is an instance prefix, not a device prefix.
    assert!(classify("X1").is_none());
    assert!(classify("x1.X2").is_none());
    assert_eq!(classify("R").unwrap().1, "");
    assert!(classify("R-1").is_none());
}

#[test]
fn model_name_grammar() {
    assert!(is_valid_model_name("DM"));
    assert!(is_valid_model_name("d_1.x"));
    assert!(is_valid_model_name("x1:md"));
    assert!(!is_valid_model_name(""));
    assert!(!is_valid_model_name("A-B"));
    assert!(!is_valid_model_name("a b"));
}

#[test]
fn inst_token_and_renames() {
    // Instance tokens: `x`/`X` prefix with a non-empty plain remainder.
    assert!(is_inst_token("x1"));
    assert!(is_inst_token("X9b"));
    assert!(!is_inst_token("x"));
    assert!(!is_inst_token("x1.X2"));
    assert!(!is_inst_token("r1"));
    assert!(!is_inst_token(""));

    // The device-name rename (`translate_inst_name`); the chain is
    // never empty here (an instance always extends it).
    assert_eq!(inst_rename("R1", "x1"), "R.x1.R1");
    assert_eq!(inst_rename("X2", "x1"), "x1.X2");

    // The node rename: ground first, then the port map, then the chain.
    let map = vec![("p".to_string(), "1".to_string())];
    assert_eq!(rename_node("0", "x1", &map), "0");
    assert_eq!(rename_node("gnd", "x1", &map), "gnd");
    assert_eq!(rename_node("p", "x1", &map), "1");
    assert_eq!(rename_node("m", "x1", &map), "x1.m");
    assert_eq!(rename_node("m", "", &map), "m");
}

#[test]
fn split_token_forms() {
    assert_eq!(split_token("is"), ("is", None));
    assert_eq!(split_token("is=1e-14"), ("is", Some("1e-14")));
    assert_eq!(split_token("area="), ("area", Some("")));
    // A leading `=`: the whole token is the (invalid) name.
    assert_eq!(split_token("=5"), ("=5", None));
}

#[test]
fn level_from_value_truncation() {
    assert_eq!(level_from_value(0.4), 0);
    assert_eq!(level_from_value(1.4), 1);
    assert_eq!(level_from_value(2.5), 3);
    assert_eq!(level_from_value(-1.0), 0);
    assert_eq!(level_from_value(100.0), 1);
    assert_eq!(level_from_value(-3.0), 1);
}

#[test]
fn source_value_forms() {
    let p = no_params();
    let one = vec!["5".to_string()];
    let a = spec_source(&one, &p, 1).unwrap();
    assert_eq!(
        a,
        SourceSpec {
            value: 5.0,
            ac: None
        }
    );

    let dc = vec!["DC".to_string(), "5".to_string()];
    assert_eq!(
        spec_source(&dc, &p, 1).unwrap(),
        SourceSpec {
            value: 5.0,
            ac: None
        }
    );

    let dca = [
        "DC".to_string(),
        "5".to_string(),
        "AC".to_string(),
        "10".to_string(),
    ];
    assert_eq!(
        spec_source(&dca, &p, 1).unwrap(),
        SourceSpec {
            value: 5.0,
            ac: Some(10.0)
        }
    );

    let vca = ["5".to_string(), "AC".to_string(), "10".to_string()];
    assert_eq!(
        spec_source(&vca, &p, 1).unwrap(),
        SourceSpec {
            value: 5.0,
            ac: Some(10.0)
        }
    );

    let ac = ["AC".to_string(), "10".to_string()];
    assert_eq!(
        spec_source(&ac, &p, 1).unwrap(),
        SourceSpec {
            value: 0.0,
            ac: Some(10.0)
        }
    );
}

#[test]
fn source_value_invalid() {
    let p = no_params();
    assert!(spec_source(&["DC".into()], &p, 1).is_err());
    assert!(spec_source(&["5".into(), "10".into()], &p, 1).is_err());
    assert!(spec_source(&["5".into(), "10".into(), "20".into()], &p, 1).is_err());
    let e = spec_source(&["DC".into(), "5".into(), "AC".into()], &p, 4).unwrap_err();
    assert_eq!(
        e.message,
        "invalid source value: 'DC 5 AC' (expected '<v>', 'DC <v> [AC <v>]', or '<v> AC <v>')"
    );
    assert_eq!(e.line, Some(4));
}

#[test]
fn func_source_grouping_and_forms() {
    let p = no_params();
    // Whitespace-split tokens are regrouped by paren balance; PULSE at
    // t=0 evaluates to V1 (vsrcload.c:164-165).
    let src = ["PULSE(0 5 1n".to_string(), "1n 1n 1 1)".to_string()];
    assert_eq!(
        spec_source(&src, &p, 1).unwrap(),
        SourceSpec {
            value: 0.0,
            ac: None
        }
    );

    // SINE(0 1 1k 0 0 90) at t=0: Vo + Va*sin(90 deg) = 1.
    let sine = [
        "SINE(0".to_string(),
        "1".to_string(),
        "1k 0 0 90)".to_string(),
    ];
    assert_eq!(
        spec_source(&sine, &p, 1).unwrap(),
        SourceSpec {
            value: 1.0,
            ac: None
        }
    );

    // An explicit DC wins over the function (vsrcload.c:75-83).
    let dca = [
        "DC".to_string(),
        "5".to_string(),
        "SINE(0 1 1k)".to_string(),
    ];
    assert_eq!(
        spec_source(&dca, &p, 1).unwrap(),
        SourceSpec {
            value: 5.0,
            ac: None
        }
    );
    // AC parses alongside the function (ignored in .op).
    let sfa = [
        "SINE(0 1 1k 0 0 90)".to_string(),
        "AC".to_string(),
        "10".to_string(),
    ];
    assert_eq!(
        spec_source(&sfa, &p, 1).unwrap(),
        SourceSpec {
            value: 1.0,
            ac: Some(10.0)
        }
    );
    // SFFM/AM at t=0 with Td missing/0 -> 0 (vsrcload.c:284-287).
    let sffm = ["SFFM(0 1 1k 90 1k)".to_string()];
    assert_eq!(
        spec_source(&sffm, &p, 1).unwrap(),
        SourceSpec {
            value: 0.0,
            ac: None
        }
    );
}

#[test]
fn func_source_errors() {
    let p = no_params();
    // A bare value next to a function is ambiguous; duplicate DC/AC and
    // two functions are errors (docs: grammar).
    let e = spec_source(&["5".into(), "PULSE(0 5 1n 1n 1n 1 1)".into()], &p, 2).unwrap_err();
    assert_eq!(
            e.message,
            "invalid source value: '5 PULSE(0 5 1n 1n 1n 1 1)' (expected '<v>', 'DC <v> [AC <v>]', or '<v> AC <v>')"
        );
    assert_eq!(e.line, Some(2));
    assert!(spec_source(
        &[
            "DC".into(),
            "5".into(),
            "AC".into(),
            "1".into(),
            "DC".into(),
            "6".into()
        ],
        &p,
        1
    )
    .is_err());
    assert!(spec_source(&["PULSE(0 5)".into(), "SINE(0 1 1k)".into()], &p, 1).is_err());

    // Unknown function / too few arguments, quoted as written.
    let e = spec_source(&["TRNOISE(0 1 1k)".into()], &p, 3).unwrap_err();
    assert_eq!(e.message, "unknown source function 'TRNOISE'");
    assert_eq!(e.line, Some(3));
    let e = spec_source(&["pulse(1)".into()], &p, 3).unwrap_err();
    assert_eq!(
        e.message,
        "source function 'pulse' requires at least 2 arguments"
    );
    assert_eq!(e.line, Some(3));

    // Unbalanced parens: unterminated `(` and a stray `)`.
    let e = spec_source(&["PULSE(0".into(), "5".into()], &p, 4).unwrap_err();
    assert_eq!(
        e.message,
        "unbalanced parentheses in source value 'PULSE(0 5'"
    );
    assert_eq!(e.line, Some(4));
    let e = spec_source(&["5)".into()], &p, 4).unwrap_err();
    assert_eq!(e.message, "unbalanced parentheses in source value '5)'");
    assert_eq!(e.line, Some(4));
}

#[test]
fn multiplier_token() {
    assert!(is_multiplier("m=2"));
    assert!(is_multiplier("M=3"));
    assert!(!is_multiplier("5m"));
    assert!(!is_multiplier("5"));
    // R12: multi-byte characters must not panic the prefix check —
    // `µ` (U+00B5) starts at byte 1, so `token[..2]` is not a char
    // boundary for "1µ".
    assert!(!is_multiplier("1µ"));
    assert!(!is_multiplier("µ2"));
    assert!(is_multiplier("m=µ"));
    assert!(!is_multiplier("mµ"));
    assert!(!is_multiplier("m"));
}

#[test]
fn value_expression_token() {
    assert!(value_expression_start("VALUE={x}"));
    assert!(value_expression_start("value=1"));
    assert!(value_expression_start("Value={a+b}"));
    assert!(!value_expression_start("value"));
    assert!(!value_expression_start("valu"));
    assert!(!value_expression_start("1value={x}"));
    // R12: `VALUE=µ` still matches the prefix (the expression body
    // fails later, not the check), and no panic when a multi-byte
    // character straddles byte 6 (`µ` occupies bytes 5–6 of `valueµx`).
    assert!(value_expression_start("value=µ"));
    assert!(!value_expression_start("valueµx"));
}

fn tokens_of(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_string).collect()
}

#[test]
fn param_line_valid_forms() {
    let mut p = HashMap::new();
    parse_param_line(&tokens_of("Rv=1k Cx=10n"), 2, &mut p).unwrap();
    assert_eq!(p.len(), 2);
    assert_eq!(p["Rv"], 1e3);
    assert_eq!(p["Cx"], 10e-9);

    // `;`-separated pairs (the `;` may be its own token or glued).
    let mut p = HashMap::new();
    parse_param_line(&tokens_of("a=1 ; b=2 ; c=3"), 2, &mut p).unwrap();
    assert_eq!(p.len(), 3);
    assert_eq!(p["b"], 2.0);
    let mut p = HashMap::new();
    parse_param_line(&["a=1;b=2;c=3".to_string()], 2, &mut p).unwrap();
    assert_eq!(p.len(), 3);
    assert_eq!(p["c"], 3.0);

    // Detached form: `name = value`.
    let mut p = HashMap::new();
    parse_param_line(&tokens_of("a = 5"), 2, &mut p).unwrap();
    assert_eq!(p["a"], 5.0);

    // Last definition wins (silent redefinition, C-faithful).
    let mut p = HashMap::new();
    parse_param_line(&tokens_of("a=1 a=2"), 2, &mut p).unwrap();
    assert_eq!(p["a"], 2.0);
}

#[test]
fn param_line_errors() {
    let mut p = HashMap::new();
    // Malformed (no value): the whole line, quoted with the keyword.
    let e = parse_param_line(&tokens_of("Rv"), 3, &mut p).unwrap_err();
    assert_eq!(e.message, "invalid .param line: '.param Rv'");
    assert_eq!(e.line, Some(3));

    // Bad parameter name (digit start).
    let e = parse_param_line(&tokens_of("1Rv=5"), 3, &mut p).unwrap_err();
    assert_eq!(e.message, "invalid parameter name '1Rv'");
    assert_eq!(e.line, Some(3));

    // Bad value.
    let e = parse_param_line(&tokens_of("Rv=abc"), 3, &mut p).unwrap_err();
    assert_eq!(e.message, "invalid value 'abc'");
    assert_eq!(e.line, Some(3));

    // Empty line.
    let e = parse_param_line(&[], 3, &mut p).unwrap_err();
    assert_eq!(e.message, "invalid .param line: '.param'");
    assert_eq!(e.line, Some(3));

    // Nothing was inserted on the failed lines.
    assert!(p.is_empty());
}
