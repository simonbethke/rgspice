use crate::error::{Error, Result};
use crate::netlist::SourceFunc;

use super::ParamContext;

/// A parsed source value with its optional AC magnitude.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SourceSpec {
    pub(crate) value: f64,
    pub(crate) ac: Option<f64>,
}

/// Parse a source value spec: `<v>` | `DC <v>` | `DC <v> AC <v>` |
/// `<v> AC <v>` | `AC <v>` (dc value 0), plus the functional-source form
/// `[DC <v>] FUNC(<args>) [AC <v>]` (evaluated at t = 0 — docs
/// "Functional sources (t=0 evaluation)"). `param_ctx` enables the `.param`
/// bare-name substitution of the value tokens (plus the formal
/// context).
pub(crate) fn spec_source(p: &[String], param_ctx: &ParamContext, line: u32) -> Result<SourceSpec> {
    let p = group_source_parens(p, line)?;
    if p.iter().any(|t| is_func(t)) {
        return spec_source_func(&p, param_ctx, line);
    }

    let dc = |t: &str| t.eq_ignore_ascii_case("dc");
    let ac = |t: &str| t.eq_ignore_ascii_case("ac");
    match p.len() {
        1 => Ok(SourceSpec {
            value: param_ctx.value(&p[0], line)?,
            ac: None,
        }),
        2 if dc(&p[0]) => Ok(SourceSpec {
            value: param_ctx.value(&p[1], line)?,
            ac: None,
        }),
        2 if ac(&p[0]) => Ok(SourceSpec {
            value: 0.0,
            ac: Some(param_ctx.value(&p[1], line)?),
        }),
        3 if dc(&p[0]) && ac(&p[1]) => Ok(SourceSpec {
            value: param_ctx.value(&p[1], line)?,
            ac: Some(param_ctx.value(&p[2], line)?),
        }),
        3 if !dc(&p[0]) && !ac(&p[0]) && ac(&p[1]) => Ok(SourceSpec {
            value: param_ctx.value(&p[0], line)?,
            ac: Some(param_ctx.value(&p[2], line)?),
        }),
        4 if dc(&p[0]) && ac(&p[2]) => Ok(SourceSpec {
            value: param_ctx.value(&p[1], line)?,
            ac: Some(param_ctx.value(&p[3], line)?),
        }),
        _ => Err(source_err(&p, line)),
    }
}

fn source_err(p: &[String], line: u32) -> Error {
    Error::at(
        format!(
            "invalid source value: '{}' (expected '<v>', 'DC <v> [AC <v>]', or '<v> AC <v>')",
            p.join(" ")
        ),
        line,
    )
}

/// True when the token is a functional-source marker: an alphabetic
/// identifier of length >= 2 followed by `(`.
fn is_func(token: &str) -> bool {
    let Some(open) = token.find('(') else {
        return false;
    };
    let name = &token[..open];
    let mut chars = name.chars().peekable();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && name.len() >= 2
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Regroup the whitespace-split tokens of a source value by paren balance
/// (docs "Functional sources (t=0 evaluation)" — token grouping): a token
/// with unbalanced `(` absorbs the following tokens (space-joined) until
/// the parens balance again; paren-free tokens pass through unchanged.
/// Unbalanced parens in the whole spec are an error.
fn group_source_parens(p: &[String], line: u32) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < p.len() {
        let mut depth = 0i32;
        let mut stray = false;
        for c in p[i].chars() {
            match c {
                '(' => depth += 1,
                ')' => {
                    if depth > 0 {
                        depth -= 1;
                    } else {
                        stray = true;
                    }
                }
                _ => {}
            }
        }
        if depth == 0 && !stray {
            out.push(p[i].clone());
            i += 1;
            continue;
        }
        // Absorb following tokens until the parens balance again.
        let mut buf = p[i].clone();
        let mut j = i + 1;
        while depth > 0 && j < p.len() {
            buf.push(' ');
            buf.push_str(&p[j]);
            for c in p[j].chars() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        if depth > 0 {
                            depth -= 1;
                        } else {
                            stray = true;
                        }
                    }
                    _ => {}
                }
            }
            j += 1;
        }
        if depth != 0 || stray {
            return Err(Error::at(
                format!("unbalanced parentheses in source value '{}'", p.join(" ")),
                line,
            ));
        }
        out.push(buf);
        i = j;
    }
    Ok(out)
}

