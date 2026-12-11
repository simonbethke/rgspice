//! `.options` parsing and defaults. Keys, types and defaults are
//! normative in `docs/netlist-subset.md`, C-verified.
//! A bare defined parameter name as an option value is
//! substituted before the option's own numeric grammar validates it.

use std::collections::HashMap;

use crate::error::{Error, Result};
use crate::value::{brace_param, is_param_name};

/// The `.tran` integration method (`CKTintegrateMethod`,
/// `docs/netlist-subset.md`, "S3 — `.options` additions").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Method {
    /// Trapezoidal (default; C `cktinit.c:62`).
    #[default]
    Trap,
    /// BDF corrector (R20; `.options method=gear`).
    Gear,
}

/// Options accepted by the parser, with ngspice defaults.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    /// Temperature (K), default 300.15; stored for the nonlinear models.
    pub temp: f64,
    /// Nominal temperature for TC (K), default 300.15; stored.
    pub tnom: f64,
    /// Relative tolerance, default 1e-3; stored, used by the nonlinear
    /// Newton test.
    pub reltol: f64,
    /// Absolute tolerance, default 1e-12; stored, used by the nonlinear
    /// Newton test.
    pub abstol: f64,
    /// Node-voltage tolerance, default 1e-6; stored.
    pub vntol: f64,
    /// Charge tolerance, default 1e-14; used by the truncation control of
    /// the `.tran` step size.
    pub chgtol: f64,
    /// Transient tolerance, default 7.0; overestimation factor of the
    /// truncation control of the `.tran` step size.
    pub trtol: f64,
    /// Gmin (S), default 1e-12; stored for the nonlinear solver.
    pub gmin: f64,
    /// Gshunt (S), default 0; stored for the nonlinear solver.
    pub gshunt: f64,
    /// Gmin steps, default 1; stored for the nonlinear solver.
    pub gminsteps: i32,
    /// Gmin stepping factor, default 10; stored for the nonlinear solver.
    pub gminfactor: f64,
    /// Newton iteration limit, default 100; used by the nonlinear solver
    /// as `NIiter`
    /// `maxIter` (plain pass) and as `iterlim` of the final ladder pass.
    pub itl1: i32,
    /// Iteration limit of the ladder `NIiter` calls (`dcTrcvMaxIter`),
    /// default 100; used by the nonlinear convergence ladders.
    pub itl2: i32,
    /// Transient Newton iteration limit (`tranMaxIter`), default 100;
    /// used by the `.tran` step solve.
    pub itl4: i32,
    /// Maximum integration order (`maxord`), default 2; clamped to [1, 6]
    /// with a warning (see `docs/netlist-subset.md`, "S3 — `.options`
    /// additions").
    pub max_ord: i32,
    /// `.tran` integration method (`method`), default trap (R20).
    pub method: Method,
    /// Trapezoidal damping coefficient (`xmu`), default 0.5; the order-2
    /// trap coefficients become the theta method
    /// `q_k − q_{k−1} = h·[(1−xmu)·i_k + xmu·i_{k−1}]`
    /// (`nicomcof.c:42-45`): 0.5 = trapezoid, 0 = backward Euler, and
    /// `<0.5` damps the stiff modes the non-dissipative trapezoid
    /// preserves (R20). Values `>= 1` are rejected — they would divide
    /// by zero in the coefficient formula.
    pub xmu: f64,
    /// Number of source-stepping steps, default 1 (alias key `itl6`);
    /// used by the nonlinear source ladders.
    pub srcsteps: i32,
    /// Go directly to gmin stepping, default off; stored for the
    /// nonlinear solver.
    pub noopiter: bool,
    /// LU singularity threshold (pivot below this is rejected),
    /// default 1e-13; **used in the linear path**.
    pub pivtol: f64,
    /// Minimum acceptable pivot ratio (KLU's acceptable-pivoting
    /// heuristic); stored, unused by the linear path's
    /// full-column-pivoting LU.
    /// Default 1e-3.
    pub pivrel: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            temp: 300.15,
            tnom: 300.15,
            reltol: 1e-3,
            abstol: 1e-12,
            vntol: 1e-6,
            chgtol: 1e-14,
            trtol: 7.0,
            gmin: 1e-12,
            gshunt: 0.0,
            gminsteps: 1,
            gminfactor: 10.0,
            itl1: 100,
            itl2: 100,
            itl4: 100,
            max_ord: 2,
            method: Method::Trap,
            xmu: 0.5,
            srcsteps: 1,
            noopiter: false,
            pivtol: 1e-13,
            pivrel: 1e-3,
        }
    }
}

