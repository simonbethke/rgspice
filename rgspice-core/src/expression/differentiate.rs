use super::ast::Node;

/// Derivative of a two-argument power node, C-exact
/// (`inpptree.c:PTdifferentiate`, see the `differentiate` doc for the
/// per-node variants):
///
/// - constant exponent `e` → `e · <const_exp_fn>(a, e−1) · D(a)`;
/// - constant base (only when `const_base`, i.e. not for PTF_PWR) →
///   `<general_fn>(a, b) · D(b) · LOG(ABS(a))`;
/// - else general → `<general_fn>(a, b) · (b·D(a)/a + D(b)·LOG(ABS(a)))`.
fn differentiate_pow(
    a: &Node,
    b: &Node,
    var: &DiffVar,
    const_exp_fn: &str,
    general_fn: &str,
    const_base: bool,
) -> Node {
    use Node::*;
    let da = differentiate(a, var);
    let db = differentiate(b, var);
    let logabs = || Func {
        name: "LOG".into(),
        args: vec![Func {
            name: "ABS".into(),
            args: vec![a.clone()],
        }],
    };
    if let Const(e) = b {
        return Times(
            Box::new(Times(
                Box::new(Const(*e)),
                Box::new(Func {
                    name: const_exp_fn.into(),
                    args: vec![a.clone(), Const(e - 1.0)],
                }),
            )),
            Box::new(da),
        );
    }
    if const_base && matches!(a, Const(_)) {
        return Times(
            Box::new(Func {
                name: general_fn.into(),
                args: vec![a.clone(), b.clone()],
            }),
            Box::new(Times(Box::new(db), Box::new(logabs()))),
        );
    }
    Times(
        Box::new(Func {
            name: general_fn.into(),
            args: vec![a.clone(), b.clone()],
        }),
        Box::new(Plus(
            Box::new(Times(
                Box::new(b.clone()),
                Box::new(Div(Box::new(da), Box::new(a.clone()))),
            )),
            Box::new(Times(Box::new(db), Box::new(logabs()))),
        )),
    )
}

