//! SPICE value parsing: plain reals, or a real with one embedded unit suffix
//! (`1k5`, `100u4`, `4.7k`, `2f`, or the multi-character `1Meg`/`1Mil`) —
//! the grammar is normative in `docs/netlist-subset.md` ("S1 — numeric
//! values"), C-verified against ngspice's value reader.

use std::collections::HashMap;

use crate::error::{Error, Result};

/// Scale factor for a unit suffix character (case rules per the docs:
/// `M` = mega, `m` = milli; both `K`/`k` kilo, `g`/`G` giga, `t`/`T`
/// tera; `U` and `µ` like `u`).
fn suffix_factor(c: char) -> Option<f64> {
    match c {
        'f' | 'F' => Some(1e-15),
        'p' | 'P' => Some(1e-12),
        'n' | 'N' => Some(1e-9),
        'u' | 'U' | '\u{00B5}' => Some(1e-6),
        'm' => Some(1e-3),
        'k' | 'K' => Some(1e3),
        'M' => Some(1e6),
        'g' | 'G' => Some(1e9),
        't' | 'T' => Some(1e12),
        _ => None,
    }
}

fn parse_real(s: &str) -> Option<f64> {
    let v = s.parse::<f64>().ok()?;
    if v.is_finite() {
        Some(v)
    } else {
        None
    }
}

/// Multi-character suffix (S1, C-verified `inpeval.c:176-190`): a leading
/// `m`/`M` at `chars[s]` followed by `eg` in any case is **mega** (1e6 —
/// the two-letter form disambiguates from milli); followed by `il` in any
/// case is **milli-inches** (25.4 × 1e-6, the C `expo1 − 6; mantis × 25.4`).
/// Returns `(factor, end)` with `end` the index after the suffix, or `None`
/// when `chars[s]` starts a single-character suffix instead.
fn multi_suffix(chars: &[char], s: usize) -> Option<(f64, usize)> {
    let c = *chars.get(s)?;
    if c != 'm' && c != 'M' {
        return None;
    }
    let next = chars.get(s + 1)?.to_ascii_lowercase();
    let third = chars.get(s + 2)?.to_ascii_lowercase();
    if next == 'e' && third == 'g' {
        Some((1e6, s + 3))
    } else if next == 'i' && third == 'l' {
        Some((25.4 * 1e-6, s + 3))
    } else {
        None
    }
}

