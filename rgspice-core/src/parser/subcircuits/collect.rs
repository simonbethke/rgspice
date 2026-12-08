//! The structural `.subckt` collection pass (T1b): the depth-matched
//! `.subckt` … `.ends` blocks, the header/formal parsing and the R10
//! collect-mode draft recovery.

use std::collections::HashMap;

use crate::error::{Error, Result};
use crate::parser::params::param_pairs;
use crate::parser::{rejoin, Collector, Statement};

use super::{Formals, SubcktDefinition};

/// Collect the `.subckt` … `.ends` blocks (T1b, structural pass): the
/// top deck (`.subckt` blocks removed, body `.param` lines stripped into
/// formals) and the definitions. Depth-matched like C `find_ends`
/// (`subckt.c:402`). `collector` is the active error collector: in collect mode
/// a malformed or duplicated `.subckt` line pushes a discarded draft that
/// consumes the block until its `.ends` (or EOF) without registering it,
/// and every non-discarded open draft at EOF is reported.
pub(crate) fn collect_subckts(
    lines: Vec<Statement>,
    collector: &mut Collector,
) -> Result<(Vec<Statement>, HashMap<String, SubcktDefinition>)> {
    #[derive(Default)]
    struct Draft {
        name: String,
        line: u32,
        ports: Vec<String>,
        formals: Formals,
        models: Vec<String>,
        body: Vec<Statement>,
        /// Collect-mode recovery marker: the `.subckt` line was malformed
        /// or duplicated; the draft consumes the block until `.ends` but is
        /// never registered (R10).
        discard: bool,
    }
    let mut top: Vec<Statement> = Vec::new();
    let mut subs: HashMap<String, SubcktDefinition> = HashMap::new();
    let mut stack: Vec<Draft> = Vec::new();

    for stmt in lines {
        if stmt.first.eq_ignore_ascii_case(".subckt") {
            let (name, ports, formals) = match parse_subckt_line(&stmt.rest, stmt.line) {
                Ok(v) => v,
                Err(e) => match collector.handle(e) {
                    Some(e) => return Err(e),
                    None => {
                        stack.push(Draft {
                            discard: true,
                            line: stmt.line,
                            ..Default::default()
                        });
                        continue;
                    }
                },
            };
            // A name already defined (or still open, nested same-name) is
            // an error at this (second) `.subckt` line. Discarded drafts do
            // not reserve names.
            if subs.contains_key(&name) || stack.iter().any(|d| !d.discard && d.name == name) {
                match collector.handle(Error::at(
                    format!("duplicate subcircuit name '{name}'"),
                    stmt.line,
                )) {
                    Some(e) => return Err(e),
                    None => {
                        stack.push(Draft {
                            discard: true,
                            line: stmt.line,
                            ..Default::default()
                        });
                        continue;
                    }
                }
            }
            stack.push(Draft {
                name,
                line: stmt.line,
                ports,
                formals,
                ..Default::default()
            });
        } else if stmt.first.eq_ignore_ascii_case(".ends") {
            let Some(d) = stack.pop() else {
                match collector.handle(Error::at("misplaced .ends line", stmt.line)) {
                    Some(e) => return Err(e),
                    None => continue,
                }
            };
            if d.discard {
                continue;
            }
            subs.insert(
                d.name.clone(),
                SubcktDefinition {
                    name: d.name,
                    ports: d.ports,
                    formals: d.formals,
                    models: d.models,
                    body: d.body,
                },
            );
        } else if let Some(d) = stack.last_mut() {
            // Inside a subcircuit body.
            if stmt.first.eq_ignore_ascii_case(".model") {
                // Body models stay in the body (renamed on expansion) and
                // are recorded for the model-reference rename.
                if let Some(name) = stmt.rest.first() {
                    d.models.push(name.clone());
                }
                d.body.push(stmt);
            } else if stmt.first.eq_ignore_ascii_case(".param") {
                // Body `.param` is subcircuit-local: its pairs are formals
                // with defaults (last definition wins, docs "T1b —
                // subcircuits"); the line itself is not part of the body.
                // A malformed line contributes no formals (collect mode).
                let pairs = match param_pairs(&stmt.rest, stmt.line) {
                    Ok(p) => p,
                    Err(e) => match collector.handle(e) {
                        Some(e) => return Err(e),
                        None => continue,
                    },
                };
                for (name, raw) in pairs {
                    add_formal(&mut d.formals, name, Some((raw, stmt.line)));
                }
            } else {
                d.body.push(stmt);
            }
        } else {
            top.push(stmt);
        }
    }

    // Unclosed definitions at EOF (C `find_ends` reports the first open
    // `.subckt` in fail-fast mode). Collect mode reports every
    // non-discarded open draft, earliest line first.
    if collector.collect {
        for d in stack.iter().filter(|d| !d.discard) {
            collector.handle(Error::at(
                format!("no .ends line for subcircuit '{}'", d.name),
                d.line,
            ));
        }
    } else if let Some(d) = stack.first() {
        return Err(Error::at(
            format!("no .ends line for subcircuit '{}'", d.name),
            d.line,
        ));
    }
    Ok((top, subs))
}

