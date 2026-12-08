use std::collections::HashMap;

use super::*;

fn p(src: &str) -> Node {
    parse(src).unwrap_or_else(|e| panic!("parse {:?}: {}", src, e))
}

#[test]
fn collect_node_refs_first_appearance_dedup() {
    let n = p("V(a,b) + PWR(V(b,0), 2) * V(c,b) - V(a,0)");
    let mut out = Vec::new();
    collect_node_refs(&n, &mut out);
    // `0` is collected as a leaf name; the caller filters it out
    // (no external index).
    assert_eq!(out, vec!["a", "b", "0", "c"]);

    let mut none = Vec::new();
    collect_node_refs(&p("2 + 3 * MU"), &mut none);
    assert!(none.is_empty());
}

#[test]
fn collect_node_refs_traverses_cond_and_branches() {
    let n = p("V(x,0) > V(y,0) ? V(z,0) : V(w,0)");
    let mut out = Vec::new();
    collect_node_refs(&n, &mut out);
    assert_eq!(out, vec!["x", "0", "y", "z", "w"]);
}

fn eval_src(src: &str, params: &[(&str, f64)]) -> f64 {
    let n = parse(src).expect("parse");
    let map: HashMap<String, f64> = params.iter().map(|(k, v)| (k.to_string(), *v)).collect();
    let env = Env {
        params: &map,
        voltages: &|_: &str| Ok(0.0),
    };
    eval(&n, &env).expect("eval")
}

#[test]
fn precedence_matches_c_grammar() {
    // ternary loosest: 1 + 1 ? 2 : 3 → (1+1) != 0 → 2
    assert_eq!(eval_src("1 + 1 ? 2 : 3", &[]), 2.0);
    // comparison binds tighter than ==: 2 > 1 == 1 → (2>1)==1 → 1
    assert_eq!(eval_src("2 > 1 == 1", &[]), 1.0);
    // unary binds tighter than *: -2 * 3 → (-2)*3 = -6
    assert_eq!(eval_src("-2 * 3", &[]), -6.0);
    // ^ binds tighter than unary: -2 ** 2 → -(2**2) = -4
    assert_eq!(eval_src("-2 ** 2", &[]), -4.0);
    // ** lexes as ^
    assert_eq!(eval_src("2 ** 3", &[]), 8.0);
    // ^ left-assoc: 2^3^2 → (2^3)^2 = 64
    assert_eq!(eval_src("2 ^ 3 ^ 2", &[]), 64.0);
}

#[test]
fn pt_functions() {
    assert_eq!(eval_src("LOG(1)", &[]), 0.0);
    assert_eq!(eval_src("LN(1)", &[]), 0.0);
    // LOG(0) → −1e99, LOG(-1) → HUGE → error
    assert_eq!(eval_src("LOG(0)", &[]), NEG_INF);
    let e = parse("LOG(-1)").unwrap();
    let map: HashMap<String, f64> = HashMap::new();
    let env = Env {
        params: &map,
        voltages: &|_: &str| Ok(0.0),
    };
    assert!(eval(&e, &env).is_err());
    // SQRT(-1) → error
    let e = parse("SQRT(-1)").unwrap();
    assert!(eval(&e, &env).is_err());
    // EXP clamp
    assert_eq!(eval_src("EXP(300)", &[]), 1e99);
    // USTEP(0) = 0.5
    assert_eq!(eval_src("USTEP(0)", &[]), 0.5);
    assert_eq!(eval_src("URAMP(-3)", &[]), 0.0);
    assert_eq!(eval_src("URAMP(3)", &[]), 3.0);
    // PWR signed: PTpwr(a<0) = −pow(−a, b) (ptfuncs.c:131-132)
    assert_eq!(eval_src("PWR(-2, 2)", &[]), -4.0);
    assert_eq!(eval_src("PWR(-2, 3)", &[]), -8.0);
    // PWRS (contract divergence: no compat NaN path)
    assert_eq!(eval_src("PWRS(-2, 2)", &[]), -4.0);
    assert_eq!(eval_src("PWRS(-2, 3)", &[]), -8.0);
}

#[test]
fn power_semantics() {
    // `^`/`**` are PTpowerH (non-compat): a ≥ 0 → plain pow
    assert_eq!(eval_src("0 ** 0", &[]), 1.0);
    // 0^(-1) = ∞ → out-of-range error at the call site
    let n = p("0 ** -1");
    let map: HashMap<String, f64> = HashMap::new();
    let env = Env {
        params: &map,
        voltages: &|_: &str| Ok(0.0),
    };
    let e = eval(&n, &env).unwrap_err();
    assert_eq!(e.msg, "inf out of range for '^'");
    // negative base, quasi-integer exponent → rounds
    assert_eq!(eval_src("(-2) ** 3", &[]), -8.0);
    // negative base, non-integer exponent → 0
    assert_eq!(eval_src("(-2) ** 2.5", &[]), 0.0);
    // `pow` is PTpower: 0^x → 0 even for x<0
    assert_eq!(eval_src("pow(0, -1)", &[]), 0.0);
    assert_eq!(eval_src("pow(2, 3)", &[]), 8.0);
    // PWR/PWRS: signed power (PTpwr)
    assert_eq!(eval_src("PWR(-2, 3)", &[]), -8.0);
}