/// Parse the functional-source form (docs "Functional sources (t=0
/// evaluation)" — grammar): the `DC`/`AC` keywords and at most one
/// value/function token in any order. Value selection in `.op` (C
/// `vsrcload.c:75-91`): an explicit `DC <v>` wins; otherwise the function
/// evaluated at t = 0; otherwise the plain value; otherwise 0.
fn spec_source_func(p: &[String], param_ctx: &ParamContext, line: u32) -> Result<SourceSpec> {
    let mut dc_val: Option<f64> = None;
    let mut plain_val: Option<f64> = None;
    let mut func_val: Option<f64> = None;
    let mut ac_val: Option<f64> = None;
    let mut i = 0;
    while i < p.len() {
        let t = &p[i];
        if t.eq_ignore_ascii_case("dc") {
            if dc_val.is_some() || p.get(i + 1).is_none() {
                return Err(source_err(p, line));
            }
            dc_val = Some(param_ctx.value(&p[i + 1], line)?);
            i += 2;
        } else if t.eq_ignore_ascii_case("ac") {
            if ac_val.is_some() || p.get(i + 1).is_none() {
                return Err(source_err(p, line));
            }
            ac_val = Some(param_ctx.value(&p[i + 1], line)?);
            i += 2;
        } else if is_func(t) {
            if func_val.is_some() {
                return Err(source_err(p, line));
            }
            func_val = Some(eval_source_function(t, param_ctx, line)?);
            i += 1;
        } else {
            if plain_val.is_some() {
                return Err(source_err(p, line));
            }
            plain_val = Some(param_ctx.value(t, line)?);
            i += 1;
        }
    }
    // A bare value together with a function is ambiguous (docs: combine
    // them with `DC <v>`).
    if plain_val.is_some() && func_val.is_some() {
        return Err(source_err(p, line));
    }
    Ok(SourceSpec {
        value: dc_val.or(func_val).or(plain_val).unwrap_or(0.0),
        ac: ac_val,
    })
}

/// Parse a functional-source token `NAME(arg arg ...)` into its upper-cased
/// name and raw arguments (`.param`/unit-substituted), validating the name
/// and the minimum argument count (C `vsrcpar.c:85-184`). Shared by the
/// `.op` t = 0 evaluation and the `.tran` `SourceFunc`, so both agree.
fn parse_func_token(
    token: &str,
    param_ctx: &ParamContext,
    line: u32,
) -> Result<(String, Vec<f64>)> {
    let open = token.find('(').unwrap_or(token.len());
    let name = &token[..open];
    let upper = name.to_ascii_uppercase();
    // Name resolution first (C matches the function name, then checks the
    // coefficient count per case, `vsrcpar.c:85-184`).
    if !matches!(
        upper.as_str(),
        "SIN" | "SINE" | "PULSE" | "EXP" | "PWL" | "SFFM" | "AM"
    ) {
        return Err(Error::at(format!("unknown source function '{name}'"), line));
    }
    let inner = token
        .get(open + 1..token.len().saturating_sub(1))
        .unwrap_or("");
    let mut args: Vec<f64> = Vec::new();
    for a in inner.split_whitespace() {
        args.push(param_ctx.value(a, line)?);
    }
    if args.len() < 2 {
        return Err(Error::at(
            format!("source function '{name}' requires at least 2 arguments"),
            line,
        ));
    }
    Ok((upper, args))
}

/// Extract the `.tran` source function of a source value spec (docs "S3 —
/// source functions in `.tran`"): the functional token's raw arguments, for
/// the driver to evaluate at the current time. `None` for a non-functional
/// spec (a plain/`DC` value, which is constant in `.tran`). Reuses the
/// parse-time grouping and token parsing, so it agrees with `spec_source`.
pub(crate) fn extract_source_func(
    p: &[String],
    param_ctx: &ParamContext,
    line: u32,
) -> Result<Option<SourceFunc>> {
    let p = group_source_parens(p, line)?;
    for t in &p {
        if is_func(t) {
            let (upper, args) = parse_func_token(t, param_ctx, line)?;
            return Ok(Some(SourceFunc::new(upper, args)));
        }
    }
    Ok(None)
}

