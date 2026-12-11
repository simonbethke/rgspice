use std::collections::HashMap;

use super::ast::Node;
use super::funcs::{
    check_range, cmp0, pt_abs, pt_atan, pt_divide, pt_exp, pt_log, pt_log10, pt_power, pt_power_h,
    pt_pwr, pt_sgn, pt_sqrt, pt_tanh, pt_uramp, ustep,
};
use super::{error, ExpressionError};

/// Resolution context for evaluating a parsed node.
pub struct Env<'a> {
    /// Parameter lookup: name (case-insensitive, matched here by the caller
    /// through the map it builds) → value.
    pub params: &'a HashMap<String, f64>,
    /// Node voltage lookup by node name.
    pub voltages: &'a dyn Fn(&str) -> Result<f64, ExpressionError>,
}

/// Built-in expression parameters (see `netlist-subset.md`):
/// LTspice-compat defaults that resolve on a scope
/// miss, case-insensitively. A user `.param`, instance value, or formal
/// default of the same name wins — callers check the scope map first. Not
/// applied at plain value positions (stage-1 `value_with_params`).
pub(crate) fn builtin_param(name: &str) -> Option<f64> {
    match name.to_ascii_lowercase().as_str() {
        "gmin" => Some(1e-12),
        "temp" => Some(27.0),
        "time" => Some(0.0),
        "tnom" => Some(27.0),
        _ => None,
    }
}

/// Evaluate a parsed node. Node voltages and parameters come from `env`.
/// Function and binary-operator results are checked for HUGE/NaN at the
/// call site (contract); ternary/`IF` evaluates only the taken branch and
/// has no result check of its own.
pub fn eval(n: &Node, env: &Env<'_>) -> Result<f64, ExpressionError> {
    eval_inner(n, env)
}

fn eval_inner(n: &Node, env: &Env<'_>) -> Result<f64, ExpressionError> {
    Ok(match n {
        Node::Const(c) => *c,
        Node::Param(name) => match env.params.get(name) {
            Some(v) => *v,
            None => builtin_param(name).ok_or_else(|| ExpressionError {
                msg: format!("unknown parameter '{}' in expression", name),
            })?,
        },
        Node::V1(node) => (env.voltages)(node)?,
        Node::V2(a, b) => (env.voltages)(a)? - (env.voltages)(b)?,
        Node::Neg(a) => -eval_inner(a, env)?,
        Node::Plus(a, b) => check_range(eval_inner(a, env)? + eval_inner(b, env)?, "+")?,
        Node::Minus(a, b) => check_range(eval_inner(a, env)? - eval_inner(b, env)?, "-")?,
        Node::Times(a, b) => check_range(eval_inner(a, env)? * eval_inner(b, env)?, "*")?,
        Node::Div(a, b) => check_range(pt_divide(eval_inner(a, env)?, eval_inner(b, env)?), "/")?,
        // `^`/`**`: PTpowerH (non-compat), not PTpower
        Node::Pow(a, b) => check_range(pt_power_h(eval_inner(a, env)?, eval_inner(b, env)?), "^")?,
        Node::Cmp { op, a, b } => cmp0(*op, eval_inner(a, env)? - eval_inner(b, env)?),
        Node::Tern { c, t, e } => {
            if eval_inner(c, env)? != 0.0 {
                eval_inner(t, env)?
            } else {
                eval_inner(e, env)?
            }
        }
        Node::If { c, t, e } => {
            if eval_inner(c, env)? != 0.0 {
                eval_inner(t, env)?
            } else {
                eval_inner(e, env)?
            }
        }
        Node::Func { name, args } => {
            let arg = |i: usize| -> Result<f64, ExpressionError> { eval_inner(&args[i], env) };
            let v = match name.as_str() {
                "EXP" => {
                    if args.len() != 1 {
                        return error("EXP takes 1 argument".into());
                    }
                    pt_exp(arg(0)?)
                }
                "LOG" => {
                    if args.len() != 1 {
                        return error("LOG takes 1 argument".into());
                    }
                    pt_log(arg(0)?)
                }
                "LN" => {
                    if args.len() != 1 {
                        return error("LN takes 1 argument".into());
                    }
                    pt_log(arg(0)?)
                }
                "LOG10" => {
                    if args.len() != 1 {
                        return error("LOG10 takes 1 argument".into());
                    }
                    pt_log10(arg(0)?)
                }
                "SQRT" => {
                    if args.len() != 1 {
                        return error("SQRT takes 1 argument".into());
                    }
                    pt_sqrt(arg(0)?)
                }
                "PWR" => {
                    if args.len() != 2 {
                        return error("PWR takes 2 arguments".into());
                    }
                    pt_pwr(arg(0)?, arg(1)?)
                }
                "PWRS" => {
                    if args.len() != 2 {
                        return error("PWRS takes 2 arguments".into());
                    }
                    // TEMPORARY R24 root-cause experiment (revert after):
                    // replicate the C deck's `.func pwrs(x,a){sgn(x)*pow(x,a)}`
                    // (sgn·PTpower, 0 for a negative base with a non-quasi-
                    // integer exponent) to test whether the pwrs-semantics
                    // divergence causes the stiff-trial Newton blow-up.
                    pt_sgn(arg(0)?) * pt_power(arg(0)?, arg(1)?)
                }
                "POW" => {
                    if args.len() != 2 {
                        return error("pow takes 2 arguments".into());
                    }
                    // PTpower: 0^x → 0, negative base needs quasi-integer
                    // exponent (ptfuncs.c:68-88)
                    pt_power(arg(0)?, arg(1)?)
                }
                "SGN" => {
                    if args.len() != 1 {
                        return error("SGN takes 1 argument".into());
                    }
                    pt_sgn(arg(0)?)
                }
                "ATAN" => {
                    if args.len() != 1 {
                        return error("ATAN takes 1 argument".into());
                    }
                    pt_atan(arg(0)?)
                }
                "ABS" => {
                    if args.len() != 1 {
                        return error("ABS takes 1 argument".into());
                    }
                    pt_abs(arg(0)?)
                }
                "TANH" => {
                    if args.len() != 1 {
                        return error("TANH takes 1 argument".into());
                    }
                    pt_tanh(arg(0)?)
                }
                "URAMP" => {
                    if args.len() != 1 {
                        return error("URAMP takes 1 argument".into());
                    }
                    pt_uramp(arg(0)?)
                }
                "USTEP" => {
                    if args.len() != 1 {
                        return error("USTEP takes 1 argument".into());
                    }
                    ustep(arg(0)?)
                }
                other => {
                    return Err(ExpressionError {
                        msg: format!("unknown function '{}' in expression", other),
                    })
                }
            };
            check_range(v, name)?
        }
    })
}