/// Parse a `.subckt` header line: the name, the leading bare port tokens,
/// and the formal parameters (inline `pname=value` pairs and/or the
/// case-sensitive `params:` block; a bare token after the first parameter
/// marker is a valueless formal).
fn parse_subckt_line(rest: &[String], line: u32) -> Result<(String, Vec<String>, Formals)> {
    let Some(first) = rest.first() else {
        return Err(Error::at(
            format!("not a valid subcircuit line: '{}'", rejoin(".subckt", rest)),
            line,
        ));
    };
    // No character-class validation of `<name>`: C extracts it as a
    // non-whitespace token without checks (`inp_fix_subckt`, `inpcom.c:3762`),
    // so `6N2P-EV` & co. are valid (docs "T1b — Grammar", R2).
    let mut ports: Vec<String> = Vec::new();
    let mut formals: Formals = Vec::new();
    let mut in_params = false;
    for token in &rest[1..] {
        if token == "params:" {
            // The literal lowercase keyword (C `strstr`, `inpcom.c:7894`):
            // starts the parameter block, is itself not a pair.
            in_params = true;
        } else if let Some(i) = token.find('=') {
            in_params = true;
            let (bare, inline) = (&token[..i], &token[i + 1..]);
            if !is_subckt_param_name(bare) {
                return Err(Error::at(
                    format!("invalid subcircuit parameter name '{bare}'"),
                    line,
                ));
            }
            add_formal(
                &mut formals,
                bare.to_string(),
                if inline.is_empty() {
                    None
                } else {
                    Some((inline.to_string(), line))
                },
            );
        } else if in_params {
            // A bare token after the first parameter marker: a valueless
            // formal.
            if !is_subckt_param_name(token) {
                return Err(Error::at(
                    format!("invalid subcircuit parameter name '{token}'"),
                    line,
                ));
            }
            add_formal(&mut formals, token.clone(), None);
        } else {
            // A leading bare token: a formal port.
            ports.push(token.clone());
        }
    }
    Ok((first.clone(), ports, formals))
}

/// A subcircuit parameter name: any non-empty token. C validates nothing
/// (`skip_back_non_ws` around `=`, `inpcom.c:3762`); the tokenizer already
/// guarantees whitespace-free, so only the empty name (a `=5` pair token)
/// is rejected — a defensive guard for name-based binding (docs "T1b —
/// Grammar", R2).
fn is_subckt_param_name(name: &str) -> bool {
    !name.is_empty()
}

/// Add or replace a formal parameter (last definition wins).
fn add_formal(formals: &mut Formals, name: String, default: Option<(String, u32)>) {
    if let Some(f) = formals.iter_mut().find(|(n, _)| *n == name) {
        f.1 = default;
    } else {
        formals.push((name, default));
    }
}
