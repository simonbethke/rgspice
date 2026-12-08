use std::collections::{HashMap, HashSet};

use crate::error::{Error, Result};
use crate::netlist::Instance;

use super::{
    devices::value_expression_start,
    empty_set,
    params::{param_pairs, param_value, parametric_cycle_error, resolve_items},
    rejoin, split_token, Collector, ParamContext, Statement,
};

/// The resolved parameter context of one flattened statement (T1b): the
/// global `.param` table with the instance's formal values on top.
pub(crate) struct FormalContext {
    /// The subcircuit the context was created for.
    subckt: String,
    /// The instance refdes, as written on the `X` line.
    refdes: String,
    /// The 1-based line of the `X` instance (reported for a valueless
    /// formal used in the body).
    x_line: u32,
    /// The global table plus the resolved formal values.
    params: HashMap<String, f64>,
    /// Formal names with no instance value, no default, and no global
    /// `.param` definition (an error when used in the body).
    unvalued: HashSet<String>,
}

/// One statement of the flattened deck (T1b) with the formal context of
/// its `X` instance (None = top level).
#[derive(Clone)]
pub(crate) struct FlatStatement {
    pub(crate) stmt: Statement,
    pub(crate) ctx: Option<usize>,
}

/// The flattened deck (T1b): the top-level statements in order with every
/// `X` instance replaced by a renamed copy of its subcircuit body.
pub(crate) struct FlatDeck {
    pub(crate) stmts: Vec<FlatStatement>,
    pub(crate) ctxs: Vec<FormalContext>,
    /// The expanded `X` instances in expansion order (R17 pin currents).
    pub(crate) instances: Vec<Instance>,
}

/// The formal parameters of a subcircuit: `(name, default)` pairs, where
/// a default is `(raw value token, declaration line)` and `None` means
/// the formal has no default.
type Formals = Vec<(String, Option<(String, u32)>)>;

/// A `.subckt` definition collected in the structural pass (T1b).
pub(crate) struct SubcktDefinition {
    /// The subcircuit name (case-sensitive, letter-start).
    name: String,
    /// The formal port names, in order.
    ports: Vec<String>,
    /// The formal parameters `(name, default)`, in order of first
    /// appearance: the `.subckt`-line formals first, then the body
    /// `.param` pairs; last definition wins per name. A default is the
    /// raw value token and its declaration line.
    formals: Formals,
    /// The names of the `.model` lines in the body (the model-reference
    /// rename applies to body models only).
    models: Vec<String>,
    /// The body statements (device lines, `.model` lines, other dot
    /// lines); the body `.param` lines and the nested `.subckt` blocks
    /// are excluded (the latter are their own definitions).
    body: Vec<Statement>,
}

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

/// The value-lookup context of a flattened statement (T1b): the instance
/// context when present, the global `.param` table otherwise.
pub(crate) fn param_ctx_for<'a>(
    ctx: Option<usize>,
    ctxs: &'a [FormalContext],
    params: &'a HashMap<String, f64>,
) -> ParamContext<'a> {
    match ctx {
        Some(i) => {
            let c = &ctxs[i];
            ParamContext {
                params: &c.params,
                unvalued: &c.unvalued,
                error: Some((c.subckt.as_str(), c.refdes.as_str(), c.x_line)),
            }
        }
        None => ParamContext {
            params,
            unvalued: empty_set(),
            error: None,
        },
    }
}