fn invalid_value(key: &str, raw: &str, line: u32) -> Error {
    Error::at(
        format!("invalid option value '{raw}' for key '{key}'"),
        line,
    )
}

/// Parse a real option value, rejecting non-finite numbers.
/// `resolved` is the substituted parameter value, when the value
/// was a defined bare parameter name; it is used verbatim (plain reals,
/// no unit suffix, as for all option values).
fn parse_real_key(key: &str, raw: &str, resolved: Option<f64>, line: u32) -> Result<f64> {
    if let Some(v) = resolved {
        if v.is_finite() {
            return Ok(v);
        }
        return Err(invalid_value(key, raw, line));
    }
    let v = raw
        .parse::<f64>()
        .map_err(|_| invalid_value(key, raw, line))?;
    if !v.is_finite() {
        return Err(invalid_value(key, raw, line));
    }
    Ok(v)
}

/// Parse an integer option value. A substituted parameter value
/// must be an exact integer (`fract() == 0`) in `i32` range.
fn parse_int_key(key: &str, raw: &str, resolved: Option<f64>, line: u32) -> Result<i32> {
    if let Some(v) = resolved {
        if v.fract() != 0.0 {
            return Err(invalid_value(key, raw, line));
        }
        return i32::try_from(v as i64).map_err(|_| invalid_value(key, raw, line));
    }
    raw.parse::<i32>()
        .map_err(|_| invalid_value(key, raw, line))
}

