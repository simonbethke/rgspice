//! Expression parameters, `{param}` substitution, `VALUE={expr}` sources.

use super::common::{close, expect_err, nl, waveform_value};
use crate::simulate;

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
