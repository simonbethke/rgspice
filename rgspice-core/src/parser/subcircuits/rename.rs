//! The T1b renaming of an expanded instance: instance/device-name renames,
//! node renames (formal-port mapping + chain prefix, ground never renamed)
//! and the body device-line rename (C `translate` + `devmodtranslate`).

use std::collections::HashSet;

use crate::parser::devices::value_expression_start;
use crate::parser::Statement;

/// True for a subcircuit-instance token (T1b): an `x`/`X` prefix with a
/// non-empty name remainder. Invalid `x`-tokens (a bare `x`, a dotted
/// name) are not instance lines; they fall through as device lines.
pub(crate) fn is_inst_token(token: &str) -> bool {
    let Some(first) = token.chars().next() else {
        return false;
    };
    (first == 'x' || first == 'X')
        && token.len() > first.len_utf8()
        && token[first.len_utf8()..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The device-name rename of an expanded instance (T1b; C
/// `translate_inst_name`, `subckt.c:1156`): a token whose first character
/// is `x`/`X` (an instance line) becomes `<chain>.<tok>`; any other
/// token becomes `<firstchar>.<chain>.<tok>`.
pub(crate) fn inst_rename(token: &str, chain: &str) -> String {
    let Some(first) = token.chars().next() else {
        return token.to_string();
    };
    if first == 'x' || first == 'X' {
        format!("{chain}.{token}")
    } else {
        format!("{first}.{chain}.{token}")
    }
}

/// The node rename of an expanded instance (T1b; C `translate_node_name`
/// and `gettrans`, `subckt.c:1132/1664`): ground `0`/`gnd` is never
/// renamed (checked first), then the formal-port mapping, then the chain
/// prefix.
pub(crate) fn rename_node(token: &str, chain: &str, port_map: &[(String, String)]) -> String {
    if token == "0" || token == "gnd" {
        return token.to_string();
    }
    if let Some((_, actual)) = port_map.iter().find(|(formal, _)| formal == token) {
        return actual.clone();
    }
    if chain.is_empty() {
        return token.to_string();
    }
    format!("{chain}.{token}")
}

/// True when `name` is one of the models defined in the current body.
fn in_body_models(name: &str, models: &[String]) -> bool {
    models.iter().any(|m| m == name)
}

/// Rename the `V(node…)` arguments inside an expression body (R3/T1b:
/// node tokens are instance-scoped, C `translate`). A char scan finds
/// case-insensitive `v(` whose preceding character is not part of an
/// identifier; the argument list is split on `,` and each node is renamed
/// with `rename_node`. An unterminated `(` copies the rest verbatim (the
/// device pass reports the parse error).
fn rename_expression_nodes(body: &str, chain: &str, port_map: &[(String, String)]) -> String {
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::with_capacity(body.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let boundary = match out.chars().next_back() {
            None => true,
            Some(p) => !(p.is_ascii_alphanumeric() || p == '_' || p == '.'),
        };
        if (c == 'v' || c == 'V') && boundary && chars.get(i + 1) == Some(&'(') {
            if let Some(rel) = chars[i + 2..].iter().position(|&b| b == ')') {
                let args: String = chars[i + 2..i + 2 + rel].iter().collect();
                let renamed: Vec<String> = args
                    .split(',')
                    .map(|a| rename_node(a.trim(), chain, port_map))
                    .collect();
                out.push('V');
                out.push('(');
                out.push_str(&renamed.join(", "));
                out.push(')');
                i += 2 + rel + 1;
                continue;
            }
            // Unterminated: the rest stays verbatim.
            out.extend(chars[i..].iter());
            break;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// The token rename of one body device line of an expanded instance
/// (T1b; C `translate` + `devmodtranslate`, `subckt.c`): the device name
/// (the `translate_inst_name` rule), the node tokens (`rename_node`), and
/// the references to the models of the same body (`<chain>:<name>`). The
/// value, gain and parameter tokens are untouched (resolved later in the
/// device pass, with the instance's parameter context).
pub(super) fn rename_device(
    stmt: &Statement,
    chain: &str,
    port_map: &[(String, String)],
    body_models: &[String],
    global_bjt_models: &HashSet<String>,
) -> Statement {
    let first = inst_rename(&stmt.first, chain);
    let mut rest = stmt.rest.clone();
    let Some(fc) = stmt.first.chars().next() else {
        return Statement {
            first,
            rest,
            line: stmt.line,
        };
    };
    let rn = |t: &str| rename_node(t, chain, port_map);
    match fc.to_ascii_lowercase() {
        'r' | 'c' | 'l' | 'v' | 'i' => {
            if rest.len() >= 2 {
                rest[0] = rn(&rest[0]);
                rest[1] = rn(&rest[1]);
            }
        }
        'd' => {
            if rest.len() >= 3 {
                rest[0] = rn(&rest[0]);
                rest[1] = rn(&rest[1]);
                if in_body_models(&rest[2], body_models) {
                    rest[2] = format!("{chain}:{}", rest[2]);
                }
            }
        }
        'j' => {
            // JFET: three nodes (drain, gate, source) + the model (C
            // `translate` default branch via `numnodes`; the body-model
            // rename is `devmodtranslate`'s `'j'` case, as for `d`).
            if rest.len() >= 4 {
                rest[0] = rn(&rest[0]);
                rest[1] = rn(&rest[1]);
                rest[2] = rn(&rest[2]);
                if in_body_models(&rest[3], body_models) {
                    rest[3] = format!("{chain}:{}", rest[3]);
                }
            }
        }
        'q' => {
            if rest.len() >= 4 {
                rest[0] = rn(&rest[0]);
                rest[1] = rn(&rest[1]);
                rest[2] = rn(&rest[2]);
                if in_body_models(&rest[3], body_models) {
                    // A body model (any type): the model slot.
                    rest[3] = format!("{chain}:{}", rest[3]);
                } else if !global_bjt_models.contains(&rest[3]) {
                    // No BJT model: the substrate-node slot (and the model
                    // reference is the 5th token, renamed when it is a
                    // body model).
                    rest[3] = rn(&rest[3]);
                    if rest.len() > 4 && in_body_models(&rest[4], body_models) {
                        rest[4] = format!("{chain}:{}", rest[4]);
                    }
                }
            }
        }
        's' => {
            for t in rest.iter_mut().take(4) {
                *t = rn(t);
            }
            if rest.len() > 4 && in_body_models(&rest[4], body_models) {
                rest[4] = format!("{chain}:{}", rest[4]);
            }
        }
        'h' | 'f' => {
            if rest.len() >= 2 {
                rest[0] = rn(&rest[0]);
                rest[1] = rn(&rest[1]);
            }
            if rest.len() > 2 {
                // The control source is an instance name (C: `f`/`h` use
                // `translate_inst_name`).
                rest[2] = inst_rename(&rest[2], chain);
            }
        }
        'k' => {
            if rest.len() >= 2 {
                // R16: all but the last token are coupled inductor device
                // names, translated with `translate_inst_name` (C:
                // `numdevs`/`inpcom.c`); the coefficient token is untouched.
                let n = rest.len() - 1;
                for t in &mut rest[..n] {
                    *t = inst_rename(t, chain);
                }
            }
        }
        'e' | 'g' => {
            if rest.len() >= 3 && value_expression_start(&rest[2]) {
                // R3 expression form: the two output nodes are renamed,
                // and the `V(...)` node arguments inside the expression
                // body are renamed textually (the expression itself is
                // otherwise untouched; the device pass parses it).
                rest[0] = rn(&rest[0]);
                rest[1] = rn(&rest[1]);
                let joined = rest[2..].join(" ");
                let body = rename_expression_nodes(&joined[6..], chain, port_map);
                rest.truncate(2);
                // The `VALUE=` prefix is re-attached (uppercase spelling;
                // the match is case-insensitive) so the device pass
                // still recognizes the R3 form after renaming.
                rest.push(format!("VALUE={body}"));
            } else {
                for t in rest.iter_mut().take(4) {
                    *t = rn(t);
                }
            }
        }
        'x' => {
            // An `x`-token that is not an instance line (a bare `x`, a
            // dotted name): only the name is renamed as an instance
            // name; the rest is untouched (the device pass rejects the
            // line).
        }
        _ => {} // Unknown prefix: untouched (the device pass errors).
    }
    Statement {
        first,
        rest,
        line: stmt.line,
    }
}