/// Parse one SPICE value token.
///
/// Accepts plain reals (`5`, `-0.25`, `1e-3`) and one unit suffix: either
/// directly after the number (`4.7k`, `-5k`) or embedded before digits
/// (`1k5`, `1k.5`, `100u4`). Trailing ASCII letters are ignored as a
/// redundant unit spelling — after a single-character suffix (`10PF` = 10p)
/// and on values without any suffix (`320V` = 320, R13) — S1 "Numeric
/// values". Anything else is an error.
pub fn parse_value(token: &str, line: u32) -> Result<f64> {
    let bad = || Error::at(format!("invalid value '{token}'"), line);
    let chars: Vec<char> = token.chars().collect();
    let Some(s) = chars.iter().position(|c| suffix_factor(*c).is_some()) else {
        return match parse_real(token) {
            Some(v) => Ok(v),
            // R13 (scope (b), decided 2026-12-06): strip a trailing
            // ASCII-letter run and parse the prefix (`320V` = 320; C
            // `inpeval.c:191-193` `default: break`, LTspice agrees). The
            // tail stays restricted to letters, so digit tails (`320V4`)
            // remain errors. Consequences, recorded in the docs: `1e` = 1
            // (C-faithful, empty exponent) and `1a` = 1 (LTspice-faithful;
            // C reads `a` = 1e-18 — open decision, `open-tasks.md` R14).
            None => {
                let end = token
                    .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                    .len();
                parse_real(&token[..end]).ok_or_else(bad)
            }
        };
    };
    if s == 0 {
        return Err(bad());
    }
    // Multi-character suffix (`Meg`/`Mil`, any case): must directly follow
    // the number and terminate the token (no mid-number form).
    if let Some((mf, end)) = multi_suffix(&chars, s) {
        if end != chars.len() {
            return Err(bad());
        }
        let pre: String = chars[..s].iter().collect();
        let base = parse_real(&pre).ok_or_else(bad)?;
        return match base * mf {
            v if v.is_finite() => Ok(v),
            _ => Err(bad()),
        };
    }
    let factor = suffix_factor(chars[s]).ok_or_else(bad)?;
    let pre: String = chars[..s].iter().collect();
    let post: String = chars[s + 1..].iter().collect();
    let base: f64 = if post.is_empty() {
        // Suffix right after the number: `4.7k`, `-5k`.
        parse_real(&pre).ok_or_else(bad)?
    } else {
        // Mid-number suffix (`1k5`, `100u4`): an optional sign and digits
        // before the suffix, digits after (optionally starting with `.`);
        // no exponent or dot before the suffix.
        let sign = if pre.starts_with(['+', '-']) { 1 } else { 0 };
        let pre_digits = &pre[sign..];
        let q = post.trim_start_matches('.');
        let mid_number = !pre_digits.is_empty()
            && pre_digits.bytes().all(|b| b.is_ascii_digit())
            && !q.is_empty()
            && q.bytes().all(|b| b.is_ascii_digit());
        if mid_number {
            let num = if post.starts_with('.') {
                format!("{pre}{post}")
            } else {
                format!("{pre}.{post}")
            };
            parse_real(&num).ok_or_else(bad)?
        } else if post.bytes().all(|b| b.is_ascii_alphabetic()) {
            // Trailing letters after the scale char: a redundant unit
            // spelling, ignored (`10PF` = 10p, `100nF` = 100n, `5mA` = 5m).
            // C-verified `inpeval.c:143-193` (`default: break` ignores
            // everything after the scale char); rgspice restricts the
            // ignored tail to letters, so digit/operator/dot tails
            // (`1k*2`, `5k.`, `1k5m`) stay errors.
            parse_real(&pre).ok_or_else(bad)?
        } else {
            return Err(bad());
        }
    };
    match base * factor {
        v if v.is_finite() => Ok(v),
        _ => Err(bad()),
    }
}