/// The subcircuit expander (T1b): replaces `X` instances with renamed
/// copies of their subcircuit bodies, recursively. Single-pass recursion
/// reproduces the observable result of C's repeated `doit` passes
/// (`subckt.c:586-784`); the instance chain is the incoming chain plus
/// the refdes as written.
pub(crate) struct Expander<'a> {
    pub(crate) defs: &'a HashMap<String, SubcktDefinition>,
    /// The top-level `.param` table (substitutes bare names in formal
    /// defaults and `X` overrides).
    pub(crate) params: &'a HashMap<String, f64>,
    /// The top-level `.model` names of BJT type (`npn`/`pnp`): a BJT 4th
    /// token referring to one is the model, not the substrate node.
    pub(crate) global_bjt_models: &'a HashSet<String>,
    /// The instance chains already expanded (duplicate-name detection).
    pub(crate) seen: HashSet<String>,
    /// The subcircuit names on the current expansion stack (recursion).
    pub(crate) stack: Vec<String>,
    /// The formal contexts of the expanded instances.
    pub(crate) ctxs: Vec<FormalContext>,
    /// The expanded `X` instances in expansion order (R17 pin currents);
    /// a nested instance is pushed by the parent's `emit_body`, so parents
    /// precede children.
    pub(crate) instances: Vec<Instance>,
    /// The flattened statements, in deck order.
    pub(crate) out: Vec<FlatStatement>,
    /// The active error collector (R10): fail-fast hands the first error
    /// back, collect mode records it and the callers recover per instance.
    pub(crate) collector: &'a mut Collector,
}

impl<'a> Expander<'a> {
    /// Expand the top deck (the `.subckt` blocks already collected): the
    /// top-level `X` instances are expanded in place, the other lines
    /// (devices, `.model`, `.title`, `.op`, …) pass through unchanged;
    /// the top-level `.param` and `.options` lines were applied before the
    /// expansion and are skipped.
    pub(crate) fn run(mut self, top: Vec<Statement>) -> Result<FlatDeck> {
        for stmt in top {
            let is_dot = stmt.first.starts_with('.');
            if is_dot && stmt.first.eq_ignore_ascii_case(".param") {
                continue; // applied before the expansion
            }
            if is_dot && stmt.first.eq_ignore_ascii_case(".options") {
                continue; // applied before the expansion
            }
            if !is_dot && is_inst_token(&stmt.first) {
                // Top-level actuals: the bare tokens except the subname
                // (the renaming is an identity for an empty chain).
                let bare_len = stmt
                    .rest
                    .iter()
                    .position(|t| t == "params:" || t.contains('='))
                    .unwrap_or(stmt.rest.len());
                let actuals: Vec<String> = stmt.rest[..bare_len]
                    .iter()
                    .take(bare_len.saturating_sub(1))
                    .cloned()
                    .collect();
                // Collect mode (R10): a failed top-level instance is
                // recorded and skipped; the rest of the deck still
                // expands. Fail-fast returns the error unchanged.
                if let Err(e) = self.expand_x(&stmt, "", &actuals) {
                    match self.collector.handle(e) {
                        Some(e) => return Err(e),
                        None => continue,
                    }
                }
            } else {
                self.out.push(FlatStatement { stmt, ctx: None });
            }
        }
        Ok(FlatDeck {
            stmts: self.out,
            ctxs: self.ctxs,
            instances: self.instances,
        })
    }