/// Analytic derivative of `n` with respect to a distinguished variable,
/// following `inpptree.c:PTdifferentiate` (`:259-760`):
///
/// - constants → 0; `V(n)` of the distinguished node → 1, else 0;
/// - product/quotient rules (`:286-305`);
/// - power nodes (`differentiate_pow`, C-exact):
///   - `^` (PT_POWER, `:335-368`): const exp → `b·PWR(a,b−1)·D(a)`;
///     const base → `POW(a,b)·D(b)·LOG(ABS(a))`; general
///     `POW(a,b)·(b·D(a)/a + D(b)·LOG(ABS(a)))`;
///   - `pow` (PTF_POW, `:647-672`): same three cases, const exp uses
///     PWR;
///   - `PWR`/`PWRS` (PTF_PWR, `:714-732`): const exp → `b·POW(a,b−1)·D(a)`
///     (**no const-base case**); general uses PWR;
/// - SQRT → `D(u)/(2·sqrt(u))` (`:489`); TANH → `1 − tanh²` (`:508`);
/// - comparisons → 0 (`:528-548`); ternary/IF keep the condition and
///   differentiate both branches (`:374-393`, `:1623` contract).
pub fn differentiate(n: &Node, var: &DiffVar) -> Node {
    use Node::*;
    match n {
        Const(_) => Const(0.0),
        Param(_) => Const(0.0),
        V1(name) => {
            if matches!(var, DiffVar::Node(n) if n == name) {
                Const(1.0)
            } else {
                Const(0.0)
            }
        }
        V2(a, b) => {
            let d = |x: &String| -> Node {
                if matches!(var, DiffVar::Node(v) if v == x) {
                    Const(1.0)
                } else {
                    Const(0.0)
                }
            };
            Plus(Box::new(d(a)), Box::new(Neg(Box::new(d(b)))))
        }
        Neg(a) => Neg(Box::new(differentiate(a, var))),
        Plus(a, b) => Plus(
            Box::new(differentiate(a, var)),
            Box::new(differentiate(b, var)),
        ),
        Minus(a, b) => Minus(
            Box::new(differentiate(a, var)),
            Box::new(differentiate(b, var)),
        ),
        Times(a, b) => {
            // d(a·b) = D(a)·b + D(b)·a
            Plus(
                Box::new(Times(Box::new(differentiate(a, var)), b.clone())),
                Box::new(Times(a.clone(), Box::new(differentiate(b, var)))),
            )
        }
        Div(a, b) => {
            // (D(a)·b − D(b)·a) / b²
            let da = differentiate(a, var);
            let db = differentiate(b, var);
            Div(
                Box::new(Minus(
                    Box::new(Times(Box::new(da), b.clone())),
                    Box::new(Times(a.clone(), Box::new(db))),
                )),
                Box::new(Times(b.clone(), b.clone())),
            )
        }
        // `^`: PT_POWER rules, const exp via PWR (inpptree.c:335-368)
        Pow(a, b) => differentiate_pow(a, b, var, "PWR", "POW", true),
        Cmp { .. } => Const(0.0),
        // ternary/IF: keep the condition, differentiate both branches
        // (inpptree.c:374-393)
        Tern { c, t, e } => Tern {
            c: c.clone(),
            t: Box::new(differentiate(t, var)),
            e: Box::new(differentiate(e, var)),
        },
        If { c, t, e } => If {
            c: c.clone(),
            t: Box::new(differentiate(t, var)),
            e: Box::new(differentiate(e, var)),
        },
        Func { name, args } => {
            // two-argument power functions: C-exact power rules
            if args.len() == 2 {
                return match name.as_str() {
                    // `pow`: const exp via PWR, const base case exists
                    "POW" => differentiate_pow(&args[0], &args[1], var, "PWR", "POW", true),
                    // `pwr` (builtin PTpwr): const exp via POW, no const-base case
                    "PWR" => differentiate_pow(&args[0], &args[1], var, "POW", "PWR", false),
                    // `pwrs`: the deck's `.func pwrs(x,a){sgn(x)*pow(x,a)}` is inlined and
                    // differentiated as the product; D(sgn)=0, so D(pwrs) = sgn(a)·D(pow(a,b)).
                    // The inner D(pow) uses the POW rule (const exp via signed PWR), which is
                    // nonzero for a negative base — matching C's `PTF_POW` const-exp rule.
                    "PWRS" => Times(
                        Box::new(Func {
                            name: "SGN".into(),
                            args: vec![args[0].clone()],
                        }),
                        Box::new(differentiate_pow(
                            &args[0], &args[1], var, "PWR", "POW", true,
                        )),
                    ),
                    _ => Const(0.0),
                };
            }
            // single-argument functions: chain rule D(f(u)) = f'(u)·D(u)
            let dargs: Vec<Node> = args.iter().map(|a| differentiate(a, var)).collect();
            let du = if args.len() == 1 {
                dargs[0].clone()
            } else {
                Const(0.0)
            };
            let fprime: Option<Node> = match name.as_str() {
                "EXP" => Some(Func {
                    name: "EXP".into(),
                    args: vec![args[0].clone()],
                }),
                "LOG" | "LN" => Some(Div(Box::new(Const(1.0)), Box::new(args[0].clone()))),
                "LOG10" => Some(Div(
                    Box::new(Const(1.0)),
                    Box::new(Times(
                        Box::new(args[0].clone()),
                        Box::new(Func {
                            name: "LOG".into(),
                            args: vec![Const(10.0)],
                        }),
                    )),
                )),
                "SQRT" => Some(Div(
                    Box::new(Const(0.5)),
                    Box::new(Func {
                        name: "SQRT".into(),
                        args: vec![args[0].clone()],
                    }),
                )),
                "TANH" => Some(Minus(
                    Box::new(Const(1.0)),
                    Box::new(Times(
                        Box::new(Func {
                            name: "TANH".into(),
                            args: vec![args[0].clone()],
                        }),
                        Box::new(Func {
                            name: "TANH".into(),
                            args: vec![args[0].clone()],
                        }),
                    )),
                )),
                "SGN" => Some(Const(0.0)),
                "ABS" => Some(Func {
                    name: "SGN".into(),
                    args: vec![args[0].clone()],
                }),
                "ATAN" => Some(Div(
                    Box::new(Const(1.0)),
                    Box::new(Plus(
                        Box::new(Const(1.0)),
                        Box::new(Times(Box::new(args[0].clone()), Box::new(args[0].clone()))),
                    )),
                )),
                "URAMP" => Some(Func {
                    name: "USTEP".into(),
                    args: vec![args[0].clone()],
                }),
                _ => None,
            };
            match fprime {
                Some(fp) => Times(Box::new(fp), Box::new(du)),
                None => Const(0.0),
            }
        }
    }
}

/// The variable a derivative is taken with respect to.
#[derive(Debug, Clone, PartialEq)]
pub enum DiffVar {
    /// Node voltage `v(n)`.
    Node(String),
}

/// Collect every node name referenced by `V(n)` / `V(n1,n2)` leaves in
/// `n`, in first-appearance order, without duplicates (the Newton
/// Jacobian cache precomputes derivatives only for these nodes).
pub fn collect_node_refs(n: &Node, out: &mut Vec<String>) {
    let push = |name: &str, out: &mut Vec<String>| {
        if !out.iter().any(|s| s == name) {
            out.push(name.to_string());
        }
    };
    match n {
        Node::Const(_) | Node::Param(_) => {}
        Node::V1(a) => push(a, out),
        Node::V2(a, b) => {
            push(a, out);
            push(b, out);
        }
        Node::Neg(a) => collect_node_refs(a, out),
        Node::Plus(a, b) | Node::Minus(a, b) | Node::Times(a, b) | Node::Div(a, b) => {
            collect_node_refs(a, out);
            collect_node_refs(b, out);
        }
        Node::Pow(a, b) => {
            collect_node_refs(a, out);
            collect_node_refs(b, out);
        }
        Node::Cmp { a, b, .. } => {
            collect_node_refs(a, out);
            collect_node_refs(b, out);
        }
        Node::Tern { c, t, e } | Node::If { c, t, e } => {
            collect_node_refs(c, out);
            collect_node_refs(t, out);
            collect_node_refs(e, out);
        }
        Node::Func { args, .. } => {
            for a in args {
                collect_node_refs(a, out);
            }
        }
    }
}