/// True when the token is a bare parameter name: starts with an ASCII
/// letter, then `[A-Za-z0-9_]` — the `.param` substitution trigger (T1a,
/// docs "T1a — .param").
pub fn is_param_name(token: &str) -> bool {
    let mut chars = token.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic() && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The parameter name of a `{name}` brace token (R3), or `None` when the
/// token is not a closed brace token. An unterminated `{` (no `}`) is its
/// own error; trailing content after `}` makes it a plain (invalid) token.
pub fn brace_param(token: &str, line: u32) -> Result<Option<&str>> {
    let Some(rest) = token.strip_prefix('{') else {
        return Ok(None);
    };
    match rest.find('}') {
        None => Err(Error::at(
            format!("unterminated '{{' in value '{token}'"),
            line,
        )),
        // `{}`: empty content — the lookup downstream fails with the
        // plain unknown-name error.
        Some(0) => Ok(Some("")),
        Some(i) if i + 1 == rest.len() => Ok(Some(&rest[..i])),
        Some(_) => Ok(None),
    }
}

/// Parse a value token with `.param` substitution: a `{name}` brace token
/// (R3) or a bare defined parameter name (T1a) is replaced by its value;
/// otherwise the token is parsed as an S1 value (an undefined parameter
/// name fails with the plain `invalid value '<tok>'` error).
pub fn value_with_params(token: &str, params: &HashMap<String, f64>, line: u32) -> Result<f64> {
    if let Some(name) = brace_param(token, line)? {
        if let Some(v) = params.get(name) {
            return Ok(*v);
        }
        return Err(Error::at(format!("invalid value '{token}'"), line));
    }
    if is_param_name(token) {
        if let Some(v) = params.get(token) {
            return Ok(*v);
        }
    }
    parse_value(token, line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(token: &str) -> Result<f64> {
        parse_value(token, 1)
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-12 * a.abs().max(b.abs()) + 1e-18
    }

    #[test]
    fn brace_param_edges() {
        // Closed brace tokens yield their name; non-brace tokens yield None.
        assert_eq!(brace_param("{Rv}", 1).unwrap(), Some("Rv"));
        assert_eq!(brace_param("{5k}", 1).unwrap(), Some("5k"));
        assert_eq!(brace_param("Rv", 1).unwrap(), None);
        assert_eq!(brace_param("5", 1).unwrap(), None);
        // Empty content is a (lookup-failing) name, not a syntax error.
        assert_eq!(brace_param("{}", 1).unwrap(), Some(""));
        // Trailing content after `}` is not a brace token at all.
        assert_eq!(brace_param("{Rv}x", 1).unwrap(), None);
        // An unterminated `{` is its own error, quoting the whole token.
        let e = brace_param("{Rv", 3).unwrap_err();
        assert_eq!(e.message, "unterminated '{' in value '{Rv'");
        assert_eq!(e.line, Some(3));
    }

    #[test]
    fn plain_reals() {
        assert!(close(p("5").unwrap(), 5.0));
        assert!(close(p("-0.25").unwrap(), -0.25));
        assert!(close(p(".6").unwrap(), 0.6));
        assert!(close(p("1e-3").unwrap(), 1e-3));
        assert!(close(p("-1E+4").unwrap(), -1e4));
    }

    #[test]
    fn trailing_suffix() {
        assert!(close(p("4.7k").unwrap(), 4.7f64 * 1e3));
        assert!(close(p("-5k").unwrap(), -5e3));
        assert!(close(p("10u").unwrap(), 1e-5));
        assert!(close(p("2f").unwrap(), 2e-15));
        assert!(close(p("3p").unwrap(), 3e-12));
        assert!(close(p("4n").unwrap(), 4e-9));
        assert!(close(p("5U").unwrap(), 5e-6));
        assert!(close(p("6M").unwrap(), 6e6));
        assert!(close(p("7K").unwrap(), 7e3));
        assert!(close(p("8G").unwrap(), 8e9));
        assert!(close(p("9T").unwrap(), 9e12));
        // Lowercase `g`/`t` are the same scales (R14, C-faithful
        // `inpeval.c:144-151`: `case 'g': case 'G'` / `case 't': case 'T'`).
        assert!(close(p("1g").unwrap(), 1e9));
        assert!(close(p("5t").unwrap(), 5e12));
        // Trailing letters after a single-character suffix are a redundant
        // unit spelling and are ignored (C `inpeval.c:143-193`
        // `default: break`, restricted to letters): `10PF` = 10p,
        // `100nF` = 100n, `5mA` = 5m, `1e3pF` = 1e-9 (exponent before the
        // suffix). Non-letter tails (`5k.`, `1k5m`) stay invalid — see
        // `invalid_values`.
        assert!(close(p("10PF").unwrap(), 10e-12));
        assert!(close(p("100nF").unwrap(), 100e-9));
        assert!(close(p("5mA").unwrap(), 5e-3));
        assert!(close(p("1e3pF").unwrap(), 1e-9));
    }

    #[test]
    fn letter_tail_no_suffix() {
        // R13 (scope (b), decided 2026-12-06): a trailing ASCII-letter run
        // on a value without any SI suffix is ignored — `320V` = 320
        // (C `inpeval.c:191-193` `default: break`, LTspice agrees).
        assert!(close(p("320V").unwrap(), 320.0));
        assert!(close(p("5V").unwrap(), 5.0));
        assert!(close(p("-320V").unwrap(), -320.0));
        // The SI suffix still wins where one is present: `1kV` = 1000 via
        // the suffix branch (`k` scale, letter tail ignored).
        assert!(close(p("1kV").unwrap(), 1e3));
        // Consequences of the letter-strip, both recorded in the docs:
        // `1e` = 1 (C-faithful: exponent without digits → 10⁰) and
        // `1a` = 1 (LTspice-faithful; C reads `a` = 1e-18 — open decision).
        assert!(close(p("1e").unwrap(), 1.0));
        assert!(close(p("1a").unwrap(), 1.0));
    }

    #[test]
    fn mid_number_suffix() {
        assert!(close(p("1k5").unwrap(), 1.5e3));
        assert!(close(p("1k.5").unwrap(), 1.5e3));
        assert!(close(p("100u4").unwrap(), 100.4f64 * 1e-6));
        assert!(close(p("-1k5").unwrap(), -1.5e3));
    }

    #[test]
    fn multi_char_suffix() {
        // `Meg` (any case) is mega — C-verified `inpeval.c:176-190`.
        assert!(close(p("1Meg").unwrap(), 1e6));
        assert!(close(p("1meg").unwrap(), 1e6));
        assert!(close(p("1MEG").unwrap(), 1e6));
        assert!(close(p("2.5Meg").unwrap(), 2.5e6));
        // Exponent before the suffix still works.
        assert!(close(p("1e3Meg").unwrap(), 1e9));
        // `Mil` (any case) is milli-inches: 25.4 × 1e-6.
        assert!(close(p("1Mil").unwrap(), 25.4e-6));
        assert!(close(p("1mil").unwrap(), 25.4e-6));
        assert!(close(p("2.5Mil").unwrap(), 63.5e-6));
        // Single-character rules still win where the two-letter form
        // does not match: `1m` milli, `1k5` mid-number.
        assert!(close(p("1m").unwrap(), 1e-3));
        assert!(close(p("1k5").unwrap(), 1.5e3));
        // The multi-character form must terminate the token (no mid-number
        // form). A non-`Meg`/`Mil` tail is not part of the suffix, but the
        // bare `M` still applies and a letter tail is ignored: `1Me`/`1Mi`
        // = 1e6. A digit tail (`1mE5`) is not ignored.
        assert!(close(p("1Me").unwrap(), 1e6));
        assert!(close(p("1Mi").unwrap(), 1e6));
        for token in ["1Meg5", "1mE5", "1Milx"] {
            assert!(p(token).is_err(), "expected rejection of '{token}'");
        }
    }

    #[test]
    fn invalid_values() {
        // Only a letter tail after the scale char is ignored (`10PF`);
        // digit/operator/dot tails stay invalid. `xk`: the part before the
        // suffix must parse as a real. `320V4`: digit tail on a
        // no-suffix value stays invalid (R13 restricts the ignored tail to
        // letters); `1e`/`1a` moved to valid — see `letter_tail_no_suffix`.
        for token in [
            "", "k5", "5k.", "1k5m", "1x5", "1e999", "1..5", "1kk5", "xk", "1k*2", "320V4",
        ] {
            assert!(p(token).is_err(), "expected rejection of '{token}'");
        }
    }

    #[test]
    fn param_name_grammar() {
        assert!(is_param_name("Rv"));
        assert!(is_param_name("m"));
        assert!(is_param_name("A_1"));
        assert!(!is_param_name("1Rv"));
        assert!(!is_param_name("R.v"));
        assert!(!is_param_name("R1;"));
        assert!(!is_param_name("5k"));
        assert!(!is_param_name(""));
    }

    #[test]
    fn value_substitutes_defined_params() {
        let mut params = HashMap::new();
        params.insert("Rv".to_string(), 1e3);
        assert!(close(value_with_params("Rv", &params, 1).unwrap(), 1e3));
        // Undefined name: the plain invalid-value error.
        let e = value_with_params("Rw", &params, 4).unwrap_err();
        assert_eq!(e.message, "invalid value 'Rw'");
        assert_eq!(e.line, Some(4));
        // Numeric tokens are parsed, not substituted.
        assert!(close(value_with_params("4.7k", &params, 1).unwrap(), 4.7e3));
    }
}