/// Evaluate a transient source function at **t = 0** (C `vsrcload.c:91-377`
/// with `time = 0` from lines 85-86), using the t = 0 divergence defaults
/// recorded in docs "Functional sources (t=0 evaluation)". `token` is the
/// regrouped token `NAME(arg arg ...)`; argument tokens follow the normal
/// value rules (`.param`/`{param}` substitution).
fn eval_source_function(token: &str, param_ctx: &ParamContext, line: u32) -> Result<f64> {
    let (upper, args) = parse_func_token(token, param_ctx, line)?;
    // `a(i)`: coefficient i, 0 when missing — the C defaults C derives from
    // simulation constants are recorded as divergences in the docs.
    let a = |i: usize| args.get(i).copied().unwrap_or(0.0);
    match upper.as_str() {
        // vsrcload.c:180-208: `time - Td <= 0` -> `Vo + Va*sin(Phase)`
        // (Phase in degrees, line 190); a negative Td takes the damped
        // branch with Freq defaulting to 0 (rgspice divergence).
        "SIN" | "SINE" => {
            let (vo, va, freq, theta) = (a(0), a(1), a(2), a(4));
            let phase = a(5).to_radians();
            let t = -a(3);
            if t <= 0.0 {
                Ok(vo + va * phase.sin())
            } else {
                Ok(vo
                    + va * (freq * t * 2.0 * std::f64::consts::PI + phase).sin()
                        * (-t * theta).exp())
            }
        }
        // vsrcload.c:97-178: `time <= 0` -> V1 (lines 164-165); with the
        // rgspice 0 defaults for Tr/Tf/Pw the `time >= TR + PW + TF` check
        // also holds for any positive (negative-Td) time, so the t = 0
        // value is always V1. The 7th parameter is ignored (docs).
        "PULSE" => Ok(a(0)),
        // vsrcload.c:212-238: `time <= TD1` -> V1 (lines 230-231); Td1/Tau1
        // default to 0 in rgspice (C substitutes CKTstep), so a negative Td1
        // can produce non-finite values — recorded divergence.
        "EXP" => {
            let (v1, v2, td1, tau1) = (a(0), a(1), a(2), a(3));
            let td2 = if a(4) != 0.0 { a(4) } else { td1 };
            let tau2 = a(5);
            if 0.0 <= td1 {
                Ok(v1)
            } else if 0.0 <= td2 {
                Ok(v1 + (v2 - v1) * (1.0 - (-((0.0 - td1) / tau1)).exp()))
            } else {
                Ok(v1
                    + (v2 - v1) * (1.0 - (-((0.0 - td1) / tau1)).exp())
                    + (v1 - v2) * (1.0 - (-((0.0 - td2) / tau2)).exp()))
            }
        }
        // vsrcload.c:241-294: `time - Td <= 0` -> 0 (lines 284-287); with a
        // negative Td the waveform formula applies with Fc/Fm defaulting to
        // 0 and no MDI limiting (recorded divergences).
        "SFFM" => {
            let (vo, va, fc, fm) = (a(0), a(1), a(2), a(4));
            let mdi = if args.len() > 3 { a(3) } else { 90.0 };
            let phasem = a(6).to_radians();
            let phasec = a(7).to_radians();
            let t = -a(5);
            if t <= 0.0 {
                Ok(0.0)
            } else {
                Ok(vo
                    + va * ((2.0 * std::f64::consts::PI * fc * t + phasec)
                        + mdi * (2.0 * std::f64::consts::PI * fm * t + phasem))
                        .sin())
            }
        }
        // vsrcload.c:296-328: `time - Td <= 0` -> 0 (lines 320-323); Vma
        // defaults to 1 (as in C), Fm/Fc default to 0 in rgspice.
        "AM" => {
            let (vo, vmo, fm, fc) = (a(0), a(1), a(3), a(4));
            let vma = if args.len() > 2 { a(2) } else { 1.0 };
            let phasem = a(6).to_radians();
            let phasec = a(7).to_radians();
            let t = -a(5);
            if t <= 0.0 {
                Ok(0.0)
            } else {
                Ok(vo
                    + (vmo + vma * (2.0 * std::f64::consts::PI * fm * t + phasem).sin())
                        * (2.0 * std::f64::consts::PI * fc * t + phasec).sin())
            }
        }
        // vsrcload.c:331-377: `time <= t1` -> v1 (lines 336-338); with a
        // negative first breakpoint the interpolation/last-value logic
        // applies (lines 341-376). No repeat support (`VSRCrGiven` false),
        // so past the last breakpoint the value is the last coefficient.
        "PWL" => {
            if 0.0 <= a(0) {
                return Ok(a(1));
            }
            if 0.0 > a(args.len() - 2) {
                return Ok(a(args.len() - 1));
            }
            // Interpolate the segment containing t = 0 (C lines 364-376).
            let mut i = 2;
            while i < args.len() {
                if a(i) >= 0.0 {
                    let t = (0.0 - a(i - 2)) / (a(i) - a(i - 2));
                    return Ok(a(i - 1) + t * (a(i + 1) - a(i - 1)));
                }
                i += 2;
            }
            // Unreachable: a t = 0 inside [t1, end_time] always matches a
            // segment; fall back to the last value rather than panic.
            Ok(a(args.len() - 1))
        }
        // Unreachable: `parse_func_token` validates the name and every
        // valid name is matched above.
        _ => {
            let open = token.find('(').unwrap_or(token.len());
            Err(Error::at(
                format!("unknown source function '{}'", &token[..open]),
                line,
            ))
        }
    }
}
