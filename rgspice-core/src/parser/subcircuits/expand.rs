//! The `X`-instance expander (T1b): single-pass recursion that replaces
//! `X` instances with renamed copies of their subcircuit bodies, with the
//! R6 two-phase formal resolution and the R10 collect-mode recovery.

use std::collections::{HashMap, HashSet};

use crate::error::{Error, Result};
use crate::netlist::Instance;
use crate::parser::params::{param_value, parametric_cycle_error, resolve_items};
use crate::parser::{split_token, Collector, Statement};

use super::rename::{is_inst_token, rename_device, rename_node};
use super::{FlatDeck, FlatStatement, FormalContext, SubcktDefinition};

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