    /// Expand one `X` instance (T1b, `doit` pass 2): the subname is the
    /// last bare token, the `actuals` are the already-renamed port nodes
    /// of the enclosing context, the pairs (from the first `=`/`params:`
    /// token) are the name-based parameter overrides; a pair whose name
    /// is not a formal is injected into the instance scope instead (R5).
    fn expand_x(&mut self, stmt: &Statement, chain: &str, actuals: &[String]) -> Result<()> {
        let refdes = stmt.first.as_str();
        let new_chain = if chain.is_empty() {
            refdes.to_string()
        } else {
            format!("{chain}.{refdes}")
        };

        // The subname: the last bare token (an empty bare region is the
        // empty subname, `unknown subcircuit ''`).
        let bare_len = stmt
            .rest
            .iter()
            .position(|t| t == "params:" || t.contains('='))
            .unwrap_or(stmt.rest.len());
        let subname = stmt.rest[..bare_len]
            .last()
            .map(|t| t.as_str())
            .unwrap_or("");
        // The subcircuit-existence check precedes the pair validation, so an
        // instance of an undefined subcircuit reports the root cause
        // (docs "T1b — errors", ordering within one `X` line).
        let Some(def) = self.defs.get(subname) else {
            return Err(Error::at(
                format!("unknown subcircuit '{subname}'"),
                stmt.line,
            ));
        };
        // The overrides: the pair tokens (a `params:` marker is skipped). A
        // pair whose name is not a formal is injected into the instance
        // scope instead (R5, docs "T1b — subcircuits"): a valued pair binds
        // the instance value in the body; a valueless one follows the
        // valueless-formal path (global fallback / `has no value`).
        let mut overrides: Vec<(String, String)> = Vec::new();
        let mut injected: Vec<(String, Option<String>)> = Vec::new();
        if let Some(i) =
            (0..stmt.rest.len()).find(|&j| stmt.rest[j] == "params:" || stmt.rest[j].contains('='))
        {
            for t in &stmt.rest[i..] {
                if t == "params:" {
                    continue;
                }
                let (bare, inline) = split_token(t);
                let is_formal = def.formals.iter().any(|(n, _)| n == bare);
                if !is_formal {
                    let val = inline.filter(|v| !v.is_empty()).map(str::to_string);
                    injected.push((bare.to_string(), val));
                    continue;
                }
                if let Some(v) = inline {
                    if !v.is_empty() {
                        overrides.push((bare.to_string(), v.to_string()));
                    }
                }
            }
        }

        if actuals.len() < def.ports.len() {
            return Err(Error::at(
                format!(
                    "too few actual ports for subcircuit '{}' (instance '{}')",
                    def.name, refdes
                ),
                stmt.line,
            ));
        }
        if actuals.len() > def.ports.len() {
            return Err(Error::at(
                format!(
                    "too many actual ports for subcircuit '{}' (instance '{}')",
                    def.name, refdes
                ),
                stmt.line,
            ));
        }
        if self.stack.contains(&def.name) {
            return Err(Error::at(
                format!(
                    "infinite subcircuit recursion: '{}' (instance '{}')",
                    def.name, refdes
                ),
                stmt.line,
            ));
        }
        if !self.seen.insert(new_chain.clone()) {
            return Err(Error::at(
                format!("duplicate device name '{new_chain}'"),
                stmt.line,
            ));
        }

        // The formal resolution (docs "R6 — `.subckt` formals and `X`
        // instances"; precedence unchanged: instance override > subcircuit
        // default > global `.param`).
        let mut ctx_params: HashMap<String, f64> = self.params.clone();
        let mut unvalued: HashSet<String> = HashSet::new();

        // Phase 1 — overrides and valued injections (errors at the `X`
        // line): the overrides resolve first, in formal declaration order,
        // then the injections in pair order, each via `param_value` against
        // the global top-level table only — they may not reference a formal
        // default or another instance-provided value. A valueless injection
        // falls back to the global scope, else to the has-no-value path at
        // the `X` line.
        for (name, _) in &def.formals {
            if let Some((_, raw)) = overrides.iter().find(|(n, _)| n == name) {
                ctx_params.insert(name.clone(), param_value(raw, self.params, stmt.line)?);
            }
        }
        for (name, val) in &injected {
            match val {
                Some(raw) => {
                    let value = param_value(raw, self.params, stmt.line)?;
                    ctx_params.insert(name.clone(), value);
                }
                None => {
                    if !ctx_params.contains_key(name) {
                        unvalued.insert(name.clone());
                    }
                }
            }
        }

        // Phase 2 — formal defaults (errors at each default's declaration
        // line): formals without an override but with a default resolve
        // iteratively to a fixed point (same algorithm and cycle rule as the
        // top-level table, deck order = formal declaration order) against
        // the scope built so far, so a default may reference an
        // instance-provided value or a global parameter. A default
        // referencing a valueless formal reports `unknown parameter ...` at
        // the default's declaration line (the has-no-value check applies
        // only where the value is used in the body).
        let mut pending: Vec<(String, String, u32)> = Vec::new();
        for (name, default) in &def.formals {
            let has_override = overrides.iter().any(|(n, _)| n == name);
            match default {
                Some((raw, decl_line)) if !has_override => {
                    pending.push((name.clone(), raw.clone(), *decl_line));
                }
                // A valueless formal without a global of the same name is
                // valueless: the body usage reports `has no value` at the
                // `X` line.
                None if !has_override && !ctx_params.contains_key(name) => {
                    unvalued.insert(name.clone());
                }
                _ => {}
            }
        }
        let (resolved, stuck) = resolve_items(&pending, &ctx_params);
        if !stuck.is_empty() {
            // A cycle wins over value errors (docs "R6 — errors").
            let stuck_items: Vec<(String, String, u32)> =
                stuck.iter().map(|(i, _)| pending[*i].clone()).collect();
            if let Some(e) = parametric_cycle_error(&stuck_items) {
                return Err(e);
            }
            return Err(stuck[0].1.clone());
        }
        for (name, value) in resolved {
            ctx_params.insert(name, value);
        }

        let ctx_idx = self.ctxs.len();
        self.ctxs.push(FormalContext {
            subckt: def.name.clone(),
            refdes: refdes.to_string(),
            x_line: stmt.line,
            params: ctx_params,
            unvalued,
        });

        // R17: record the instance (chain + pins in `.SUBCKT` port order)
        // before emitting the body, so a nested instance (pushed by this
        // `emit_body`) follows its parent in expansion order.
        self.instances.push(Instance {
            chain: new_chain.clone(),
            pins: def
                .ports
                .iter()
                .zip(actuals.iter())
                .map(|(f, a)| (f.clone(), a.clone()))
                .collect(),
        });

        // Emit the body (the formal port -> actual map for the node
        // rename).
        let port_map: Vec<(String, String)> = def
            .ports
            .iter()
            .zip(actuals.iter())
            .map(|(f, a)| (f.clone(), a.clone()))
            .collect();
        self.stack.push(def.name.clone());
        self.emit_body(def, &new_chain, &port_map, ctx_idx)?;
        self.stack.pop();
        Ok(())
    }