/// Apply one `.options` line (tokens after the keyword) to `opts`.
///
/// Keys are case-insensitive; unknown keys are rejected (mirrors ngspice).
/// `params` is the `.param` table for bare-name value substitution;
/// `warnings` receives the `maxord` clamp notices (see
/// `docs/netlist-subset.md`, "S3 — `.options` additions").
pub fn apply_opts(
    tokens: &[String],
    opts: &mut Options,
    line: u32,
    params: &HashMap<String, f64>,
    warnings: &mut Vec<String>,
) -> Result<()> {
    for token in tokens {
        let Some(eq) = token.find('=') else {
            return Err(Error::at(
                format!("invalid .options entry '{token}' (expected 'key=value')"),
                line,
            ));
        };
        let key = &token[..eq];
        let raw = &token[eq + 1..];
        if key.is_empty() || raw.is_empty() {
            return Err(Error::at(
                format!("invalid .options entry '{token}' (expected 'key=value')"),
                line,
            ));
        }
        // A bare defined parameter name as the value is substituted
        // before the option's own numeric grammar validates it; the
        // `{name}` brace form
        // works the same way (unknown names fall through to the
        // option's own grammar, like bare names).
        let resolved = match brace_param(raw, line)? {
            Some(name) => params.get(name).copied(),
            None if is_param_name(raw) => params.get(raw).copied(),
            None => None,
        };
        match key.to_ascii_lowercase().as_str() {
            "temp" => opts.temp = parse_real_key(key, raw, resolved, line)?,
            "tnom" => opts.tnom = parse_real_key(key, raw, resolved, line)?,
            "reltol" => opts.reltol = parse_real_key(key, raw, resolved, line)?,
            "abstol" => opts.abstol = parse_real_key(key, raw, resolved, line)?,
            "vntol" => opts.vntol = parse_real_key(key, raw, resolved, line)?,
            "chgtol" => opts.chgtol = parse_real_key(key, raw, resolved, line)?,
            "trtol" => opts.trtol = parse_real_key(key, raw, resolved, line)?,
            "gmin" => opts.gmin = parse_real_key(key, raw, resolved, line)?,
            "gshunt" => opts.gshunt = parse_real_key(key, raw, resolved, line)?,
            "gminsteps" => opts.gminsteps = parse_int_key(key, raw, resolved, line)?,
            "gminfactor" => opts.gminfactor = parse_real_key(key, raw, resolved, line)?,
            "itl1" => opts.itl1 = parse_int_key(key, raw, resolved, line)?,
            "itl2" => opts.itl2 = parse_int_key(key, raw, resolved, line)?,
            "itl4" => opts.itl4 = parse_int_key(key, raw, resolved, line)?,
            "maxord" => {
                let v = parse_int_key(key, raw, resolved, line)?;
                // Clamp to [1, 6] with a warning (cktsopt.c:123-133).
                if v < 1 {
                    warnings.push("option 'maxord' < 1 not allowed — set to 1".to_string());
                    opts.max_ord = 1;
                } else if v > 6 {
                    warnings.push("option 'maxord' > 6 not allowed — set to 6".to_string());
                    opts.max_ord = 6;
                } else {
                    opts.max_ord = v;
                }
            }
            "method" => {
                // C (`cktsopt.c:141-146`) matches `trap` as a 4-char
                // prefix and `gear` exactly, case-sensitively; rgspice
                // takes both values case-insensitively (recorded
                // divergence — see the docs).
                match raw.to_ascii_lowercase().as_str() {
                    "trap" => opts.method = Method::Trap,
                    "gear" => opts.method = Method::Gear,
                    _ => {
                        return Err(Error::at(
                            format!(
                                "invalid option value '{raw}' for key '{key}' \
                                 (expected 'trap' or 'gear')"
                            ),
                            line,
                        ));
                    }
                }
            }
            "xmu" => {
                let v = parse_real_key(key, raw, resolved, line)?;
                // C (`cktsopt.c:120-121`) stores any real value, but
                // `xmu >= 1` divides by zero in `nicomcof.c:43-44`
                // (infinite `ag`); reject it with a clear error instead.
                if v >= 1.0 {
                    return Err(Error::at(
                        format!("invalid option value '{raw}' for key '{key}' (xmu must be < 1)"),
                        line,
                    ));
                }
                opts.xmu = v;
            }
            "srcsteps" | "itl6" => opts.srcsteps = parse_int_key(key, raw, resolved, line)?,
            "noopiter" => {
                let v = parse_real_key(key, raw, resolved, line)?;
                opts.noopiter = v != 0.0;
            }
            "pivtol" => opts.pivtol = parse_real_key(key, raw, resolved, line)?,
            "pivrel" => opts.pivrel = parse_real_key(key, raw, resolved, line)?,
            _ => {
                return Err(Error::at(
                    format!("unknown .options key '{}'", key.to_ascii_lowercase()),
                    line,
                ))
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(pairs: &[(&str, f64)]) -> HashMap<String, f64> {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn defaults_match_ngspice() {
        let o = Options::default();
        assert_eq!(o.temp, 300.15);
        assert_eq!(o.reltol, 1e-3);
        assert_eq!(o.abstol, 1e-12);
        assert_eq!(o.pivtol, 1e-13);
        assert_eq!(o.pivrel, 1e-3);
        assert_eq!(o.gminfactor, 10.0);
        assert_eq!(o.itl1, 100);
        assert_eq!(o.itl2, 100);
        assert_eq!(o.srcsteps, 1);
        assert!(!o.noopiter);
        assert_eq!(o.xmu, 0.5);
    }

    #[test]
    fn xmu_rejects_values_at_or_above_one() {
        let mut o = Options::default();
        let err = apply_opts(
            &["xmu=1".to_string()],
            &mut o,
            3,
            &HashMap::new(),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(err.message.contains("xmu must be < 1"), "{}", err.message);
        // A valid value below 1 is accepted.
        apply_opts(
            &["xmu=0.49".to_string()],
            &mut o,
            3,
            &HashMap::new(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(o.xmu, 0.49);
    }

    #[test]
    fn apply_valid_keys_case_insensitive() {
        let mut o = Options::default();
        let t = vec![
            "Temp=310.5".to_string(),
            "RelTol=1e-4".to_string(),
            "itl1=50".to_string(),
            "itl2=33".to_string(),
            "srcsteps=4".to_string(),
            "noopiter=1".to_string(),
            "pivtol=5e-14".to_string(),
            "pivrel=1e-2".to_string(),
            "gminsteps=4".to_string(),
            "gminfactor=1e3".to_string(),
            "chgtol=1e-15".to_string(),
            "trtol=8".to_string(),
            "tnom=298".to_string(),
            "vntol=1e-7".to_string(),
            "gshunt=1e-9".to_string(),
            "gmin=2e-12".to_string(),
            "XMU=0.4".to_string(),
        ];
        apply_opts(&t, &mut o, 3, &HashMap::new(), &mut Vec::new()).unwrap();
        assert_eq!(o.temp, 310.5);
        assert_eq!(o.reltol, 1e-4);
        assert_eq!(o.itl1, 50);
        assert_eq!(o.itl2, 33);
        assert_eq!(o.srcsteps, 4);
        assert!(o.noopiter);
        assert_eq!(o.pivtol, 5e-14);
        assert_eq!(o.pivrel, 1e-2);
        assert_eq!(o.gminsteps, 4);
        assert_eq!(o.gminfactor, 1e3);
        assert_eq!(o.chgtol, 1e-15);
        assert_eq!(o.trtol, 8.0);
        assert_eq!(o.tnom, 298.0);
        assert_eq!(o.vntol, 1e-7);
        assert_eq!(o.gshunt, 1e-9);
        assert_eq!(o.gmin, 2e-12);
        assert_eq!(o.xmu, 0.4);
    }

    #[test]
    fn itl6_alias_sets_srcsteps() {
        let mut o = Options::default();
        apply_opts(
            &["ITL6=7".to_string()],
            &mut o,
            2,
            &HashMap::new(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(o.srcsteps, 7);
    }

    #[test]
    fn unknown_key_is_error_with_line() {
        let mut o = Options::default();
        let e = apply_opts(
            &["bogus=1".to_string()],
            &mut o,
            7,
            &HashMap::new(),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert_eq!(e.message, "unknown .options key 'bogus'");
        assert_eq!(e.line, Some(7));
    }

    #[test]
    fn malformed_entry_is_error() {
        let mut o = Options::default();
        let e = apply_opts(
            &["noequals".to_string()],
            &mut o,
            7,
            &HashMap::new(),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert_eq!(
            e.message,
            "invalid .options entry 'noequals' (expected 'key=value')"
        );
        assert_eq!(e.line, Some(7));
    }

    #[test]
    fn invalid_value_is_error() {
        let mut o = Options::default();
        let e = apply_opts(
            &["reltol=notanumber".to_string()],
            &mut o,
            7,
            &HashMap::new(),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert_eq!(
            e.message,
            "invalid option value 'notanumber' for key 'reltol'"
        );
        assert_eq!(e.line, Some(7));
    }

    #[test]
    fn non_finite_value_is_error() {
        let mut o = Options::default();
        let e = apply_opts(
            &["gmin=infinity".to_string()],
            &mut o,
            7,
            &HashMap::new(),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert_eq!(e.message, "invalid option value 'infinity' for key 'gmin'");
        assert_eq!(e.line, Some(7));
    }

    #[test]
    fn param_substitution_in_option_values() {
        let mut o = Options::default();
        let p = params(&[("pt", 5e-14), ("steps", 4.0)]);
        apply_opts(
            &["pivtol=pt".to_string(), "gminsteps=steps".to_string()],
            &mut o,
            3,
            &p,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(o.pivtol, 5e-14);
        assert_eq!(o.gminsteps, 4);
    }

    #[test]
    fn param_non_integer_in_int_key_is_error() {
        let mut o = Options::default();
        let p = params(&[("s", 2.5)]);
        let e =
            apply_opts(&["gminsteps=s".to_string()], &mut o, 7, &p, &mut Vec::new()).unwrap_err();
        assert_eq!(e.message, "invalid option value 's' for key 'gminsteps'");
        assert_eq!(e.line, Some(7));
    }

    #[test]
    fn itl4_and_maxord_keys() {
        let mut o = Options::default();
        let mut w = Vec::new();
        apply_opts(
            &["itl4=50".to_string(), "maxord=3".to_string()],
            &mut o,
            2,
            &HashMap::new(),
            &mut w,
        )
        .unwrap();
        assert_eq!(o.itl4, 50);
        assert_eq!(o.max_ord, 3);
        assert!(w.is_empty());
    }

    #[test]
    fn maxord_clamped_with_warnings() {
        let mut o = Options::default();
        let mut w = Vec::new();
        apply_opts(
            &["maxord=0".to_string()],
            &mut o,
            2,
            &HashMap::new(),
            &mut w,
        )
        .unwrap();
        assert_eq!(o.max_ord, 1);
        assert_eq!(w, vec!["option 'maxord' < 1 not allowed — set to 1"]);
        let mut w = Vec::new();
        apply_opts(
            &["maxord=9".to_string()],
            &mut o,
            2,
            &HashMap::new(),
            &mut w,
        )
        .unwrap();
        assert_eq!(o.max_ord, 6);
        assert_eq!(w, vec!["option 'maxord' > 6 not allowed — set to 6"]);
    }

    #[test]
    fn method_option_parses_case_insensitive() {
        let mut o = Options::default();
        assert_eq!(o.method, Method::Trap);
        apply_opts(
            &["method=gear".to_string()],
            &mut o,
            2,
            &HashMap::new(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(o.method, Method::Gear);
        apply_opts(
            &["METHOD=GEAR".to_string()],
            &mut o,
            2,
            &HashMap::new(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(o.method, Method::Gear);
        apply_opts(
            &["method=Trap".to_string()],
            &mut o,
            2,
            &HashMap::new(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(o.method, Method::Trap);
    }

    #[test]
    fn method_option_invalid_value() {
        let mut o = Options::default();
        let e = apply_opts(
            &["method=abc".to_string()],
            &mut o,
            7,
            &HashMap::new(),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert_eq!(
            e.message,
            "invalid option value 'abc' for key 'method' (expected 'trap' or 'gear')"
        );
        assert_eq!(e.line, Some(7));
    }
}