#[test]
fn constants_and_numeric_nodes() {
    // constants are case-insensitive and shadow parameters
    let n = p("pi + e");
    let mut map = HashMap::new();
    map.insert("pi".to_string(), 99.0);
    let env = Env {
        params: &map,
        voltages: &|_: &str| Ok(0.0),
    };
    assert_eq!(
        eval(&n, &env).unwrap(),
        std::f64::consts::PI + std::f64::consts::E
    );
    assert_eq!(eval_src("PI", &[]), std::f64::consts::PI);
    // numeric node names inside V(...) round-trip exactly
    let n = p("V(7, 0)");
    let map: HashMap<String, f64> = HashMap::new();
    let env = Env {
        params: &map,
        voltages: &|name: &str| match name {
            "7" => Ok(5.0),
            "0" => Ok(1.0),
            other => Err(ExpressionError {
                msg: format!("unknown node '{}' in expression", other),
            }),
        },
    };
    assert_eq!(eval(&n, &env).unwrap(), 4.0);
    // dotted (chain-qualified) node names are a single token
    // (`x1.e`, C `inpptree.c:1544`/`:1561` capture)
    let n = p("1 + V(x1.e, x1.k)");
    let env = Env {
        params: &map,
        voltages: &|name: &str| match name {
            "x1.e" => Ok(20.0),
            "x1.k" => Ok(2.0),
            other => Err(ExpressionError {
                msg: format!("unknown node '{}' in expression", other),
            }),
        },
    };
    assert_eq!(eval(&n, &env).unwrap(), 19.0);
    // braces inside expr are transparent
    assert_eq!(eval_src("{KG1} * 2", &[("KG1", 3.0)]), 6.0);
}

#[test]
fn ternary_and_if() {
    assert_eq!(eval_src("0 ? 1 : 2", &[]), 2.0);
    assert_eq!(eval_src("1 ? 1 : 2", &[]), 1.0);
    // IF only evaluates the taken branch (untaken branch may be HUGE)
    assert_eq!(eval_src("IF(1, 5, LOG(-1))", &[]), 5.0);
    assert_eq!(eval_src("IF(0, LOG(-1), 5)", &[]), 5.0);
    // ternary too
    assert_eq!(eval_src("1 ? 5 : LOG(-1)", &[]), 5.0);
}

#[test]
fn comparisons() {
    assert_eq!(eval_src("2 > 1", &[]), 1.0);
    assert_eq!(eval_src("1 > 2", &[]), 0.0);
    assert_eq!(eval_src("2 <= 2", &[]), 1.0);
    assert_eq!(eval_src("2 == 2", &[]), 1.0);
    assert_eq!(eval_src("2 != 2", &[]), 0.0);
}

#[test]
fn params_and_voltages() {
    let n = p("10 * KG1 + V(a, b)");
    let mut map = HashMap::new();
    map.insert("KG1".to_string(), 2.5);
    let env = Env {
        params: &map,
        voltages: &|name: &str| match name {
            "a" => Ok(3.0),
            "b" => Ok(1.0),
            other => Err(ExpressionError {
                msg: format!("unknown node '{}' in expression", other),
            }),
        },
    };
    // 10·2.5 + (3 − 1) = 27
    assert_eq!(eval(&n, &env).unwrap(), 27.0);
    // unknown parameter
    let n = parse("X1").unwrap();
    let env2 = Env {
        params: &map,
        voltages: &|_: &str| Ok(0.0),
    };
    let e = eval(&n, &env2).unwrap_err();
    assert_eq!(e.msg, "unknown parameter 'X1' in expression");
    // unknown node
    let n = parse("V(no)").unwrap();
    let env3 = Env {
        params: &map,
        voltages: &|name: &str| {
            Err(ExpressionError {
                msg: format!("unknown node '{}' in expression", name),
            })
        },
    };
    let e = eval(&n, &env3).unwrap_err();
    assert_eq!(e.msg, "unknown node 'no' in expression");
}