    /// Emit the body of one instance: the `X` lines are expanded
    /// recursively (their actuals renamed through this context first),
    /// the `.model` lines are renamed to `<chain>:<name>`, the other dot
    /// lines pass through, and the device lines are renamed.
    fn emit_body(
        &mut self,
        def: &SubcktDefinition,
        chain: &str,
        port_map: &[(String, String)],
        ctx_idx: usize,
    ) -> Result<()> {
        for stmt in &def.body {
            if stmt.first.starts_with('.') {
                if stmt.first.eq_ignore_ascii_case(".model") {
                    let mut ns = stmt.clone();
                    if let Some(name) = ns.rest.first_mut() {
                        *name = format!("{chain}:{name}");
                    }
                    self.out.push(FlatStatement {
                        stmt: ns,
                        ctx: Some(ctx_idx),
                    });
                } else {
                    self.out.push(FlatStatement {
                        stmt: stmt.clone(),
                        ctx: None,
                    });
                }
            } else if is_inst_token(&stmt.first) {
                // A nested instance: rename the actual port tokens through
                // this context (the formal ports and the internal nodes),
                // then expand.
                let bare_len = stmt
                    .rest
                    .iter()
                    .position(|t| t == "params:" || t.contains('='))
                    .unwrap_or(stmt.rest.len());
                let actuals: Vec<String> = stmt.rest[..bare_len]
                    .iter()
                    .take(bare_len.saturating_sub(1))
                    .map(|t| rename_node(t, chain, port_map))
                    .collect();
                // Collect mode (R10): a failed nested instance is recorded
                // and skipped; the rest of the body still emits.
                if let Err(e) = self.expand_x(stmt, chain, &actuals) {
                    match self.collector.handle(e) {
                        Some(e) => return Err(e),
                        None => continue,
                    }
                }
            } else {
                let ns = rename_device(stmt, chain, port_map, &def.models, self.global_bjt_models);
                self.out.push(FlatStatement {
                    stmt: ns,
                    ctx: Some(ctx_idx),
                });
            }
        }
        Ok(())
    }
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
fn rename_device(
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