#[test]
fn builtin_expression_params() {
    // R6 built-ins (docs "R6 — built-in expression parameters"): the
    // LTspice defaults resolve on a scope miss, case-insensitively.
    assert_eq!(eval_src("gmin", &[]), 1e-12);
    assert_eq!(eval_src("GMIN", &[]), 1e-12);
    assert_eq!(eval_src("temp", &[]), 27.0);
    assert_eq!(eval_src("TIME", &[]), 0.0);
    assert_eq!(eval_src("tnom", &[]), 27.0);
    // The pot body shape mixes a scope parameter with the built-in.
    assert_eq!(
        eval_src("(Val+gmin)/100", &[("Val", 50.0)]),
        (50.0 + 1e-12) / 100.0
    );
    // A scope-map entry wins over the built-in ...
    let mut map = HashMap::new();
    map.insert("gmin".to_string(), 5.0);
    let env = Env {
        params: &map,
        voltages: &|_: &str| Ok(0.0),
    };
    let n = parse("gmin * 2").unwrap();
    assert_eq!(eval(&n, &env).unwrap(), 10.0);
    // ... and unknown names keep the unknown-parameter wording.
    let e = eval(&parse("zz").unwrap(), &env).unwrap_err();
    assert_eq!(e.msg, "unknown parameter 'zz' in expression");
}

#[test]
fn errors() {
    assert!(parse("").is_err());
    assert!(parse("1 +").is_err());
    assert!(parse("(1 + 2").is_err());
    assert!(parse("1 + 2)").is_err());
    let e = parse("FOO(1)").unwrap();
    let map: HashMap<String, f64> = HashMap::new();
    let env = Env {
        params: &map,
        voltages: &|_: &str| Ok(0.0),
    };
    let e = eval(&e, &env).unwrap_err();
    assert_eq!(e.msg, "unknown function 'FOO' in expression");
}

#[test]
fn derivatives() {
    // d/dv(a) of 10*v(a) → 10
    let n = p("10 * V(a)");
    let d = differentiate(&n, &DiffVar::Node("a".into()));
    // evaluate the derivative at v(a)=2, v(b)=0
    let map: HashMap<String, f64> = HashMap::new();
    let env = Env {
        params: &map,
        voltages: &|name: &str| match name {
            "a" => Ok(2.0),
            _ => Ok(0.0),
        },
    };
    assert_eq!(eval(&d, &env).unwrap(), 10.0);
    // d/dv(a) of V(a)/V(b) → 1/v(b)
    let n = p("V(a) / V(b)");
    let d = differentiate(&n, &DiffVar::Node("a".into()));
    let env = Env {
        params: &map,
        voltages: &|name: &str| match name {
            "b" => Ok(4.0),
            _ => Ok(0.0),
        },
    };
    assert_eq!(eval(&d, &env).unwrap(), 0.25);
    // d/dv(a) of v(a)^2 → 2·v(a)
    let n = p("V(a) ^ 2");
    let d = differentiate(&n, &DiffVar::Node("a".into()));
    let env = Env {
        params: &map,
        voltages: &|_: &str| Ok(3.0),
    };
    assert_eq!(eval(&d, &env).unwrap(), 6.0);
    // d/dv(a) of LOG(V(a)) → 1/v(a)
    let n = p("LOG(V(a))");
    let d = differentiate(&n, &DiffVar::Node("a".into()));
    let env = Env {
        params: &map,
        voltages: &|_: &str| Ok(2.0),
    };
    assert_eq!(eval(&d, &env).unwrap(), 0.5);
    // comparison derivative → 0
    let n = p("V(a) > 1 ? 2 : 3");
    let d = differentiate(&n, &DiffVar::Node("a".into()));
    let env = Env {
        params: &map,
        voltages: &|_: &str| Ok(5.0),
    };
    assert_eq!(eval(&d, &env).unwrap(), 0.0);
    // general `^` rule: d/da of V(a)^V(b) = POW(a,b)·(b·D(a)/a + …)
    // at a=2, b=3 → 8·(3·1/2) = 12
    let n = p("V(a) ^ V(b)");
    let d = differentiate(&n, &DiffVar::Node("a".into()));
    let env = Env {
        params: &map,
        voltages: &|name: &str| match name {
            "a" => Ok(2.0),
            "b" => Ok(3.0),
            _ => Ok(0.0),
        },
    };
    assert_eq!(eval(&d, &env).unwrap(), 12.0);
    // `PWR` const-exp rule uses POW: d/da of PWR(V(a),2) at a=3
    // → 2·POW(3,1)·1 = 6
    let n = p("PWR(V(a), 2)");
    let d = differentiate(&n, &DiffVar::Node("a".into()));
    let env = Env {
        params: &map,
        voltages: &|_: &str| Ok(3.0),
    };
    assert_eq!(eval(&d, &env).unwrap(), 6.0);
    // ternary keeps the condition and differentiates both branches
    // (inpptree.c:374-393): d/da of (V(a)>1 ? V(a) : 3) at a=5 → 1
    let n = p("V(a) > 1 ? V(a) : 3");
    let d = differentiate(&n, &DiffVar::Node("a".into()));
    let env = Env {
        params: &map,
        voltages: &|_: &str| Ok(5.0),
    };
    assert_eq!(eval(&d, &env).unwrap(), 1.0);
}
