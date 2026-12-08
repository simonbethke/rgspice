//! Netlist parsing (stages S1–S2, T1a, T1b). The grammar is normative in
//! `docs/netlist-subset.md`; device semantics are C-verified against
//! `ngspice-ngspice/`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::expression;
use crate::netlist::{
    Bjt, BjtModel, Cccs, Circuit, Cvcs, Device, Diode, DiodeModel, Element, ElementKind,
    ExpressionSource, Instance, Jfet, JfetModel, Model, ModelDef, Mutual, NodeRef, Switch,
    SwitchModel, Vccs, Vvcs,
};
use crate::options::{self, Options};
use crate::value::{brace_param, is_param_name, value_with_params};

/// Degrees Celsius to kelvin (CtoK).
const C_TO_K: f64 = 273.15;

/// The maximum number of errors kept in collect mode (R10, docs "R10 —
/// Multi-error collection at the parse level"): the first 50 distinct
/// errors; later ones are dropped (parsing continues).
const MAX_COLLECTED_ERRORS: usize = 50;

/// Error handling of one `parse_impl` run (R10, docs "R10 — Multi-error
/// collection at the parse level"). Fail-fast mode (`collect == false`)
/// hands the first error back to the caller, exactly like the `?`
/// operator did before; collect mode records every error — deduplicated
/// by `(message, line)`, capped at `MAX_COLLECTED_ERRORS` — and lets the
/// caller recover (skip the offending line/instance) and continue.
struct Collector {
    collect: bool,
    errors: Vec<Error>,
}

impl Collector {
    /// The fail-fast collector (the unchanged default of `parse`).
    fn fail_fast() -> Self {
        Self {
            collect: false,
            errors: Vec::new(),
        }
    }

    /// The collecting collector of `parse_collect`.
    fn collecting() -> Self {
        Self {
            collect: true,
            errors: Vec::new(),
        }
    }

    /// Handle one parse error. Fail-fast: `Some(e)` — the caller returns
    /// it. Collect mode: the error is recorded (unless an identical
    /// `(message, line)` pair or the 50-error cap applies) and `None` is
    /// returned — the caller recovers and continues.
    fn handle(&mut self, e: Error) -> Option<Error> {
        if !self.collect {
            return Some(e);
        }
        let distinct = self
            .errors
            .iter()
            .all(|x| x.message != e.message || x.line != e.line);
        if distinct && self.errors.len() < MAX_COLLECTED_ERRORS {
            self.errors.push(e);
        }
        None
    }
}

/// A logical netlist line: first token plus the rest, with the 1-based
/// physical line where it began (used for error reporting).
#[derive(Clone)]
struct Statement {
    first: String,
    rest: Vec<String>,
    line: u32,
}

/// The device prefix (case-insensitive) and the name remainder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DevicePrefix {
    /// A linear S1 element.
    Lin(ElementKind),
    /// A diode (S2).
    Diode,
    /// A BJT (S2).
    Bjt,
    /// A JFET (R8).
    Jfet,
    /// A voltage-controlled switch (S2).
    Switch,
    /// A current-controlled voltage source (T1a).
    Cvcs,
    /// A voltage-controlled voltage source (T1a).
    Vvcs,
    /// A voltage-controlled current source (T1a).
    Vccs,
    /// A current-controlled current source (T1a).
    Cccs,
    /// A mutual inductance coupling (R11).
    Mutual,
}

/// A `.model` line collected in pass A (validated in pass 2a).
struct ModelLine {
    name: String,
    rest: Vec<String>,
    line: u32,
    /// The formal-parameter context the line was emitted from by the
    /// subcircuit expander (T1b); None for a top-level line.
    ctx: Option<usize>,
}

/// What a dot-statement did.
enum DotKind {
    /// A regular statement (title / op / end).
    Other,
    /// A `.model <name> …` line; the parameters follow the name.
    Model { name: String },
    /// A `.options` line; deferred until the `.param` table is built
    /// (T1a, docs "T1a — .param", error precedence).
    Options,
    /// A `.param` line; deferred until pass 1 is complete (T1a).
    Param,
}

/// The context of the line being parsed (selects the missing-value error).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    Model,
    Device,
}

/// The resolved parameter context of one flattened statement (T1b): the
/// global `.param` table with the instance's formal values on top.
struct FormalContext {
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

/// The value-lookup context for one flattened statement (T1b): the T1a
/// substitution with the instance's formal values and the valueless-formal
/// check (reported at the `X` line, docs "T1b — errors").
struct ParamContext<'a> {
    params: &'a HashMap<String, f64>,
    unvalued: &'a HashSet<String>,
    /// `(subckt, refdes, X line)` for a statement flattened from a body.
    error: Option<(&'a str, &'a str, u32)>,
}

impl<'a> ParamContext<'a> {
    /// A value at a value position: a valueless formal of the enclosing
    /// instance is an error at the `X` line (bare name or `{name}` brace,
    /// R3); otherwise the T1a substitution applies.
    fn value(&self, token: &str, line: u32) -> Result<f64> {
        // The brace check runs first so an unterminated `{` errors
        // before any lookup (docs "R3 — brace substitution").
        let name = match brace_param(token, line)? {
            Some(n) if !n.is_empty() => n,
            _ if is_param_name(token) => token,
            _ => "",
        };
        self.check_valueless(name)?;
        value_with_params(token, self.params, line)
    }

    /// The valueless-formal check for a bare name (R3 expression folding):
    /// a valueless formal of the enclosing instance is an error at the `X`
    /// line (docs "T1b — errors"); any other name (including "") passes,
    /// leaving the lookup to the caller.
    fn check_valueless(&self, name: &str) -> Result<()> {
        if name.is_empty() {
            return Ok(());
        }
        if let Some((sc, rd, xl)) = self.error {
            if self.unvalued.contains(name) {
                return Err(Error::at(
                    format!("subcircuit '{sc}' parameter '{name}' has no value (instance '{rd}')"),
                    xl,
                ));
            }
        }
        Ok(())
    }
}

/// One statement of the flattened deck (T1b) with the formal context of
/// its `X` instance (None = top level).
#[derive(Clone)]
struct FlatStatement {
    stmt: Statement,
    ctx: Option<usize>,
}

/// The flattened deck (T1b): the top-level statements in order with every
/// `X` instance replaced by a renamed copy of its subcircuit body.
struct FlatDeck {
    stmts: Vec<FlatStatement>,
    ctxs: Vec<FormalContext>,
    /// The expanded `X` instances in expansion order (R17 pin currents).
    instances: Vec<Instance>,
}

/// The formal parameters of a subcircuit: `(name, default)` pairs, where
/// a default is `(raw value token, declaration line)` and `None` means
/// the formal has no default.
type Formals = Vec<(String, Option<(String, u32)>)>;

/// A `.subckt` definition collected in the structural pass (T1b).
struct SubcktDefinition {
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

/// Parse a full netlist into a validated `Circuit`.
///
/// Pipeline (faithful to the C pass1/pass2 split): the `.include`/`.inc`/
/// `.lib` lines are spliced at the text level first (R4, docs "Includes");
/// the logical lines are then split into the top deck and the `.subckt`
/// definitions (T1b);
/// the top-level `.param` table (last definition wins; expression values
/// resolved to a fixed point, R6) is built, then the top-level `.options`
/// lines are applied — both before any value is parsed (T1a error
/// precedence). The `X` instances are then expanded
/// (flattened, T1b) into a plain deck; pass A collects the `.model` lines
/// (in flattened-deck order, with their parameter context) and the body
/// `.options` lines, pass 2a resolves every model and pass 2b the device
/// lines. A final post-pass checks the controlled sources (`H`/`E`
/// shorted, `H`/`F` control lookup).
pub fn parse(input: &str) -> Result<Circuit> {
    parse_impl(input, &mut Collector::fail_fast())
}

/// R10 — multi-error collection at the parse level (docs "R10 —
/// Multi-error collection at the parse level"): like [`parse`], but every
/// parse error is collected instead of the first one aborting. Recovery
/// skips the offending logical line/instance and continues; the returned
/// errors are sorted by deck line (stable; entries without a line sort
/// first), deduplicated by `(message, line)`, and capped at
/// [`MAX_COLLECTED_ERRORS`]. An `Err` never carries a partial circuit —
/// on success the circuit is complete.
pub(crate) fn parse_collect(input: &str) -> std::result::Result<Circuit, Vec<Error>> {
    let mut collector = Collector::collecting();
    let circuit = parse_impl(input, &mut collector);
    let mut errors = collector.errors;
    // An error that did not go through the collector (resolve_controls'
    // internal-error branch, the include-depth limit) still propagates in
    // collect mode and joins the collected list.
    if let Err(e) = &circuit {
        let distinct = errors
            .iter()
            .all(|x| x.message != e.message || x.line != e.line);
        if distinct && errors.len() < MAX_COLLECTED_ERRORS {
            errors.push(e.clone());
        }
    }
    if !errors.is_empty() {
        errors.sort_by_key(|e| e.line.unwrap_or(0));
        return Err(errors);
    }
    match circuit {
        Ok(circuit) => Ok(circuit),
        Err(e) => Err(vec![e]),
    }
}

/// The parse pipeline (include splice → logical lines → subcircuit
/// collection → `.param`/`.options` → `X` expansion → passes A/2a/2b →
/// controlled-source post-pass). `collector` selects fail-fast (the first error
/// aborts, exactly like `?` did) or collect mode (R10: every error is
/// recorded via [`Collector`] and the offending line/instance is skipped).
fn parse_impl(input: &str, collector: &mut Collector) -> Result<Circuit> {
    let mut circuit = Circuit::default();

    // R4: the text-level include splice runs before everything else, so an
    // include error precedes any parse error (docs "Includes").
    let input = splice_includes(input, collector)?;

    // T1b: the structural subcircuit pass runs first (a subcircuit error
    // precedes every other error, docs "T1b — errors").
    let lines = logical_lines(&input, collector)?;
    let (top, subs) = collect_subckts(lines, collector)?;

    // T1a/R6: the top-level `.param` lines are collected (deck order,
    // last definition wins) and resolved to a fixed point, then the
    // top-level `.options` lines are applied (deck order) — before any
    // value is parsed (T1a error precedence).
    let mut param_entries: Vec<ParamEntry> = Vec::new();
    let mut option_stmts: Vec<Statement> = Vec::new();
    for stmt in &top {
        if stmt.first.starts_with('.') {
            match stmt.first.to_ascii_lowercase().as_str() {
                ".param" => param_entries.extend(param_line_entries(stmt)),
                ".options" => option_stmts.push(stmt.clone()),
                _ => {}
            }
        }
    }
    let params = finalize_params(param_entries, collector)?;
    for stmt in &option_stmts {
        if let Err(e) = options::apply_opts(&stmt.rest, &mut circuit.options, stmt.line, &params) {
            match collector.handle(e) {
                Some(e) => return Err(e),
                None => continue,
            }
        }
    }

    // T1b: expand the `X` instances (deck order) into the flattened deck.
    let global_bjt_models: HashSet<String> = top
        .iter()
        .filter(|stmt| stmt.first.eq_ignore_ascii_case(".model") && stmt.rest.len() >= 2)
        // Case-insensitive like the `.model` type dispatch (R7).
        .filter(|stmt| matches!(stmt.rest[1].to_ascii_lowercase().as_str(), "npn" | "pnp"))
        .map(|stmt| stmt.rest[0].clone())
        .collect();
    let deck = Expander {
        defs: &subs,
        params: &params,
        global_bjt_models: &global_bjt_models,
        seen: HashSet::new(),
        stack: Vec::new(),
        ctxs: Vec::new(),
        instances: Vec::new(),
        out: Vec::new(),
        collector: &mut *collector,
    }
    .run(top)?;

    // Pass A over the flattened deck: dispatch the dot statements (title /
    // op / unsupported), collect the `.model` lines (name validation,
    // duplicates, in flattened-deck order, with their parameter context),
    // and collect the body `.options` lines. The top-level `.param` and
    // `.options` lines were applied above and are not in the deck; body
    // `.param` lines became formals during collection.
    let mut model_lines: Vec<ModelLine> = Vec::new();
    let mut device_stmts: Vec<FlatStatement> = Vec::new();
    let mut body_option_stmts: Vec<Statement> = Vec::new();
    for fs in &deck.stmts {
        let stmt = &fs.stmt;
        if stmt.first.starts_with('.') {
            let kind = match dot_statement(&mut circuit, stmt) {
                Ok(k) => k,
                Err(e) => match collector.handle(e) {
                    Some(e) => return Err(e),
                    None => continue,
                },
            };
            match kind {
                DotKind::Other => {}
                DotKind::Model { name } => {
                    if !is_valid_model_name(&name) {
                        match collector
                            .handle(Error::at(format!("invalid model name '{name}'"), stmt.line))
                        {
                            Some(e) => return Err(e),
                            None => continue,
                        }
                    }
                    if model_lines.iter().any(|m| m.name == name) {
                        match collector.handle(Error::at(
                            format!("duplicate model name '{name}'"),
                            stmt.line,
                        )) {
                            Some(e) => return Err(e),
                            None => continue,
                        }
                    }
                    model_lines.push(ModelLine {
                        name,
                        rest: stmt.rest[1..].to_vec(),
                        line: stmt.line,
                        ctx: fs.ctx,
                    });
                }
                DotKind::Options => body_option_stmts.push(stmt.clone()),
                DotKind::Param => {} // unreachable (see above)
            }
        } else {
            device_stmts.push(fs.clone());
        }
    }

    // The body `.options` lines (global `.param` substitution; accepted
    // edge, docs "T1b — subcircuits").
    for stmt in &body_option_stmts {
        if let Err(e) = options::apply_opts(&stmt.rest, &mut circuit.options, stmt.line, &params) {
            match collector.handle(e) {
                Some(e) => return Err(e),
                None => continue,
            }
        }
    }

    // Pass 2a: resolve and validate all models (flattened-deck order).
    let mut models: Vec<Model> = Vec::with_capacity(model_lines.len());
    for ml in &model_lines {
        let param_ctx = param_ctx_for(ml.ctx, &deck.ctxs, &params);
        let def = match parse_model(
            &ml.name,
            &ml.rest,
            ml.line,
            &circuit.options,
            &param_ctx,
            &mut circuit.warnings,
        ) {
            Ok(d) => d,
            Err(e) => match collector.handle(e) {
                Some(e) => return Err(e),
                None => continue,
            },
        };
        models.push(Model {
            name: ml.name.clone(),
            def,
        });
    }

    // Pass 2b: resolve the device lines (duplicate names over the whole
    // flattened deck; line numbers kept for the controlled-source
    // post-pass). In collect mode a failed device line is skipped — its
    // name stays reserved in `seen` (documented edge, docs R10).
    let mut seen: HashSet<String> = HashSet::new();
    let mut device_lines: Vec<u32> = Vec::new();
    for fs in &device_stmts {
        let param_ctx = param_ctx_for(fs.ctx, &deck.ctxs, &params);
        match device(&mut circuit, &mut seen, &models, &param_ctx, &fs.stmt) {
            Ok(()) => device_lines.push(fs.stmt.line),
            Err(e) => match collector.handle(e) {
                Some(e) => return Err(e),
                None => continue,
            },
        }
    }
    circuit.models = models;
    // R17: the expanded `X` instances (chain + pins), in expansion order.
    circuit.instances = deck.instances;

    // Post-pass (T1a): shorted `H`/`E` checks and the `H`/`F`
    // control-source resolution (forward references are valid).
    resolve_controls(&mut circuit, &device_lines, collector)?;
    // Post-pass (R11): `K` reference validation (forward references valid).
    resolve_mutual(&circuit, &device_lines, collector)?;
    Ok(circuit)
}

/// Parse the `name=value` pairs of a `.param`-grammar line (simple form,
/// T1a): the pairs separated by whitespace and/or `;` (the detached form
/// `name = value` is accepted), as `(name, raw value token)`. The value is
/// returned un-parsed so the caller picks the substitution context (T1b).
fn param_pairs(rest: &[String], line: u32) -> Result<Vec<(String, String)>> {
    let malformed = || {
        Err(Error::at(
            format!("invalid .param line: '{}'", rejoin(".param", rest)),
            line,
        ))
    };
    // `;` separates pairs (C lexer: `;` is a solo token), so the tokens
    // are first expanded on `;` (docs "T1a — .param").
    let mut tokens: Vec<&str> = Vec::new();
    for t in rest {
        for part in t.split(';') {
            if !part.is_empty() {
                tokens.push(part);
            }
        }
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        let (bare, inline) = split_token(token);
        if !is_param_name(bare) {
            return Err(Error::at(format!("invalid parameter name '{bare}'"), line));
        }
        let value = if let Some(v) = inline {
            if v.is_empty() {
                return malformed();
            }
            v.to_string()
        } else if tokens.get(i + 1) == Some(&"=") {
            // Detached form: `name = value`.
            match tokens.get(i + 2) {
                Some(v) => {
                    i += 2;
                    v.to_string()
                }
                None => return malformed(),
            }
        } else {
            return malformed();
        };
        out.push((bare.to_string(), value));
        i += 1;
    }
    if out.is_empty() {
        return malformed();
    }
    Ok(out)
}

/// One entry of the top-level `.param` table (R6, docs "R6 — top-level
/// `.param` table"): a `name=value` pair awaiting resolution — `error` is the
/// error of its latest resolution attempt (`Some` exactly while the pair is
/// unresolved) — or a structurally invalid `.param` line, recorded for
/// finalization instead of aborting the collection.
enum ParamEntry {
    /// A `name=value` pair; the raw value token is un-parsed (R6).
    Pair {
        name: String,
        raw: String,
        line: u32,
        error: Option<Error>,
    },
    /// A structurally invalid `.param` line (its own error, in deck order).
    Bad(Error),
}

/// Collect one top-level `.param` line into table entries (R6): the pairs
/// become `Pair` entries; a structurally invalid line becomes a single
/// `Bad` entry (the remaining pairs of the line are skipped — the per-line
/// abort inside `param_pairs` semantics is kept for one line).
fn param_line_entries(stmt: &Statement) -> Vec<ParamEntry> {
    match param_pairs(&stmt.rest, stmt.line) {
        Ok(pairs) => pairs
            .into_iter()
            .map(|(name, raw)| ParamEntry::Pair {
                name,
                raw,
                line: stmt.line,
                error: None,
            })
            .collect(),
        Err(e) => vec![ParamEntry::Bad(e)],
    }
}

/// Finalize the top-level `.param` table (R6, docs "R6 — top-level
/// `.param` table"): dedup (last definition wins, kept at the
/// first-appearance position), then resolve every pair value to a fixed
/// point (`param_value` against the table grown so far, so declaration
/// order is irrelevant). Error selection: a parametric cycle among the
/// stuck pairs wins over value errors; otherwise the first `Bad`/stuck
/// entry in deck order reports its own error.
fn finalize_params(
    raw_entries: Vec<ParamEntry>,
    collector: &mut Collector,
) -> Result<HashMap<String, f64>> {
    // Dedup: a redefined name replaces its entry in place (first-appearance
    // position, last definition wins — consistent with `add_formal`).
    let mut entries: Vec<ParamEntry> = Vec::new();
    let mut first: HashMap<String, usize> = HashMap::new();
    for e in raw_entries {
        if let ParamEntry::Pair { name, .. } = &e {
            if let Some(&i) = first.get(name) {
                entries[i] = e;
                continue;
            }
            first.insert(name.clone(), entries.len());
        }
        entries.push(e);
    }

    // Fixed point: repeated passes resolve every pair whose references are
    // all resolved; the table is final when a full pass resolves nothing
    // new. Each pass re-tries the unresolved pairs (forward references).
    let mut params: HashMap<String, f64> = HashMap::new();
    loop {
        let mut progressed = false;
        for e in entries.iter_mut() {
            if let ParamEntry::Pair {
                name,
                raw,
                line,
                error,
            } = e
            {
                if params.contains_key(name) {
                    continue;
                }
                match param_value(raw, &params, *line) {
                    Ok(v) => {
                        params.insert(name.clone(), v);
                        *error = None;
                        progressed = true;
                    }
                    Err(e) => *error = Some(e),
                }
            }
        }
        if !progressed {
            break;
        }
    }

    // A cycle wins over value errors (docs "R6").
    let stuck_items: Vec<(String, String, u32)> = entries
        .iter()
        .filter_map(|e| {
            if let ParamEntry::Pair {
                name,
                raw,
                line,
                error: Some(_),
            } = e
            {
                Some((name.clone(), raw.clone(), *line))
            } else {
                None
            }
        })
        .collect();
    if let Some(e) = parametric_cycle_error(&stuck_items) {
        match collector.handle(e) {
            Some(e) => return Err(e),
            // Collect mode: the cycle is recorded; every Bad/stuck error
            // is reported too, then parsing continues with the table that
            // holds only the resolved pairs.
            None => {
                report_param_errors(&entries, collector);
                return Ok(params);
            }
        }
    }
    if collector.collect {
        // Collect mode: every Bad/stuck entry in deck order reports its
        // own error; parsing continues with the resolved table.
        report_param_errors(&entries, collector);
        return Ok(params);
    }
    // Otherwise the first Bad/stuck entry in deck order reports.
    for e in &entries {
        match e {
            ParamEntry::Bad(error) => return Err(error.clone()),
            ParamEntry::Pair {
                error: Some(error), ..
            } => return Err(error.clone()),
            _ => {}
        }
    }
    Ok(params)
}

/// Collect mode (R10): report every `Bad`/stuck `.param` entry in deck
/// order through `collector` (dedup and cap apply).
fn report_param_errors(entries: &[ParamEntry], collector: &mut Collector) {
    for e in entries {
        match e {
            ParamEntry::Bad(error) => {
                collector.handle(error.clone());
            }
            ParamEntry::Pair {
                error: Some(error), ..
            } => {
                collector.handle(error.clone());
            }
            _ => {}
        }
    }
}

/// Resolve one `.param` value token against a scope map (R6, docs "R6 —
/// value resolution"): the plain S1 grammar first (`value_with_params`:
/// plain values with unit suffixes, defined bare names, defined `{brace}`
/// references), then — only when that fails — the expression grammar
/// (`expression::parse`/`expression::eval`) with a voltage closure that always errors
/// (a `.param` has no circuit context). When both stages fail, the stage-1
/// error is kept (`invalid value '<raw>'`).
fn param_value(raw: &str, scope: &HashMap<String, f64>, line: u32) -> Result<f64> {
    // The structural brace check runs before both stages: an unterminated
    // `{` must error here and never reach the expression fallback (where
    // the braces would be transparent).
    brace_param(raw, line)?;
    let stage1 = value_with_params(raw, scope, line);
    if let Ok(v) = stage1 {
        return Ok(v);
    }
    let tree = match expression::parse(raw) {
        Ok(t) => t,
        // Fails the expression grammar too: keep the stage-1 error.
        Err(_) => return stage1,
    };
    let no_voltages = |n: &str| -> std::result::Result<f64, expression::ExpressionError> {
        Err(expression::ExpressionError {
            msg: format!("node voltage '{n}' is not allowed in .param expressions"),
        })
    };
    let env = expression::Env {
        params: scope,
        voltages: &no_voltages,
    };
    expression::eval(&tree, &env).map_err(|e| Error::at(e.msg, line))
}

/// The parameter names referenced by a raw `.param` value token (R6 cycle
/// detection): the `Node::Param` names of the parsed expression, in
/// traversal order. A token that does not parse as an expression has no
/// references (its error is a value error, never a cycle member).
fn param_refs(raw: &str) -> Vec<String> {
    let Ok(tree) = expression::parse(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    collect_param_refs(&tree, &mut out);
    out
}

fn collect_param_refs(n: &expression::Node, out: &mut Vec<String>) {
    use expression::Node;
    match n {
        Node::Param(p) => out.push(p.clone()),
        Node::Neg(a) => collect_param_refs(a, out),
        Node::Plus(a, b)
        | Node::Minus(a, b)
        | Node::Times(a, b)
        | Node::Div(a, b)
        | Node::Pow(a, b) => {
            collect_param_refs(a, out);
            collect_param_refs(b, out);
        }
        Node::Cmp { a, b, .. } => {
            collect_param_refs(a, out);
            collect_param_refs(b, out);
        }
        Node::Tern { c, t, e } | Node::If { c, t, e } => {
            collect_param_refs(c, out);
            collect_param_refs(t, out);
            collect_param_refs(e, out);
        }
        Node::Func { args, .. } => {
            for a in args {
                collect_param_refs(a, out);
            }
        }
        // Constants and node references carry no parameter names.
        Node::Const(_) | Node::V1(_) | Node::V2(..) => {}
    }
}

/// R6 cycle detection over the **stuck** `.param` items (deck order, unique
/// names; docs "R6 — top-level `.param` table"): the first item whose
/// references reach itself starts a cycle; the error names its strongly
/// connected component — members in alphabetical order, each quoted,
/// `", "`-joined — reported at the line of the first cycle member in deck
/// order.
fn parametric_cycle_error(items: &[(String, String, u32)]) -> Option<Error> {
    if items.is_empty() {
        return None;
    }
    let idx: HashMap<&str, usize> = items
        .iter()
        .enumerate()
        .map(|(i, (n, _, _))| (n.as_str(), i))
        .collect();
    // Edges: item i → every stuck item whose name i references.
    let edges: Vec<Vec<usize>> = items
        .iter()
        .map(|(_, raw, _)| {
            param_refs(raw)
                .iter()
                .filter_map(|r| idx.get(r.as_str()).copied())
                .collect()
        })
        .collect();
    // Reachability from every item (BFS); n is the (small) stuck count. The
    // BFS starts from the item's *neighbors* (not the item itself), so an
    // item only reaches itself through a cycle of length >= 1 — a stuck item
    // without a cycle must not be reported as one.
    let n = items.len();
    let mut reach = vec![vec![false; n]; n];
    for start in 0..n {
        let mut seen = vec![false; n];
        let mut stack: Vec<usize> = Vec::new();
        for &v in &edges[start] {
            if !seen[v] {
                seen[v] = true;
                stack.push(v);
            }
        }
        while let Some(u) = stack.pop() {
            for &v in &edges[u] {
                if !seen[v] {
                    seen[v] = true;
                    stack.push(v);
                }
            }
        }
        reach[start] = seen;
    }
    for (i, row) in reach.iter().enumerate() {
        if !row[i] {
            continue;
        }
        // The strongly connected component of the first self-reaching item.
        let mut members: Vec<usize> = (0..n).filter(|&j| row[j] && reach[j][i]).collect();
        members.sort(); // deck order: the first member's line is reported
        let mut names: Vec<String> = members.iter().map(|&j| items[j].0.clone()).collect();
        names.sort();
        let quoted: Vec<String> = names.iter().map(|x| format!("'{x}'")).collect();
        return Some(Error::at(
            format!("parametric cycle involving {}", quoted.join(", ")),
            items[members[0]].2,
        ));
    }
    None
}

/// R6 fixed-point resolution of `(name, raw, line)` items (unique names,
/// deck order) against `scope`: repeated passes resolve every item whose
/// references are all resolved (the lookup table grows with each pass), so
/// declaration order is irrelevant. Returns the resolved values (item names
/// only) and, for the items that stayed unresolved, their `(item index,
/// last error)` pairs in deck order.
fn resolve_items(
    items: &[(String, String, u32)],
    scope: &HashMap<String, f64>,
) -> (HashMap<String, f64>, Vec<(usize, Error)>) {
    let mut table = scope.clone();
    let mut out: HashMap<String, f64> = HashMap::new();
    let mut done: HashSet<String> = HashSet::new();
    loop {
        let mut progressed = false;
        let mut stuck: Vec<(usize, Error)> = Vec::new();
        for (i, (name, raw, line)) in items.iter().enumerate() {
            if done.contains(name) {
                continue;
            }
            match param_value(raw, &table, *line) {
                Ok(v) => {
                    table.insert(name.clone(), v);
                    out.insert(name.clone(), v);
                    done.insert(name.clone());
                    progressed = true;
                }
                Err(e) => stuck.push((i, e)),
            }
        }
        if stuck.is_empty() || !progressed {
            return (out, stuck);
        }
    }
}

/// Splice every `.include` / `.inc` / `.lib` line into the deck text
/// (R4, docs "Includes"). Text-level pre-pass ahead of `logical_lines`, so
/// an include error precedes any parse/device/model/subcircuit error. The
/// include line stays in the combined deck as a one-line placeholder (a
/// comment line, so it does not interrupt a `+` continuation chain) and the
/// file content is inserted immediately after it; all error line numbers
/// refer to the combined (post-splice) deck.
fn splice_includes(input: &str, collector: &mut Collector) -> Result<String> {
    let mut out: Vec<String> = Vec::new();
    splice_into(input, None, &mut Vec::new(), &mut out, collector)?;
    Ok(out.join("\n"))
}

/// Recursive half of `splice_includes`: `base` is the resolved directory of
/// the including file (None at the top level), `stack` the resolved paths of
/// the active includes (cycle detection), `out` the combined deck lines so
/// far, `collector` the active error collector. Non-include lines pass through
/// verbatim. Fail-fast: the first problem aborts the whole splice. Collect:
/// every problem is recorded and the offending line becomes a `*` comment
/// placeholder so later line numbers stay deck-based.
fn splice_into(
    text: &str,
    base: Option<&Path>,
    stack: &mut Vec<String>,
    out: &mut Vec<String>,
    collector: &mut Collector,
) -> Result<()> {
    for raw in text.lines() {
        let t = raw.trim();
        let first = t
            .split_ascii_whitespace()
            .next()
            .map(str::to_ascii_lowercase);
        if !matches!(
            first.as_deref(),
            Some(".include") | Some(".inc") | Some(".lib")
        ) {
            out.push(raw.to_string());
            continue;
        }

        // The physical line of this include line in the combined deck.
        let line = (out.len() + 1) as u32;

        // Filename: a double-quoted string (no escape processing — an
        // unterminated quote yields no filename, like C's get_quoted_token
        // returning NULL, `inpcom.c:7773`) or one non-whitespace token;
        // tokens after it are ignored (docs "Includes — Grammar").
        let rest = t
            .split_once(char::is_whitespace)
            .map_or("", |(_, r)| r)
            .trim_start();
        let name = if let Some(q) = rest.strip_prefix('"') {
            q.find('"').map(|i| q[..i].to_string())
        } else {
            rest.split_ascii_whitespace().next().map(str::to_string)
        };
        let Some(name) = name else {
            // Missing filename: fail-fast aborts; collect records and keeps
            // a bare `*` placeholder so the line numbers stay deck-based.
            match collector.handle(Error::at("include filename missing", line)) {
                Some(e) => return Err(e),
                None => {
                    out.push("*".to_string());
                    continue;
                }
            }
        };

        // Resolution (docs "Path resolution"): absolute as-is; otherwise the
        // including file's directory first, then the cwd. A directory or an
        // unreadable/invalid-UTF-8 file counts as not found.
        let mut resolved: Option<PathBuf> = None;
        let p = Path::new(&name);
        if p.is_absolute() {
            if p.is_file() {
                resolved = Some(p.to_path_buf());
            }
        } else {
            if let Some(base) = base {
                let cand = base.join(p);
                if cand.is_file() {
                    resolved = Some(cand);
                }
            }
            if resolved.is_none() {
                let cand = PathBuf::from(&name);
                if cand.is_file() {
                    resolved = Some(cand);
                }
            }
        }
        let Some(resolved) = resolved else {
            // Not found: fail-fast aborts; collect records and keeps a
            // placeholder line, then continues with the rest of the deck.
            match collector.handle(Error::at(format!("include file not found '{name}'"), line)) {
                Some(e) => return Err(e),
                None => {
                    out.push(format!("* included: {name}"));
                    continue;
                }
            }
        };

        // Cycle: the resolved path is already on the active include stack
        // (rgspice detects the cycle; C recurses, docs "Includes —
        // divergences"). Compared on the joined resolved-path strings.
        let key = resolved.to_string_lossy().to_string();
        if stack.contains(&key) {
            // Circular: fail-fast aborts; collect records and keeps a
            // placeholder (no recursion into the cycle), then continues.
            match collector.handle(Error::at(format!("circular include: '{key}'"), line)) {
                Some(e) => return Err(e),
                None => {
                    out.push(format!("* included: {name}"));
                    continue;
                }
            }
        }

        // Keep model: the include line stays as a one-line placeholder and
        // the content follows immediately after it.
        out.push(format!("* included: {name}"));
        let content = match std::fs::read_to_string(&resolved) {
            Ok(c) => c,
            Err(_) => {
                // Read failure (is_file said yes, reading failed — e.g. an
                // invalid-UTF-8 file): fail-fast aborts; collect records the
                // same not-found error and continues (the placeholder above
                // is already in the combined deck).
                match collector.handle(Error::at(format!("include file not found '{name}'"), line))
                {
                    Some(e) => return Err(e),
                    None => continue,
                }
            }
        };
        stack.push(key);
        splice_into(&content, resolved.parent(), stack, out, collector)?;
        stack.pop();
    }
    Ok(())
}

/// Split the parameter tokens of a `.model` line on `(`/`)` (rest[0] is the
/// model name and stays intact); empty fragments are dropped. Values on
/// `.model` lines are plain reals or `.param` names — never expressions with
/// parens — so this cannot split a value.
fn split_model_tokens(rest: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(rest.len());
    for (i, token) in rest.iter().enumerate() {
        if i == 0 {
            out.push(token.clone());
            continue;
        }
        for frag in token.split(['(', ')']) {
            if !frag.is_empty() {
                out.push(frag.to_string());
            }
        }
    }
    out
}

/// Split the input into logical lines: join `+`-continuations, ignore
/// comments and blank lines (comments do not break a continuation chain),
/// and stop after `.end` (the rest of the input is ignored). `collector` is the
/// active error collector: fail-fast aborts on the first problem, collect
/// records it and skips the offending line.
fn logical_lines(input: &str, collector: &mut Collector) -> Result<Vec<Statement>> {
    let mut out: Vec<Statement> = Vec::new();
    let mut pending: Option<Statement> = None;

    fn flush(out: &mut Vec<Statement>, p: &mut Option<Statement>) {
        if let Some(mut stmt) = p.take() {
            // `.model` lines only: `(`/`)` separate tokens (the LTspice
            // form `.model NAME D(IS=1N)`; C-faithful — `INPgetTok`,
            // inpgtok.c:28-90, used by `INPdomodel` for model lines).
            // Applied here so `+`-continuation-joined lines are covered;
            // the model name token is never split (name validation kept).
            if stmt.first.eq_ignore_ascii_case(".model") && stmt.rest.len() > 1 {
                stmt.rest = split_model_tokens(&stmt.rest);
            }
            out.push(stmt);
        }
    }

    'outer: for (i, raw) in input.lines().enumerate() {
        let line = (i + 1) as u32;
        let t = raw.trim();

        if t.is_empty() {
            flush(&mut out, &mut pending);
            continue;
        }
        if t.starts_with('*') {
            if pending.is_none() {
                flush(&mut out, &mut pending);
            }
            continue;
        }
        if t.starts_with('+') {
            let Some(p) = pending.take() else {
                match collector.handle(Error::at("continuation '+' with no preceding line", line)) {
                    Some(e) => return Err(e),
                    None => continue,
                }
            };
            let rest: Vec<String> = t
                .strip_prefix('+')
                .unwrap_or(t)
                .split_ascii_whitespace()
                .map(str::to_string)
                .collect();
            pending = Some(Statement {
                first: p.first,
                rest: [p.rest, rest].concat(),
                line: p.line,
            });
            continue;
        }

        // A new logical line begins.
        let mut parts = t.split_ascii_whitespace();
        let first = parts.next().unwrap().to_string();
        let rest: Vec<String> = parts.map(str::to_string).collect();
        flush(&mut out, &mut pending);
        if first.eq_ignore_ascii_case(".end") {
            out.push(Statement { first, rest, line });
            break 'outer;
        }
        pending = Some(Statement { first, rest, line });
    }
    flush(&mut out, &mut pending);
    Ok(out)
}

/// Handle one dot-statement.
fn dot_statement(circuit: &mut Circuit, stmt: &Statement) -> Result<DotKind> {
    let kw = stmt.first.to_ascii_lowercase();
    match kw.as_str() {
        ".title" => {
            if stmt.rest.is_empty() {
                return Err(Error::at("'.title' requires a text argument", stmt.line));
            }
            if circuit.title.is_some() {
                return Err(Error::at(".title given more than once", stmt.line));
            }
            circuit.title = Some(stmt.rest.join(" "));
            Ok(DotKind::Other)
        }
        ".op" => {
            if !stmt.rest.is_empty() {
                return Err(Error::at(
                    "unsupported arguments to '.op' (not yet implemented in stage S1)",
                    stmt.line,
                ));
            }
            if circuit.has_op {
                return Err(Error::at(".op given more than once", stmt.line));
            }
            circuit.has_op = true;
            circuit.op_line = Some(stmt.line);
            Ok(DotKind::Other)
        }
        ".options" => Ok(DotKind::Options), // deferred: needs the `.param` table (T1a)
        ".param" => Ok(DotKind::Param),     // deferred: built after pass 1 (T1a)
        ".model" => {
            let Some(name) = stmt.rest.first() else {
                return Err(Error::at("not a valid model line: '.model'", stmt.line));
            };
            Ok(DotKind::Model { name: name.clone() })
        }
        ".end" => Ok(DotKind::Other), // logical_lines stops parsing after `.end`
        _ => Err(Error::at(
            format!("unsupported statement '{kw}' (not yet implemented)"),
            stmt.line,
        )),
    }
}

/// Collect the `.subckt` … `.ends` blocks (T1b, structural pass): the
/// top deck (`.subckt` blocks removed, body `.param` lines stripped into
/// formals) and the definitions. Depth-matched like C `find_ends`
/// (`subckt.c:402`). `collector` is the active error collector: in collect mode
/// a malformed or duplicated `.subckt` line pushes a discarded draft that
/// consumes the block until its `.ends` (or EOF) without registering it,
/// and every non-discarded open draft at EOF is reported.
fn collect_subckts(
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

/// A model name matches `[A-Za-z0-9_.]+`; from T1b, an expanded body model
/// also carries the instance-chain prefix separated by `:`
/// (`modtranslate`, `subckt.c:1786`).
fn is_valid_model_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == ':')
}

/// Re-join a line the way the error message quotes it.
fn rejoin(name: &str, rest: &[String]) -> String {
    [vec![name.to_string()], rest.to_vec()].concat().join(" ")
}

/// True if `token` starts with the ASCII prefix `prefix`, case-insensitively.
/// Char-boundary safe: unlike `&token[..prefix.len()]`, tokens whose prefix
/// region ends inside a multi-byte character (e. g. `1µ`, R12) do not panic.
fn starts_with_prefix_ignore_ascii_case(token: &str, prefix: &str) -> bool {
    let mut token = token.chars().map(|c| c.to_ascii_lowercase());
    prefix
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .all(|c| token.next() == Some(c))
}

/// True for the `m=<m>` multiplier token (any case).
fn is_multiplier(token: &str) -> bool {
    starts_with_prefix_ignore_ascii_case(token, "m=")
}

/// The device prefix (case-insensitive) and the name remainder. From T1b
/// the name part may contain `.` (flattened instance chains, e.g.
/// `R.x1.R1`).
fn classify(name: &str) -> Option<(DevicePrefix, String)> {
    let mut chars = name.chars();
    let first = chars.next()?;
    let tail: String = chars.collect();
    if !tail
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
    {
        return None;
    }
    let prefix = match first.to_ascii_lowercase() {
        'r' => DevicePrefix::Lin(ElementKind::R),
        'c' => DevicePrefix::Lin(ElementKind::C),
        'l' => DevicePrefix::Lin(ElementKind::L),
        'v' => DevicePrefix::Lin(ElementKind::V),
        'i' => DevicePrefix::Lin(ElementKind::I),
        'd' => DevicePrefix::Diode,
        'q' => DevicePrefix::Bjt,
        'j' => DevicePrefix::Jfet,
        's' => DevicePrefix::Switch,
        'h' => DevicePrefix::Cvcs,
        'e' => DevicePrefix::Vvcs,
        'g' => DevicePrefix::Vccs,
        'f' => DevicePrefix::Cccs,
        'k' => DevicePrefix::Mutual,
        _ => return None,
    };
    Some((prefix, tail))
}

/// True for a subcircuit-instance token (T1b): an `x`/`X` prefix with a
/// non-empty name remainder. Invalid `x`-tokens (a bare `x`, a dotted
/// name) are not instance lines; they fall through as device lines.
fn is_inst_token(token: &str) -> bool {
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
fn inst_rename(token: &str, chain: &str) -> String {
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
fn rename_node(token: &str, chain: &str, port_map: &[(String, String)]) -> String {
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

/// Validate a node token; the exact lowercase alias `gnd` maps to `0`.
///
/// Node names are `[A-Za-z0-9_.]` (case-sensitive); a name that is also a
/// valid device name is allowed — ngspice keeps the namespaces separate.
fn node(token: &str, line: u32) -> Result<NodeRef> {
    if token == "0" || token == "gnd" {
        return Ok(NodeRef::Ground);
    }
    let ok = token
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    if !ok {
        return Err(Error::at(format!("invalid node name '{token}'"), line));
    }
    Ok(NodeRef::Named(token.to_string()))
}

/// Handle one device line.
fn device(
    circuit: &mut Circuit,
    seen: &mut HashSet<String>,
    models: &[Model],
    param_ctx: &ParamContext,
    stmt: &Statement,
) -> Result<()> {
    let name = &stmt.first;
    let Some((prefix, tail)) = classify(name) else {
        return Err(Error::at(
            format!("unrecognized device '{name}'"),
            stmt.line,
        ));
    };
    if tail.is_empty() {
        return Err(Error::at(
            format!("unrecognized device '{name}'"),
            stmt.line,
        ));
    }
    if !seen.insert(name.clone()) {
        return Err(Error::at(
            format!("duplicate device name '{name}'"),
            stmt.line,
        ));
    }
    match prefix {
        DevicePrefix::Lin(kind) => device_lin(circuit, kind, name, param_ctx, stmt),
        DevicePrefix::Diode => device_diode(circuit, name, models, param_ctx, stmt),
        DevicePrefix::Bjt => device_bjt(circuit, name, models, param_ctx, stmt),
        DevicePrefix::Jfet => device_jfet(circuit, name, models, param_ctx, stmt),
        DevicePrefix::Switch => device_switch(circuit, name, models, param_ctx, stmt),
        DevicePrefix::Cvcs => device_cvcs(circuit, name, param_ctx, stmt),
        DevicePrefix::Vvcs => device_vvcs(circuit, name, param_ctx, stmt),
        DevicePrefix::Vccs => device_vccs(circuit, name, param_ctx, stmt),
        DevicePrefix::Cccs => device_cccs(circuit, name, param_ctx, stmt),
        DevicePrefix::Mutual => device_mutual(circuit, name, param_ctx, stmt),
    }
}

/// Handle one `K` mutual inductance line (R11/R16): the LTspice
/// variable-length form `K<name> <ind1> <ind2> [<ind3> …] <k>` — the last
/// token is the coupling coefficient at a value position (T1a substitution
/// applies), all tokens before it are coupled inductor **names** (2 or
/// more). The reference check is the `resolve_mutual` post-pass (forward
/// references are valid, like the `H`/`F` control refs). The −1..1 range is
/// a user decision diverging from C's warn-only check; the `k` parse runs
/// before the inductor-count check, so `K1 L1 L2` reports
/// `invalid value 'L2'` (docs "R16" in `netlist-subset.md`).
fn device_mutual(
    circuit: &mut Circuit,
    name: &str,
    param_ctx: &ParamContext,
    stmt: &Statement,
) -> Result<()> {
    let invalid_line = || {
        Error::at(
            format!("not a valid device line: '{}'", rejoin(name, &stmt.rest)),
            stmt.line,
        )
    };
    if stmt.rest.len() < 2 {
        return Err(invalid_line());
    }
    let n = stmt.rest.len() - 1;
    let k = param_ctx.value(&stmt.rest[n], stmt.line)?;
    if !(-1.0..=1.0).contains(&k) {
        return Err(Error::at(
            format!(
                "{name}: coupling coefficient '{}' out of range (-1..1)",
                stmt.rest[n]
            ),
            stmt.line,
        ));
    }
    if n < 2 {
        // Fewer than two inductor names before a valid `k` (e.g. `K1 L1 0.99`).
        return Err(invalid_line());
    }
    // Duplicate check (decision 2026-12-06), after the range check so
    // `K1 L1 L1 1.5` still reports the range error first.
    for (i, ind) in stmt.rest[..n].iter().enumerate() {
        if stmt.rest[..i].contains(ind) {
            return Err(Error::at(
                format!("{name}: duplicate inductor reference '{ind}'"),
                stmt.line,
            ));
        }
    }
    circuit.devices.push(Device::Mutual(Mutual {
        name: name.to_string(),
        inds: stmt.rest[..n].to_vec(),
        k,
    }));
    Ok(())
}

/// Handle one linear (S1) device line.
fn device_lin(
    circuit: &mut Circuit,
    kind: ElementKind,
    name: &str,
    param_ctx: &ParamContext,
    stmt: &Statement,
) -> Result<()> {
    if stmt.rest.iter().any(|t| is_multiplier(t)) {
        return Err(Error::at(
            "multiplier 'm=' is not yet implemented",
            stmt.line,
        ));
    }
    if stmt.rest.len() < 2 {
        return Err(Error::at(
            format!("not a valid device line: '{}'", rejoin(name, &stmt.rest)),
            stmt.line,
        ));
    }
    let node_a = node(&stmt.rest[0], stmt.line)?;
    let node_b = node(&stmt.rest[1], stmt.line)?;

    match kind {
        ElementKind::R | ElementKind::C => {
            if let Some(param) = stmt.rest.iter().find(|t| t.contains('=')) {
                return Err(Error::at(
                    format!("unsupported parameter '{param}' (not yet implemented in stage S1)"),
                    stmt.line,
                ));
            }
            if stmt.rest.len() != 3 {
                return Err(Error::at(
                    format!("not a valid device line: '{}'", rejoin(name, &stmt.rest)),
                    stmt.line,
                ));
            }
            let v = param_ctx.value(&stmt.rest[2], stmt.line)?;
            if v.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) || !v.is_finite() {
                return Err(Error::at(
                    format!("{name}: {} value must be > 0", kind.noun()),
                    stmt.line,
                ));
            }
            circuit.devices.push(Device::Lin(Element {
                name: name.to_string(),
                kind,
                node_a,
                node_b,
                value: v,
                ac: None,
                rser: None,
            }));
            Ok(())
        }
        ElementKind::L => device_inductor(circuit, name, param_ctx, stmt, node_a, node_b),
        ElementKind::V | ElementKind::I => {
            let p = &stmt.rest[2..];
            if p.is_empty() {
                return Err(Error::at(
                    format!("not a valid device line: '{}'", rejoin(name, &stmt.rest)),
                    stmt.line,
                ));
            }
            let spec = spec_source(p, param_ctx, stmt.line)?;
            circuit.devices.push(Device::Lin(Element {
                name: name.to_string(),
                kind,
                node_a,
                node_b,
                value: spec.value,
                ac: spec.ac,
                rser: None,
            }));
            Ok(())
        }
    }
}

/// Handle an inductor line `L a b <L> [Rser=<R>]` (R15). `Rser` is the
/// optional 4th trailing token (key case-insensitive, exactly one `=`-token);
/// its value is at a value position (`.param` substitution applies) and must
/// be finite and >= 0. `Rser=0` is a no-op. Any other `=`-parameter keeps the
/// S1 error; two `=`-tokens or an `=`-token anywhere other than the 4th slot
/// is a malformed device line.
fn device_inductor(
    circuit: &mut Circuit,
    name: &str,
    param_ctx: &ParamContext,
    stmt: &Statement,
    node_a: NodeRef,
    node_b: NodeRef,
) -> Result<()> {
    let malformed = || {
        Error::at(
            format!("not a valid device line: '{}'", rejoin(name, &stmt.rest)),
            stmt.line,
        )
    };
    let eq_positions: Vec<usize> = stmt
        .rest
        .iter()
        .enumerate()
        .filter(|(_, t)| t.contains('='))
        .map(|(i, _)| i)
        .collect();
    let mut rser = None;
    if eq_positions.is_empty() {
        if stmt.rest.len() != 3 {
            return Err(malformed());
        }
    } else {
        if eq_positions.len() != 1 || eq_positions[0] != 3 || stmt.rest.len() != 4 {
            return Err(malformed());
        }
        let token = &stmt.rest[3];
        let Some((key, val)) = token.split_once('=') else {
            return Err(malformed());
        };
        if !key.eq_ignore_ascii_case("rser") {
            return Err(Error::at(
                format!("unsupported parameter '{token}' (not yet implemented in stage S1)"),
                stmt.line,
            ));
        }
        let r = param_ctx.value(val, stmt.line)?;
        if !r.is_finite() || r < 0.0 {
            return Err(Error::at(
                format!("{name}: Rser value must be >= 0"),
                stmt.line,
            ));
        }
        rser = Some(r);
    }
    let v = param_ctx.value(&stmt.rest[2], stmt.line)?;
    if v.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) || !v.is_finite() {
        return Err(Error::at(
            format!("{name}: {} value must be > 0", ElementKind::L.noun()),
            stmt.line,
        ));
    }
    circuit.devices.push(Device::Lin(Element {
        name: name.to_string(),
        kind: ElementKind::L,
        node_a,
        node_b,
        value: v,
        ac: None,
        rser,
    }));
    Ok(())
}

/// A parsed source value with its optional AC magnitude.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SourceSpec {
    value: f64,
    ac: Option<f64>,
}

/// Parse a source value spec: `<v>` | `DC <v>` | `DC <v> AC <v>` |
/// `<v> AC <v>` | `AC <v>` (dc value 0), plus the functional-source form
/// `[DC <v>] FUNC(<args>) [AC <v>]` (evaluated at t = 0 — docs
/// "Functional sources (t=0 evaluation)"). `param_ctx` enables the `.param`
/// bare-name substitution of the value tokens (T1a, plus the T1b formal
/// context).
fn spec_source(p: &[String], param_ctx: &ParamContext, line: u32) -> Result<SourceSpec> {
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

/// Evaluate a transient source function at **t = 0** (C `vsrcload.c:91-377`
/// with `time = 0` from lines 85-86), using the t = 0 divergence defaults
/// recorded in docs "Functional sources (t=0 evaluation)". `token` is the
/// regrouped token `NAME(arg arg ...)`; argument tokens follow the normal
/// value rules (`.param`/`{param}` substitution).
fn eval_source_function(token: &str, param_ctx: &ParamContext, line: u32) -> Result<f64> {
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
        // Unreachable: the `known` guard above excludes any other name.
        _ => Err(Error::at(format!("unknown source function '{name}'"), line)),
    }
}

/// Split a parameter token into (bare name, inline value part). A leading
/// `=` (index 0) makes the whole token the name (it is then rule 4/5).
fn split_token(token: &str) -> (&str, Option<&str>) {
    match token.find('=') {
        Some(0) => (token, None),
        Some(i) => (&token[..i], Some(&token[i + 1..])),
        None => (token, None),
    }
}

/// A cursor over the parameter tokens of one line.
struct Tokens<'a> {
    tokens: &'a [String],
    i: usize,
    line: u32,
    line_str: String,
    kind: LineKind,
    /// The value-lookup context (`.param` substitution, T1a; the T1b
    /// formal context).
    param_ctx: &'a ParamContext<'a>,
}

impl<'a> Tokens<'a> {
    fn new(
        tokens: &'a [String],
        line: u32,
        line_str: &str,
        kind: LineKind,
        param_ctx: &'a ParamContext<'a>,
    ) -> Self {
        Self {
            tokens,
            i: 0,
            line,
            line_str: line_str.to_string(),
            kind,
            param_ctx,
        }
    }

    /// The next token without consuming it.
    fn peek(&self) -> Option<&'a str> {
        self.tokens.get(self.i).map(|token| token.as_str())
    }

    /// Consume the current token (after `peek` matched it).
    fn advance(&mut self) {
        if self.i < self.tokens.len() {
            self.i += 1;
        }
    }

    /// The value of a real parameter: the inline `=value` part, or the
    /// next token, with `.param` bare-name substitution (T1a). A missing
    /// next token is a malformed line.
    fn real(&mut self, inline: Option<&str>) -> Result<f64> {
        if let Some(v) = inline {
            return self.param_ctx.value(v, self.line);
        }
        if self.i >= self.tokens.len() {
            return Err(missing_value_err(self.kind, &self.line_str, self.line));
        }
        let t = self.tokens[self.i].as_str();
        self.i += 1;
        self.param_ctx.value(t, self.line)
    }

    /// The value of an integer parameter: parsed as a real (units allowed)
    /// and rounded to the nearest integer (`floor(x + 0.5)`); no
    /// integrality check (C `inpgval.c:29-31`).
    fn int(&mut self, inline: Option<&str>) -> Result<i32> {
        let v = self.real(inline)?;
        Ok((v + 0.5).floor() as i32)
    }
}

/// A flag with an attached value: the value is parsed as a real (units
/// allowed, `.param` substitution, T1a) and discarded; the flag is set.
fn flag_value(inline: Option<&str>, param_ctx: &ParamContext, line: u32) -> Result<()> {
    if let Some(v) = inline {
        param_ctx.value(v, line)?;
    }
    Ok(())
}

/// The level from a parsed value: `(int)(v + 0.5)` (truncation), with
/// out-of-range values (`< 0` or `> 99`) mapped to 1 silently.
fn level_from_value(v: f64) -> i32 {
    let lv = (v + 0.5) as i32;
    if !(0..=99).contains(&lv) {
        1
    } else {
        lv
    }
}

/// The missing-value error for the kind of line being parsed.
fn missing_value_err(kind: LineKind, line_str: &str, line: u32) -> Error {
    let msg = match kind {
        LineKind::Model => format!("not a valid model line: '{line_str}'"),
        LineKind::Device => format!("not a valid device line: '{line_str}'"),
    };
    Error::at(msg, line)
}

/// Model-line rules 4 and 5 (the full token as written is quoted).
fn model_rule45(token: &str, bare: &str, rule4: &[&str], line: u32) -> Error {
    if rule4.contains(&bare) {
        Error::at(
            format!("parameter '{token}' not supported in stage S2"),
            line,
        )
    } else {
        Error::at(format!("unrecognized parameter '{token}'"), line)
    }
}

/// Instance-line rules 2 and 3: rule 2 quotes the full token as written,
/// rule 3 the bare name.
fn inst_rule45(token: &str, bare: &str, rule4: &[&str], line: u32) -> Error {
    if rule4.contains(&bare) {
        Error::at(
            format!("parameter '{token}' not supported in stage S2"),
            line,
        )
    } else {
        Error::at(format!("unknown instance parameter '{bare}'"), line)
    }
}

/// Store the value only for the first occurrence (later ones are ignored
/// after their value was parsed and consumed).
fn set_first(target: &mut Option<f64>, value: f64) {
    if target.is_none() {
        *target = Some(value);
    }
}

/// Store the state only for the first occurrence.
fn set_first_bool(target: &mut Option<bool>, value: bool) {
    if target.is_none() {
        *target = Some(value);
    }
}

/// Parse one `.model` line: the type token dispatches, the parameter loop
/// resolves against the S2 defaults (parameter classification, docs
/// "S2 — model statements").
fn parse_model(
    name: &str,
    rest: &[String],
    line: u32,
    opts: &Options,
    param_ctx: &ParamContext,
    warnings: &mut Vec<String>,
) -> Result<ModelDef> {
    let Some(typ_tok) = rest.first() else {
        return Err(Error::at(format!("not a valid model line: '{name}'"), line));
    };
    // The type token matches case-insensitively (R7, divergence from the C
    // `strcmp`); sub-parsers and error messages get the token as written.
    match typ_tok.to_ascii_lowercase().as_str() {
        "d" => parse_model_diode(name, typ_tok.as_str(), &rest[1..], line, param_ctx),
        "npn" | "pnp" => parse_model_bjt(
            typ_tok.as_str(),
            name,
            &rest[1..],
            line,
            opts,
            param_ctx,
            warnings,
        ),
        "njf" | "pjf" => {
            parse_model_jfet(typ_tok.as_str(), name, &rest[1..], line, opts, param_ctx)
        }
        "sw" => parse_model_switch(name, typ_tok.as_str(), &rest[1..], line, param_ctx),
        _ => Err(Error::at(format!("unknown model type '{typ_tok}'"), line)),
    }
}

/// Parse one diode model line (type `d`).
fn parse_model_diode(
    name: &str,
    type_tok: &str,
    params: &[String],
    line: u32,
    param_ctx: &ParamContext,
) -> Result<ModelDef> {
    let line_str = rejoin(&format!("{name} {type_tok}"), params);
    let mut d = DiodeModel::s2_defaults();
    let mut level: Option<i32> = None;
    let mut tokens = Tokens::new(params, line, &line_str, LineKind::Model, param_ctx);
    while let Some(token) = tokens.peek() {
        let (bare, inline) = split_token(token);
        tokens.advance();
        // Parameter names match case-insensitively (R7); rule 4/5 errors
        // still quote the token as written (`model_rule45` takes `token`).
        let bare_lc = bare.to_ascii_lowercase();
        match bare_lc.as_str() {
            "d" => flag_value(inline, param_ctx, line)?,
            "is" | "js" => d.is = tokens.real(inline)?,
            "n" => d.n = tokens.real(inline)?,
            "mj" | "m" => d.mj = tokens.real(inline)?,
            "vj" | "pb" => d.vj = tokens.real(inline)?,
            "cjo" | "cj0" | "cj" => d.cjo = tokens.real(inline)?,
            "rs" => d.rs = tokens.real(inline)?,
            "tt" => d.tt = tokens.real(inline)?,
            "eg" => d.eg = tokens.real(inline)?,
            "xti" => d.xti = tokens.real(inline)?,
            "tnom" | "tref" => d.tnom = tokens.real(inline)? + C_TO_K,
            "nbv" | "nz" => d.nbv = Some(tokens.real(inline)?),
            "bv" | "vb" | "vrb" | "var" => d.bv = Some(tokens.real(inline)?),
            "ibv" | "ib" => d.ibv = tokens.real(inline)?,
            "ikf" | "ik" => d.ikf = Some(tokens.real(inline)?),
            "ikr" => d.ikr = Some(tokens.real(inline)?),
            "area" => d.area = tokens.real(inline)?,
            "pj" => d.pj = tokens.real(inline)?,
            "fc" => d.fc = tokens.real(inline)?,
            "level" => {
                let v = tokens.real(inline)?;
                if level.is_none() {
                    level = Some(level_from_value(v));
                }
            }
            "ic" => set_first(&mut d.def_ic, tokens.real(inline)?),
            "off" => {
                flag_value(inline, param_ctx, line)?;
                d.def_off = true;
            }
            _ => return Err(model_rule45(token, &bare_lc, DIODE_MODEL_RULE4, line)),
        }
    }
    // C warns on stderr and disables the knee correction; rgspice: hard
    // error (docs "S2 — errors"). Strict `<`: `1e-28` itself is accepted.
    if let Some(v) = d.ikf {
        if v < 1e-28 {
            return Err(Error::at(format!("ikf too small in model '{name}'"), line));
        }
    }
    if let Some(v) = d.ikr {
        if v < 1e-28 {
            return Err(Error::at(format!("ikr too small in model '{name}'"), line));
        }
    }
    match level {
        Some(lv) if lv != 1 => Err(Error::at(
            format!("diode model level {lv} not supported in stage S2"),
            line,
        )),
        _ => Ok(ModelDef::Diode(d)),
    }
}

/// Parse one BJT model line (type `npn`/`pnp`).
fn parse_model_bjt(
    type_tok: &str,
    name: &str,
    params: &[String],
    line: u32,
    opts: &Options,
    param_ctx: &ParamContext,
    warnings: &mut Vec<String>,
) -> Result<ModelDef> {
    let line_str = rejoin(&format!("{name} {type_tok}"), params);
    let mut type_ = if type_tok.eq_ignore_ascii_case("pnp") {
        -1
    } else {
        1
    };
    let mut m = BjtModel::s2_defaults(type_, opts.tnom);
    let mut level: Option<i32> = None;
    let mut subs_raw: Option<i32> = None;
    let mut tokens = Tokens::new(params, line, &line_str, LineKind::Model, param_ctx);
    while let Some(token) = tokens.peek() {
        let (bare, inline) = split_token(token);
        tokens.advance();
        // Parameter names match case-insensitively (R7); errors quote `token`.
        let bare_lc = bare.to_ascii_lowercase();
        match bare_lc.as_str() {
            "npn" => {
                flag_value(inline, param_ctx, line)?;
                type_ = 1;
            }
            "pnp" => {
                flag_value(inline, param_ctx, line)?;
                type_ = -1;
            }
            "subs" => subs_raw = Some(tokens.int(inline)?),
            "tnom" | "tref" => m.tnom = tokens.real(inline)? + C_TO_K,
            "is" => m.is = tokens.real(inline)?,
            "ibe" => m.ibe = Some(tokens.real(inline)?),
            "ibc" => m.ibc = Some(tokens.real(inline)?),
            "bf" => m.bf = tokens.real(inline)?,
            "nf" => m.nf = tokens.real(inline)?,
            "vaf" | "va" => m.vaf = Some(tokens.real(inline)?),
            "ikf" | "ik" => m.ikf = Some(tokens.real(inline)?),
            "ise" | "c2" => m.ise = Some(tokens.real(inline)?),
            "ne" => m.ne = tokens.real(inline)?,
            "br" => m.br = tokens.real(inline)?,
            "nr" => m.nr = tokens.real(inline)?,
            "var" | "vb" => m.var = Some(tokens.real(inline)?),
            "ikr" => m.ikr = Some(tokens.real(inline)?),
            "isc" | "c4" => m.isc = Some(tokens.real(inline)?),
            "nc" => m.nc = tokens.real(inline)?,
            "rb" => m.rb = tokens.real(inline)?,
            "re" => m.re = tokens.real(inline)?,
            "rc" => m.rc = tokens.real(inline)?,
            "cje" => m.cje = tokens.real(inline)?,
            "vje" | "pe" => m.vje = tokens.real(inline)?,
            "mje" | "me" => m.mje = tokens.real(inline)?,
            "tf" => m.tf = tokens.real(inline)?,
            "tr" => m.tr = tokens.real(inline)?,
            "cjc" => m.cjc = tokens.real(inline)?,
            "vjc" | "pc" => m.vjc = tokens.real(inline)?,
            "mjc" | "mc" => m.mjc = tokens.real(inline)?,
            "xcjc" => m.xcjc = tokens.real(inline)?,
            "cjs" | "csub" | "ccs" => m.cjs = tokens.real(inline)?,
            "vjs" | "ps" => m.vjs = tokens.real(inline)?,
            "mjs" | "ms" => m.mjs = tokens.real(inline)?,
            "xtb" => m.xtb = tokens.real(inline)?,
            "eg" => m.eg = tokens.real(inline)?,
            "xti" => m.xti = tokens.real(inline)?,
            "fc" => m.fc = tokens.real(inline)?,
            "iss" => m.iss = Some(tokens.real(inline)?),
            "ns" => m.ns = tokens.real(inline)?,
            "nkf" | "nk" => {
                let v = tokens.real(inline)?;
                m.nkf = Some(if v > 1.0 { 1.0 } else { v });
            }
            "tlev" | "tlevc" => {
                let v = tokens.int(inline)?;
                if v != 0 {
                    return Err(Error::at(
                        format!("parameter '{token}' must be 0 in stage S2"),
                        line,
                    ));
                }
            }
            "level" => {
                let v = tokens.real(inline)?;
                if level.is_none() {
                    level = Some(level_from_value(v));
                }
            }
            "m" => {
                tokens.real(inline)?;
            }
            "area" => set_first(&mut m.def_area, tokens.real(inline)?),
            "areab" => set_first(&mut m.def_areab, tokens.real(inline)?),
            "areac" => set_first(&mut m.def_areac, tokens.real(inline)?),
            "off" => {
                flag_value(inline, param_ctx, line)?;
                m.def_off = true;
            }
            "ic" => set_first(&mut m.def_ic, tokens.real(inline)?),
            "icvbe" => set_first(&mut m.def_icvbe, tokens.real(inline)?),
            "icvce" => set_first(&mut m.def_icvce, tokens.real(inline)?),
            _ => return Err(model_rule45(token, &bare_lc, BJT_MODEL_RULE4, line)),
        }
    }

    // Post-loop: final type (last flag wins), subs (the final device type
    // decides the fallback), level dispatch, then the `is <= 0` warning.
    m.type_ = type_;
    m.subs = match subs_raw {
        Some(1) => 1,
        Some(-1) => -1,
        _ => type_,
    };
    match level {
        None | Some(0) | Some(1) | Some(2) => {}
        Some(lv) if lv == 4 || lv == 9 => {
            return Err(Error::at(
                format!("model level {lv} (VBIC) not supported in stage S2"),
                line,
            ));
        }
        Some(lv) => {
            return Err(Error::at(
                format!("model level {lv} not supported in stage S2"),
                line,
            ));
        }
    }
    if m.is <= 0.0 {
        warnings.push("non-positive saturation current, using default 1e-16".to_string());
        m.is = 1e-16;
    }
    Ok(ModelDef::Bjt(m))
}

/// Parse one JFET model line (type `njf`/`pjf`, R8).
fn parse_model_jfet(
    type_tok: &str,
    name: &str,
    params: &[String],
    line: u32,
    opts: &Options,
    param_ctx: &ParamContext,
) -> Result<ModelDef> {
    let line_str = rejoin(&format!("{name} {type_tok}"), params);
    let mut type_ = if type_tok.eq_ignore_ascii_case("pjf") {
        -1
    } else {
        1
    };
    let mut m = JfetModel::s2_defaults(type_, opts.tnom);
    let mut level: Option<i32> = None;
    let mut tokens = Tokens::new(params, line, &line_str, LineKind::Model, param_ctx);
    while let Some(token) = tokens.peek() {
        let (bare, inline) = split_token(token);
        tokens.advance();
        // Parameter names match case-insensitively (R7); errors quote `token`.
        let bare_lc = bare.to_ascii_lowercase();
        match bare_lc.as_str() {
            "njf" => {
                flag_value(inline, param_ctx, line)?;
                type_ = 1;
            }
            "pjf" => {
                flag_value(inline, param_ctx, line)?;
                type_ = -1;
            }
            "vto" | "vt0" => m.vt0 = tokens.real(inline)?,
            "beta" => m.beta = tokens.real(inline)?,
            "lambda" => m.lambda = tokens.real(inline)?,
            "rd" => m.rd = tokens.real(inline)?,
            "rs" => m.rs = tokens.real(inline)?,
            "pb" => m.pb = tokens.real(inline)?,
            "is" => m.is = tokens.real(inline)?,
            "n" => m.n = tokens.real(inline)?,
            "fc" => m.fc = tokens.real(inline)?,
            "b" => m.b = tokens.real(inline)?,
            "tnom" | "tref" => m.tnom = tokens.real(inline)? + C_TO_K,
            "tcv" => m.tcv = tokens.real(inline)?,
            "vtotc" => m.vtotc = Some(tokens.real(inline)?),
            "bex" => m.bex = tokens.real(inline)?,
            "betatce" => m.betatce = Some(tokens.real(inline)?),
            "xti" => m.xti = Some(tokens.real(inline)?),
            "eg" => m.eg = tokens.real(inline)?,
            "kf" => m.kf = tokens.real(inline)?,
            "af" => m.af = tokens.real(inline)?,
            "nlev" => m.nlev = tokens.int(inline)? as f64,
            "gdsnoi" => m.gdsnoi = tokens.real(inline)?,
            "cgs" => m.cgs = tokens.real(inline)?,
            "cgd" => m.cgd = tokens.real(inline)?,
            "level" => {
                let v = tokens.real(inline)?;
                if level.is_none() {
                    level = Some(level_from_value(v));
                }
            }
            // Rule 2 (accepted, discarded — C discards `m` on model lines).
            "m" => {
                tokens.real(inline)?;
            }
            // Rule 3: instance defaults (first occurrence wins).
            "area" => set_first(&mut m.def_area, tokens.real(inline)?),
            "off" => {
                flag_value(inline, param_ctx, line)?;
                m.def_off = true;
            }
            "ic" => set_first(&mut m.def_ic, tokens.real(inline)?),
            "ic-vds" => set_first(&mut m.def_ic_vds, tokens.real(inline)?),
            "ic-vgs" => set_first(&mut m.def_ic_vgs, tokens.real(inline)?),
            "temp" => set_first(&mut m.def_temp, tokens.real(inline)?),
            "dtemp" => set_first(&mut m.def_dtemp, tokens.real(inline)?),
            _ => return Err(model_rule45(token, &bare_lc, JFET_MODEL_RULE4, line)),
        }
    }
    // Post-loop: final type (last flag wins), then the level dispatch (R8:
    // only absent/0/1 select the JFET module; one message for everything
    // else — recorded divergence from C's separate JFET2/other errors).
    m.type_ = type_;
    match level {
        None | Some(0) | Some(1) => {}
        Some(lv) => {
            return Err(Error::at(
                format!("jfet model level {lv} not supported"),
                line,
            ));
        }
    }
    Ok(ModelDef::Jfet(m))
}

/// Parse one switch model line (type `sw`).
fn parse_model_switch(
    name: &str,
    type_tok: &str,
    params: &[String],
    line: u32,
    param_ctx: &ParamContext,
) -> Result<ModelDef> {
    let line_str = rejoin(&format!("{name} {type_tok}"), params);
    let mut m = SwitchModel::s2_defaults();
    let mut tokens = Tokens::new(params, line, &line_str, LineKind::Model, param_ctx);
    while let Some(token) = tokens.peek() {
        let (bare, inline) = split_token(token);
        tokens.advance();
        // Parameter names match case-insensitively (R7); errors quote `token`.
        let bare_lc = bare.to_ascii_lowercase();
        match bare_lc.as_str() {
            "sw" => flag_value(inline, param_ctx, line)?,
            "vt" => m.vt = tokens.real(inline)?,
            "vh" => m.vh = tokens.real(inline)?,
            "ron" => m.ron = Some(tokens.real(inline)?),
            "roff" => m.roff = Some(tokens.real(inline)?),
            "level" | "m" => {
                tokens.real(inline)?;
            }
            "on" => {
                flag_value(inline, param_ctx, line)?;
                set_first_bool(&mut m.def_state, true);
            }
            "off" => {
                flag_value(inline, param_ctx, line)?;
                set_first_bool(&mut m.def_state, false);
            }
            _ => return Err(model_rule45(token, &bare_lc, SWITCH_MODEL_RULE4, line)),
        }
    }
    Ok(ModelDef::Switch(m))
}

/// Handle one diode line: `Dn n1 n2 <model> [params…]`.
fn device_diode(
    circuit: &mut Circuit,
    name: &str,
    models: &[Model],
    param_ctx: &ParamContext,
    stmt: &Statement,
) -> Result<()> {
    let line_str = rejoin(name, &stmt.rest);
    if stmt.rest.len() < 3 {
        return Err(Error::at(
            format!("not a valid device line: '{line_str}'"),
            stmt.line,
        ));
    }
    let node_pos = node(&stmt.rest[0], stmt.line)?;
    let node_neg = node(&stmt.rest[1], stmt.line)?;
    let model_tok = &stmt.rest[2];
    let dm = match models.iter().find(|m| m.name == *model_tok) {
        Some(Model {
            def: ModelDef::Diode(d),
            ..
        }) => d,
        Some(_) => return Err(Error::at(format!("unknown model '{model_tok}'"), stmt.line)),
        None => {
            // Undeclared: C reads it as the (3rd) thermal node.
            return Err(Error::at(
                "diode thermal (3rd) node not supported in stage S2",
                stmt.line,
            ));
        }
    };

    let params = &stmt.rest[3..];
    let mut tokens = Tokens::new(params, stmt.line, &line_str, LineKind::Device, param_ctx);
    let mut area: Option<f64> = None;
    let mut mv: Option<f64> = None;
    let mut ic: Option<f64> = None;
    let mut off = false;
    let mut leading: Option<f64> = None;

    // Leading value (first token only): the instance area; it overrides an
    // explicit `area=` (which is still parsed and validated).
    if let Some(t) = tokens.peek() {
        if let Ok(v) = param_ctx.value(t, stmt.line) {
            leading = Some(v);
            tokens.advance();
        }
    }
    while let Some(token) = tokens.peek() {
        let (bare, inline) = split_token(token);
        tokens.advance();
        match bare {
            "area" => area = Some(tokens.real(inline)?),
            "m" => mv = Some(tokens.real(inline)?),
            "ic" => ic = Some(tokens.real(inline)?),
            "off" => {
                flag_value(inline, param_ctx, stmt.line)?;
                off = true;
            }
            _ => return Err(inst_rule45(token, bare, DIODE_INST_RULE4, stmt.line)),
        }
    }

    let mut m_val = mv.unwrap_or(1.0);
    if m_val <= 0.0 {
        circuit
            .warnings
            .push("m must be positive, using 1 instead".to_string());
        m_val = 1.0;
    }

    circuit.devices.push(Device::Diode(Diode {
        name: name.to_string(),
        node_pos,
        node_neg,
        model: model_tok.clone(),
        area: leading.or(area).unwrap_or(dm.area),
        m: m_val,
        ic: ic.or(dm.def_ic),
        off: off || dm.def_off,
    }));
    Ok(())
}

/// Handle one BJT line: `Qn n1 n2 n3 [n4] <model> [params…]`.
fn device_bjt(
    circuit: &mut Circuit,
    name: &str,
    models: &[Model],
    param_ctx: &ParamContext,
    stmt: &Statement,
) -> Result<()> {
    let line_str = rejoin(name, &stmt.rest);
    if stmt.rest.len() < 4 {
        return Err(Error::at(
            format!("not a valid device line: '{line_str}'"),
            stmt.line,
        ));
    }
    let node_base = node(&stmt.rest[0], stmt.line)?;
    let node_col = node(&stmt.rest[1], stmt.line)?;
    let node_emit = node(&stmt.rest[2], stmt.line)?;

    let (node_subst, model_tok, param_start, bm) =
        if let Some(m) = models.iter().find(|m| m.name == stmt.rest[3]) {
            if let ModelDef::Bjt(b) = &m.def {
                // A declared BJT model is always read as the model
                // (substrate = gnode).
                (NodeRef::Ground, stmt.rest[3].as_str(), 4, b)
            } else {
                // A declared model of another type: the 4th token is the
                // substrate node; the 5th must be a BJT model.
                bjt_subst_and_model(models, &stmt.rest, &line_str, stmt.line)?
            }
        } else {
            // An undeclared 4th token: the substrate node.
            bjt_subst_and_model(models, &stmt.rest, &line_str, stmt.line)?
        };

    let params = &stmt.rest[param_start..];
    let mut tokens = Tokens::new(params, stmt.line, &line_str, LineKind::Device, param_ctx);
    let mut area: Option<f64> = None;
    let mut areab: Option<f64> = None;
    let mut areac: Option<f64> = None;
    let mut mv: Option<f64> = None;
    let mut off = false;
    let mut ic: Option<f64> = None;
    let mut icvbe: Option<f64> = None;
    let mut icvce: Option<f64> = None;
    let mut leading: Option<f64> = None;

    // Leading value (first token only): the instance area; it overrides an
    // explicit `area=` (which is still parsed and validated).
    if let Some(t) = tokens.peek() {
        if let Ok(v) = param_ctx.value(t, stmt.line) {
            leading = Some(v);
            tokens.advance();
        }
    }
    while let Some(token) = tokens.peek() {
        let (bare, inline) = split_token(token);
        tokens.advance();
        match bare {
            "area" => area = Some(tokens.real(inline)?),
            "areab" => areab = Some(tokens.real(inline)?),
            "areac" => areac = Some(tokens.real(inline)?),
            "m" => mv = Some(tokens.real(inline)?),
            "off" => {
                flag_value(inline, param_ctx, stmt.line)?;
                off = true;
            }
            "ic" => ic = Some(tokens.real(inline)?),
            "icvbe" => icvbe = Some(tokens.real(inline)?),
            "icvce" => icvce = Some(tokens.real(inline)?),
            _ => return Err(inst_rule45(token, bare, BJT_INST_RULE4, stmt.line)),
        }
    }

    let area_val = leading.or(area).or(bm.def_area).unwrap_or(1.0);
    circuit.devices.push(Device::Bjt(Bjt {
        name: name.to_string(),
        node_base,
        node_col,
        node_emit,
        node_subst,
        model: model_tok.to_string(),
        area: area_val,
        areab: areab.unwrap_or(area_val),
        areac: areac.unwrap_or(area_val),
        m: mv.unwrap_or(1.0),
        off: off || bm.def_off,
        ic: ic.or(bm.def_ic),
        icvbe: icvbe.or(bm.def_icvbe),
        icvce: icvce.or(bm.def_icvce),
    }));
    Ok(())
}

/// The 4th token of a BJT line is the substrate node; the 5th must be a
/// declared BJT model (else `unknown model '<tok>'`).
fn bjt_subst_and_model<'a>(
    models: &'a [Model],
    rest: &'a [String],
    line_str: &str,
    line: u32,
) -> Result<(NodeRef, &'a str, usize, &'a BjtModel)> {
    let node_subst = node(&rest[3], line)?;
    if rest.len() < 5 {
        return Err(Error::at(
            format!("not a valid device line: '{line_str}'"),
            line,
        ));
    }
    let model_tok = &rest[4];
    let Some(m) = models.iter().find(|m| m.name == *model_tok) else {
        return Err(Error::at(format!("unknown model '{model_tok}'"), line));
    };
    let ModelDef::Bjt(b) = &m.def else {
        return Err(Error::at(format!("unknown model '{model_tok}'"), line));
    };
    Ok((node_subst, model_tok, 5, b))
}

/// Handle one JFET line: `Jn n_d n_g n_s <model> [params…]` (R8).
fn device_jfet(
    circuit: &mut Circuit,
    name: &str,
    models: &[Model],
    param_ctx: &ParamContext,
    stmt: &Statement,
) -> Result<()> {
    let line_str = rejoin(name, &stmt.rest);
    if stmt.rest.len() < 4 {
        return Err(Error::at(
            format!("not a valid device line: '{line_str}'"),
            stmt.line,
        ));
    }
    let node_drain = node(&stmt.rest[0], stmt.line)?;
    let node_gate = node(&stmt.rest[1], stmt.line)?;
    let node_source = node(&stmt.rest[2], stmt.line)?;
    let model_tok = &stmt.rest[3];
    // A missing, undeclared, or wrong-type model is one error (R8, recorded
    // divergence: C auto-creates a default model, `inp2j.c`).
    let Some(m) = models.iter().find(|m| m.name == *model_tok) else {
        return Err(Error::at(format!("unknown model '{model_tok}'"), stmt.line));
    };
    let ModelDef::Jfet(jm) = &m.def else {
        return Err(Error::at(format!("unknown model '{model_tok}'"), stmt.line));
    };

    let params = &stmt.rest[4..];
    let mut tokens = Tokens::new(params, stmt.line, &line_str, LineKind::Device, param_ctx);
    let mut area: Option<f64> = None;
    let mut mv: Option<f64> = None;
    let mut off = false;
    let mut ic: Option<f64> = None;
    let mut ic_vds: Option<f64> = None;
    let mut ic_vgs: Option<f64> = None;
    let mut temp: Option<f64> = None;
    let mut dtemp: Option<f64> = None;
    let mut leading: Option<f64> = None;

    // Leading value (first token only): the instance area; it overrides an
    // explicit `area=` (which is still parsed and validated).
    if let Some(t) = tokens.peek() {
        if let Ok(v) = param_ctx.value(t, stmt.line) {
            leading = Some(v);
            tokens.advance();
        }
    }
    while let Some(token) = tokens.peek() {
        let (bare, inline) = split_token(token);
        tokens.advance();
        match bare {
            "area" => area = Some(tokens.real(inline)?),
            "m" => mv = Some(tokens.real(inline)?),
            "off" => {
                flag_value(inline, param_ctx, stmt.line)?;
                off = true;
            }
            "ic" => ic = Some(tokens.real(inline)?),
            "ic-vds" => ic_vds = Some(tokens.real(inline)?),
            "ic-vgs" => ic_vgs = Some(tokens.real(inline)?),
            "temp" => temp = Some(tokens.real(inline)?),
            "dtemp" => dtemp = Some(tokens.real(inline)?),
            _ => return Err(inst_rule45(token, bare, JFET_INST_RULE4, stmt.line)),
        }
    }

    let mut m_val = mv.unwrap_or(1.0);
    if m_val <= 0.0 {
        circuit
            .warnings
            .push("m must be positive, using 1 instead".to_string());
        m_val = 1.0;
    }

    circuit.devices.push(Device::Jfet(Jfet {
        name: name.to_string(),
        node_drain,
        node_gate,
        node_source,
        model: model_tok.clone(),
        area: leading.or(area).or(jm.def_area).unwrap_or(1.0),
        m: m_val,
        off: off || jm.def_off,
        ic: ic.or(jm.def_ic),
        ic_vds: ic_vds.or(jm.def_ic_vds),
        ic_vgs: ic_vgs.or(jm.def_ic_vgs),
        // Instance value wins over the model default (both in °C / K Δ).
        temp: temp.or(jm.def_temp),
        dtemp: dtemp.or(jm.def_dtemp),
    }));
    Ok(())
}

/// Handle one switch line: `Sn n1 n2 n3 n4 <model> [params…]`.
fn device_switch(
    circuit: &mut Circuit,
    name: &str,
    models: &[Model],
    param_ctx: &ParamContext,
    stmt: &Statement,
) -> Result<()> {
    let line_str = rejoin(name, &stmt.rest);
    if stmt.rest.len() < 5 {
        return Err(Error::at(
            format!("not a valid device line: '{line_str}'"),
            stmt.line,
        ));
    }
    let node_pos = node(&stmt.rest[0], stmt.line)?;
    let node_neg = node(&stmt.rest[1], stmt.line)?;
    let node_ctrl_pos = node(&stmt.rest[2], stmt.line)?;
    let node_ctrl_neg = node(&stmt.rest[3], stmt.line)?;
    let model_tok = &stmt.rest[4];
    let Some(m) = models.iter().find(|m| m.name == *model_tok) else {
        return Err(Error::at(format!("unknown model '{model_tok}'"), stmt.line));
    };
    let ModelDef::Switch(sm) = &m.def else {
        return Err(Error::at(format!("unknown model '{model_tok}'"), stmt.line));
    };

    let params = &stmt.rest[5..];
    let mut tokens = Tokens::new(params, stmt.line, &line_str, LineKind::Device, param_ctx);
    let mut state: Option<bool> = None;

    // Leading value (first token only): consumed and ignored.
    if let Some(t) = tokens.peek() {
        if param_ctx.value(t, stmt.line).is_ok() {
            tokens.advance();
        }
    }
    while let Some(token) = tokens.peek() {
        let (bare, inline) = split_token(token);
        tokens.advance();
        match bare {
            "on" => {
                flag_value(inline, param_ctx, stmt.line)?;
                state = Some(true);
            }
            "off" => {
                flag_value(inline, param_ctx, stmt.line)?;
                state = Some(false);
            }
            _ => return Err(inst_rule45(token, bare, SWITCH_INST_RULE4, stmt.line)),
        }
    }

    circuit.devices.push(Device::Switch(Switch {
        name: name.to_string(),
        node_pos,
        node_neg,
        node_ctrl_pos,
        node_ctrl_neg,
        model: model_tok.clone(),
        initial_state: state.or(sm.def_state),
    }));
    Ok(())
}

/// Handle one `H` (ccvs) line: `Hn n+ n- cbr gain` (T1a). The control
/// source `cbr` is resolved in the `resolve_controls` post-pass.
fn device_cvcs(
    circuit: &mut Circuit,
    name: &str,
    param_ctx: &ParamContext,
    stmt: &Statement,
) -> Result<()> {
    let line_str = rejoin(name, &stmt.rest);
    if stmt.rest.len() < 3 {
        return Err(Error::at(
            format!("not a valid device line: '{line_str}'"),
            stmt.line,
        ));
    }
    if stmt.rest.len() == 3 {
        return Err(Error::at(format!("'{name}': missing gain"), stmt.line));
    }
    if stmt.rest.len() > 4 {
        return Err(Error::at(
            format!("'{name}': unknown parameter '{}'", stmt.rest[4]),
            stmt.line,
        ));
    }
    let node_pos = node(&stmt.rest[0], stmt.line)?;
    let node_neg = node(&stmt.rest[1], stmt.line)?;
    let gain = param_ctx.value(&stmt.rest[3], stmt.line)?;
    circuit.devices.push(Device::Cvcs(Cvcs {
        name: name.to_string(),
        node_pos,
        node_neg,
        control: stmt.rest[2].clone(),
        control_idx: 0, // patched by resolve_controls
        gain,
    }));
    Ok(())
}

/// True for a `VALUE=` token (R3, LTspice dialect): case-insensitive,
/// and the `=` must follow the keyword immediately.
fn value_expression_start(token: &str) -> bool {
    starts_with_prefix_ignore_ascii_case(token, "value=")
}

/// Handle one behavioral E/G line with a `VALUE={expr}` expression (R3):
/// `En n+ n- VALUE={expr}`. The trailing tokens are rejoined with spaces
/// (continuations were spliced before tokenization), the `VALUE=` prefix
/// is stripped, the outer braces of `VALUE={...}` are removed when both
/// are present, and the body is parsed with the expression grammar (R3
/// contract). Parameter references are folded scope-resolved at parse
/// time; only node voltages remain for evaluation.
fn device_expression(
    circuit: &mut Circuit,
    name: &str,
    param_ctx: &ParamContext,
    stmt: &Statement,
    is_v: bool,
) -> Result<()> {
    let node_pos = node(&stmt.rest[0], stmt.line)?;
    let node_neg = node(&stmt.rest[1], stmt.line)?;
    // The caller verified the `VALUE=` prefix; the token is 6 ASCII
    // bytes, so the byte slice is safe.
    let body = stmt.rest[2..].join(" ");
    let body = body[6..].trim();
    // Strip the outer `{...}` only when both braces are present.
    let body = body
        .strip_prefix('{')
        .and_then(|b| b.strip_suffix('}'))
        .unwrap_or(body);
    if body.is_empty() {
        return Err(Error::at("missing expression".to_string(), stmt.line));
    }
    // Contract (R3 error table): any syntax error surfaces as
    // `invalid expression '<expr>'` with the source line; the parser's
    // own message is kept for the expression unit tests only.
    let tree = expression::parse(body)
        .map_err(|_| Error::at(format!("invalid expression '{body}'"), stmt.line))?;
    let tree = fold_expression_params(&tree, param_ctx, stmt.line)?;
    circuit.devices.push(Device::Expression(ExpressionSource {
        name: name.to_string(),
        node_pos,
        node_neg,
        is_v,
        expression: tree,
        line: stmt.line,
    }));
    Ok(())
}

/// Replace parameter references in a parsed expression with constants
/// (R3 contract: scope-resolved at parse time, so evaluation needs
/// voltages only). The lookup mirrors `ParamContext::value`: a valueless formal of
/// the enclosing instance errors at the `X` line first; otherwise the
/// name must exist in the current scope — a miss falls back to the
/// built-in parameters (`expression::builtin_param`, docs "R6 — built-in
/// expression parameters") — else `unknown parameter '<p>' in expression`.
/// Parameter names are matched case-sensitively (the `pi`/`e` constants
/// were already folded in `expression::Parser::atom`).
fn fold_expression_params(
    tree: &expression::Node,
    param_ctx: &ParamContext,
    line: u32,
) -> Result<expression::Node> {
    use expression::Node;
    Ok(match tree {
        Node::Param(p) => {
            // Value-position semantics (docs "R3 — source syntax"): the
            // valueless-formal check runs first (error at the `X` line);
            // a name that is not a formal at all is the expression's own
            // unknown-parameter error, not the value-position one.
            param_ctx.check_valueless(p)?;
            match param_ctx.params.get(p) {
                Some(v) => Node::Const(*v),
                None => match expression::builtin_param(p) {
                    Some(v) => Node::Const(v),
                    None => {
                        return Err(Error::at(
                            format!("unknown parameter '{p}' in expression"),
                            line,
                        ))
                    }
                },
            }
        }
        Node::Neg(a) => Node::Neg(Box::new(fold_expression_params(a, param_ctx, line)?)),
        Node::Plus(a, b) => Node::Plus(
            Box::new(fold_expression_params(a, param_ctx, line)?),
            Box::new(fold_expression_params(b, param_ctx, line)?),
        ),
        Node::Minus(a, b) => Node::Minus(
            Box::new(fold_expression_params(a, param_ctx, line)?),
            Box::new(fold_expression_params(b, param_ctx, line)?),
        ),
        Node::Times(a, b) => Node::Times(
            Box::new(fold_expression_params(a, param_ctx, line)?),
            Box::new(fold_expression_params(b, param_ctx, line)?),
        ),
        Node::Div(a, b) => Node::Div(
            Box::new(fold_expression_params(a, param_ctx, line)?),
            Box::new(fold_expression_params(b, param_ctx, line)?),
        ),
        Node::Pow(a, b) => Node::Pow(
            Box::new(fold_expression_params(a, param_ctx, line)?),
            Box::new(fold_expression_params(b, param_ctx, line)?),
        ),
        Node::Cmp { op, a, b } => Node::Cmp {
            op: *op,
            a: Box::new(fold_expression_params(a, param_ctx, line)?),
            b: Box::new(fold_expression_params(b, param_ctx, line)?),
        },
        Node::Tern { c, t, e } => Node::Tern {
            c: Box::new(fold_expression_params(c, param_ctx, line)?),
            t: Box::new(fold_expression_params(t, param_ctx, line)?),
            e: Box::new(fold_expression_params(e, param_ctx, line)?),
        },
        Node::If { c, t, e } => Node::If {
            c: Box::new(fold_expression_params(c, param_ctx, line)?),
            t: Box::new(fold_expression_params(t, param_ctx, line)?),
            e: Box::new(fold_expression_params(e, param_ctx, line)?),
        },
        Node::Func { name, args } => Node::Func {
            name: name.clone(),
            args: args
                .iter()
                .map(|a| fold_expression_params(a, param_ctx, line))
                .collect::<Result<Vec<_>>>()?,
        },
        // Constants and node references need no folding.
        Node::Const(_) | Node::V1(_) | Node::V2(..) => tree.clone(),
    })
}

/// Handle one `E` (vcvs) line: `En n+ n- cpos cneg gain` (T1a) or
/// `En n+ n- VALUE={expr}` (R3).
fn device_vvcs(
    circuit: &mut Circuit,
    name: &str,
    param_ctx: &ParamContext,
    stmt: &Statement,
) -> Result<()> {
    let line_str = rejoin(name, &stmt.rest);
    if stmt.rest.len() < 3 {
        return Err(Error::at(
            format!("not a valid device line: '{line_str}'"),
            stmt.line,
        ));
    }
    if value_expression_start(&stmt.rest[2]) {
        return device_expression(circuit, name, param_ctx, stmt, true);
    }
    if stmt.rest.len() < 4 {
        return Err(Error::at(
            format!("not a valid device line: '{line_str}'"),
            stmt.line,
        ));
    }
    if stmt.rest.len() == 4 {
        return Err(Error::at(format!("'{name}': missing gain"), stmt.line));
    }
    if stmt.rest.len() > 5 {
        return Err(Error::at(
            format!("'{name}': unknown parameter '{}'", stmt.rest[5]),
            stmt.line,
        ));
    }
    let node_pos = node(&stmt.rest[0], stmt.line)?;
    let node_neg = node(&stmt.rest[1], stmt.line)?;
    let node_ctrl_pos = node(&stmt.rest[2], stmt.line)?;
    let node_ctrl_neg = node(&stmt.rest[3], stmt.line)?;
    let gain = param_ctx.value(&stmt.rest[4], stmt.line)?;
    circuit.devices.push(Device::Vvcs(Vvcs {
        name: name.to_string(),
        node_pos,
        node_neg,
        node_ctrl_pos,
        node_ctrl_neg,
        gain,
    }));
    Ok(())
}

/// Handle one `G` (vccs) line: `Gn n+ n- cpos cneg gain` (T1a) or
/// `Gn n+ n- VALUE={expr}` (R3).
fn device_vccs(
    circuit: &mut Circuit,
    name: &str,
    param_ctx: &ParamContext,
    stmt: &Statement,
) -> Result<()> {
    let line_str = rejoin(name, &stmt.rest);
    if stmt.rest.len() < 3 {
        return Err(Error::at(
            format!("not a valid device line: '{line_str}'"),
            stmt.line,
        ));
    }
    if value_expression_start(&stmt.rest[2]) {
        return device_expression(circuit, name, param_ctx, stmt, false);
    }
    if stmt.rest.len() < 4 {
        return Err(Error::at(
            format!("not a valid device line: '{line_str}'"),
            stmt.line,
        ));
    }
    if stmt.rest.len() == 4 {
        return Err(Error::at(format!("'{name}': missing gain"), stmt.line));
    }
    if stmt.rest.len() > 5 {
        return Err(Error::at(
            format!("'{name}': unknown parameter '{}'", stmt.rest[5]),
            stmt.line,
        ));
    }
    let node_pos = node(&stmt.rest[0], stmt.line)?;
    let node_neg = node(&stmt.rest[1], stmt.line)?;
    let node_ctrl_pos = node(&stmt.rest[2], stmt.line)?;
    let node_ctrl_neg = node(&stmt.rest[3], stmt.line)?;
    let gain = param_ctx.value(&stmt.rest[4], stmt.line)?;
    circuit.devices.push(Device::Vccs(Vccs {
        name: name.to_string(),
        node_pos,
        node_neg,
        node_ctrl_pos,
        node_ctrl_neg,
        gain,
    }));
    Ok(())
}

/// Handle one `F` (cccs) line: `Fn n+ n- cbr gain` (T1a). The control
/// source `cbr` is resolved in the `resolve_controls` post-pass.
fn device_cccs(
    circuit: &mut Circuit,
    name: &str,
    param_ctx: &ParamContext,
    stmt: &Statement,
) -> Result<()> {
    let line_str = rejoin(name, &stmt.rest);
    if stmt.rest.len() < 3 {
        return Err(Error::at(
            format!("not a valid device line: '{line_str}'"),
            stmt.line,
        ));
    }
    if stmt.rest.len() == 3 {
        return Err(Error::at(format!("'{name}': missing gain"), stmt.line));
    }
    if stmt.rest.len() > 4 {
        return Err(Error::at(
            format!("'{name}': unknown parameter '{}'", stmt.rest[4]),
            stmt.line,
        ));
    }
    let node_pos = node(&stmt.rest[0], stmt.line)?;
    let node_neg = node(&stmt.rest[1], stmt.line)?;
    let gain = param_ctx.value(&stmt.rest[3], stmt.line)?;
    circuit.devices.push(Device::Cccs(Cccs {
        name: name.to_string(),
        node_pos,
        node_neg,
        control: stmt.rest[2].clone(),
        control_idx: 0, // patched by resolve_controls
        gain,
    }));
    Ok(())
}

/// A device that carries a branch current and can therefore control an
/// `H`/`F` source (T1a; C: the `V`/`H`/`E` sources create branch nodes,
/// docs "T1a — errors" — inductors are deliberately excluded; R3: an
/// `E`-expression source carries a branch current too, a `G` one not).
fn is_branch_source(d: &Device) -> bool {
    match d {
        Device::Lin(el) => matches!(el.kind, ElementKind::V),
        Device::Cvcs(_) | Device::Vvcs(_) => true,
        Device::Expression(source) => source.is_v,
        _ => false,
    }
}

/// The first branch source (netlist order) named `control`, if any.
fn find_control(circuit: &Circuit, control: &str) -> Option<usize> {
    circuit
        .devices
        .iter()
        .position(|d| d.name() == control && is_branch_source(d))
}

/// Post-pass (T1a), per device in netlist order: the shorted `H`/`E`
/// check (C: `ccvsset.c:34-39`, `vcvsset.c:35-39`) and the `H`/`F`
/// control-source lookup (C: `ccvsset.c:45-50`, `cccsset.c:36-41`).
/// Forward references are valid; `device_lines[i]` is the 1-based netlist
/// line of the `i`-th device (for error reporting). `collector` is the active
/// error collector: in collect mode a shorted source or an unknown
/// controlling source is recorded and that device is left unpatched. The
/// phase-2 internal error stays `Err` in both modes.
fn resolve_controls(
    circuit: &mut Circuit,
    device_lines: &[u32],
    collector: &mut Collector,
) -> Result<()> {
    // Phase 1: validate (the `&mut` patch must not overlap the read).
    let mut patches: Vec<(usize, usize)> = Vec::new();
    for (i, d) in circuit.devices.iter().enumerate() {
        let line = device_lines[i];
        let (name, control) = match d {
            Device::Cvcs(h) => (h.name.clone(), Some(h.control.clone())),
            Device::Cccs(f) => (f.name.clone(), Some(f.control.clone())),
            Device::Vvcs(e) => (e.name.clone(), None),
            _ => continue,
        };
        match d {
            Device::Cvcs(h) if h.node_pos == h.node_neg => {
                match collector.handle(Error::at(
                    format!("instance '{name}' is a shorted CCVS"),
                    line,
                )) {
                    Some(e) => return Err(e),
                    None => continue,
                }
            }
            Device::Vvcs(e) if e.node_pos == e.node_neg => {
                match collector.handle(Error::at(
                    format!("instance '{name}' is a shorted VCVS"),
                    line,
                )) {
                    Some(e) => return Err(e),
                    None => continue,
                }
            }
            _ => {}
        }
        if let Some(ctrl) = control {
            let idx = match find_control(circuit, &ctrl) {
                Some(idx) => idx,
                None => match collector.handle(Error::at(
                    format!("'{name}': unknown controlling source '{ctrl}'"),
                    line,
                )) {
                    Some(e) => return Err(e),
                    None => continue,
                },
            };
            patches.push((i, idx));
        }
    }
    // Phase 2: patch the resolved indices (device order is unchanged).
    for (i, idx) in patches {
        match &mut circuit.devices[i] {
            Device::Cvcs(h) => h.control_idx = idx,
            Device::Cccs(f) => f.control_idx = idx,
            _ => {
                return Err(Error::new(
                    "internal error: control patch on a non-controlled device",
                ))
            }
        }
    }
    Ok(())
}

/// Post-pass (R11/R16), per `K` device in netlist order: check that every
/// coupled reference names an inductor (`L`) that exists in the flattened circuit
/// (forward references are valid, like the `H`/`F` control refs; C checks
/// the inductor list at load time, `muttemp.c`). The check is validation-only
/// — the coupling is inert in `.op` anyway (docs "R11"). In collect mode an
/// unknown or non-`L` reference is recorded and the `K` device stays in the
/// circuit (a no-op either way); the phase-2 internal error stays `Err` in
/// both modes.
fn resolve_mutual(
    circuit: &Circuit,
    device_lines: &[u32],
    collector: &mut Collector,
) -> Result<()> {
    for (i, d) in circuit.devices.iter().enumerate() {
        let Device::Mutual(m) = d else {
            continue;
        };
        let line = device_lines[i];
        for ind in &m.inds {
            let ok = circuit.devices.iter().any(|other| {
                other.name() == ind && matches!(other, Device::Lin(el) if el.kind == ElementKind::L)
            });
            if !ok {
                if let Some(e) = collector.handle(Error::at(
                    format!("{}: coupling to non-existent inductor {ind}", m.name),
                    line,
                )) {
                    return Err(e);
                }
            }
        }
    }
    Ok(())
}

/// The value-lookup context of a flattened statement (T1b): the instance
/// context when present, the global `.param` table otherwise.
fn param_ctx_for<'a>(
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

/// The empty valueless-formal set (top-level statements); lazily built
/// because `HashSet::new` is not const.
fn empty_set() -> &'static HashSet<String> {
    static SET: std::sync::OnceLock<HashSet<String>> = std::sync::OnceLock::new();
    SET.get_or_init(HashSet::new)
}

/// The subcircuit expander (T1b): replaces `X` instances with renamed
/// copies of their subcircuit bodies, recursively. Single-pass recursion
/// reproduces the observable result of C's repeated `doit` passes
/// (`subckt.c:586-784`); the instance chain is the incoming chain plus
/// the refdes as written.
struct Expander<'a> {
    defs: &'a HashMap<String, SubcktDefinition>,
    /// The top-level `.param` table (substitutes bare names in formal
    /// defaults and `X` overrides).
    params: &'a HashMap<String, f64>,
    /// The top-level `.model` names of BJT type (`npn`/`pnp`): a BJT 4th
    /// token referring to one is the model, not the substrate node.
    global_bjt_models: &'a HashSet<String>,
    /// The instance chains already expanded (duplicate-name detection).
    seen: HashSet<String>,
    /// The subcircuit names on the current expansion stack (recursion).
    stack: Vec<String>,
    /// The formal contexts of the expanded instances.
    ctxs: Vec<FormalContext>,
    /// The expanded `X` instances in expansion order (R17 pin currents);
    /// a nested instance is pushed by the parent's `emit_body`, so parents
    /// precede children.
    instances: Vec<Instance>,
    /// The flattened statements, in deck order.
    out: Vec<FlatStatement>,
    /// The active error collector (R10): fail-fast hands the first error
    /// back, collect mode records it and the callers recover per instance.
    collector: &'a mut Collector,
}

impl<'a> Expander<'a> {
    /// Expand the top deck (the `.subckt` blocks already collected): the
    /// top-level `X` instances are expanded in place, the other lines
    /// (devices, `.model`, `.title`, `.op`, …) pass through unchanged;
    /// the top-level `.param` and `.options` lines were applied before the
    /// expansion and are skipped.
    fn run(mut self, top: Vec<Statement>) -> Result<FlatDeck> {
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

/// Diode model line, rule 4: the C diode parameter table (model and
/// instance, aliases included) outside the S2 set.
const DIODE_MODEL_RULE4: &[&str] = &[
    "jsw",
    "isw",
    "rsw",
    "trs",
    "trs1",
    "trs2",
    "ns",
    "ttt1",
    "ttt2",
    "tm1",
    "tm2",
    "cjp",
    "cjsw",
    "php",
    "vjsw",
    "mjsw",
    "ikp",
    "tlev",
    "tlevc",
    "gap1",
    "gap2",
    "cta",
    "ctc",
    "ctp",
    "tpb",
    "tvj",
    "thphp",
    "jtun",
    "jtunsw",
    "ntun",
    "xtitun",
    "keg",
    "kf",
    "af",
    "fcs",
    "tcv",
    "tbv1",
    "cond",
    "isr",
    "nr",
    "vp",
    "qpscale",
    "rth0",
    "cth0",
    "fv_max",
    "bv_max",
    "id_max",
    "te_max",
    "pd_max",
    "lm",
    "lp",
    "wm",
    "wp",
    "xom",
    "xoi",
    "xm",
    "xp",
    "xw",
    "temp",
    "dtemp",
    "perim",
    "w",
    "l",
    "thermal",
    "sens_area",
    "vd",
    "id",
    "c",
    "gd",
    "cd",
    "cdsw",
    "charge",
    "qd",
    "capcur",
    "p",
    "sens_dc",
    "sens_real",
    "sens_imag",
    "sens_mag",
    "sens_ph",
    "sens_cplx",
];

/// Diode instance line, rule 4: the C diode instance table outside the S2
/// set.
const DIODE_INST_RULE4: &[&str] = &[
    "temp",
    "dtemp",
    "pj",
    "perim",
    "w",
    "l",
    "lm",
    "lp",
    "wm",
    "wp",
    "thermal",
    "sens_area",
    "vd",
    "id",
    "c",
    "gd",
    "cd",
    "cdsw",
    "charge",
    "qd",
    "capcur",
    "p",
    "sens_dc",
    "sens_real",
    "sens_imag",
    "sens_mag",
    "sens_ph",
    "sens_cplx",
];

/// BJT model line, rule 4: the C BJT parameter table (model and instance,
/// aliases included) outside the S2 set.
const BJT_MODEL_RULE4: &[&str] = &[
    "type",
    "irb",
    "rbm",
    "xtf",
    "vtf",
    "itf",
    "ptf",
    "kf",
    "af",
    "rco",
    "vo",
    "gamma",
    "qco",
    "transtimevbcfact",
    "excessphasefactor",
    "tbf1",
    "tbf2",
    "tbr1",
    "tbr2",
    "tikf1",
    "tikf2",
    "tikr1",
    "tikr2",
    "tirb1",
    "tirb2",
    "tnc1",
    "tnc2",
    "tne1",
    "tne2",
    "tnf1",
    "tnf2",
    "tnr1",
    "tnr2",
    "trb1",
    "trb",
    "trb2",
    "trc1",
    "trc",
    "trc2",
    "tre1",
    "tre",
    "tre2",
    "trm1",
    "trm2",
    "tvaf1",
    "tvaf2",
    "tvar1",
    "tvar2",
    "ctc",
    "cte",
    "cts",
    "tvjc",
    "tvje",
    "tvjs",
    "titf1",
    "titf2",
    "ttf1",
    "ttf2",
    "ttr1",
    "ttr2",
    "tmje1",
    "tmje2",
    "tmjc1",
    "tmjc2",
    "tmjs1",
    "tmjs2",
    "tns1",
    "tns2",
    "tis1",
    "tis2",
    "tise1",
    "tise2",
    "tisc1",
    "tisc2",
    "tiss1",
    "tiss2",
    "quasimod",
    "vg",
    "cn",
    "d",
    "vbe_max",
    "vbc_max",
    "vce_max",
    "pd_max",
    "ic_max",
    "ib_max",
    "te_max",
    "rth0",
    "sens_area",
    "colnode",
    "basenode",
    "emitnode",
    "substnode",
    "colprimenode",
    "colcxnode",
    "baseprimenode",
    "emitprimenode",
    "ib",
    "ie",
    "vbe",
    "vbc",
    "gm",
    "gpi",
    "gmu",
    "gx",
    "go",
    "geqcb",
    "gcsub",
    "gdsub",
    "geqbx",
    "cpi",
    "cmu",
    "cbx",
    "cqbe",
    "cqbc",
    "cqsub",
    "cqbx",
    "cexbc",
    "ft",
    "qbe",
    "qbc",
    "qsub",
    "qbx",
    "p",
    "sens_dc",
    "sens_real",
    "sens_imag",
    "sens_mag",
    "sens_ph",
    "sens_cplx",
    "temp",
    "dtemp",
    "collectorconduct",
    "emitterconduct",
];

/// BJT instance line, rule 4: the C BJT instance table outside the S2 set.
const BJT_INST_RULE4: &[&str] = &[
    "sens_area",
    "colnode",
    "basenode",
    "emitnode",
    "substnode",
    "colprimenode",
    "colcxnode",
    "baseprimenode",
    "emitprimenode",
    "ib",
    "ie",
    "vbe",
    "vbc",
    "gm",
    "gpi",
    "gmu",
    "gx",
    "go",
    "geqcb",
    "gcsub",
    "gdsub",
    "geqbx",
    "cpi",
    "cmu",
    "cbx",
    "cqbe",
    "cqbc",
    "cqsub",
    "cqbx",
    "cexbc",
    "ft",
    "qbe",
    "qbc",
    "qsub",
    "qbx",
    "p",
    "sens_dc",
    "sens_real",
    "sens_imag",
    "sens_mag",
    "sens_ph",
    "sens_cplx",
    "temp",
    "dtemp",
    "collectorconduct",
    "emitterconduct",
];

/// Switch model line, rule 4: the C switch parameter table outside the S2
/// set.
const SWITCH_MODEL_RULE4: &[&str] = &[
    "gon",
    "goff",
    "pos_node",
    "neg_node",
    "cont_p_node",
    "cont_n_node",
    "i",
    "p",
];

/// Switch instance line, rule 4: the C switch instance table outside the
/// S2 set.
const SWITCH_INST_RULE4: &[&str] = &[
    "vt",
    "vh",
    "ron",
    "roff",
    "pos_node",
    "neg_node",
    "cont_p_node",
    "cont_n_node",
    "i",
    "p",
];

/// JFET model line, rule 4 (R8): the C JFET model-table entries outside
/// the accepted set (`type`, `gd`, `gs`) plus the read-only instance names.
/// `is` is a valid model parameter (caught by rule 1); `temp`/`dtemp` are
/// rule-3 defaults; `m`/`level` are rule 2.
const JFET_MODEL_RULE4: &[&str] = &[
    "type",
    "gd",
    "gs",
    "drain-node",
    "gate-node",
    "source-node",
    "drain-prime-node",
    "source-prime-node",
    "vgs",
    "vgd",
    "ig",
    "id",
    "igd",
    "gm",
    "gds",
    "ggs",
    "ggd",
    "qgs",
    "qgd",
    "cqgs",
    "cqgd",
    "p",
];

/// JFET instance line, rule 4 (R8): the C JFET instance table outside the
/// accepted set (the read-only names only; `temp`/`dtemp`/`m`/`area`/`off`
/// /`ic`/`ic-vds`/`ic-vgs` are accepted instance parameters).
const JFET_INST_RULE4: &[&str] = &[
    "drain-node",
    "gate-node",
    "source-node",
    "drain-prime-node",
    "source-prime-node",
    "vgs",
    "vgd",
    "ig",
    "id",
    "igd",
    "gm",
    "gds",
    "ggs",
    "ggd",
    "qgs",
    "qgd",
    "cqgs",
    "cqgd",
    "p",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty value-lookup context (T1a/T1b): no `.param` values and no
    /// valueless formals.
    fn no_params() -> ParamContext<'static> {
        static P: std::sync::OnceLock<HashMap<String, f64>> = std::sync::OnceLock::new();
        ParamContext {
            params: P.get_or_init(HashMap::new),
            unvalued: empty_set(),
            error: None,
        }
    }

    /// Parse one `.param` line (simple form, T1a) into `params` (last
    /// definition wins); only the tests need this convenience wrapper.
    fn parse_param_line(
        rest: &[String],
        line: u32,
        params: &mut HashMap<String, f64>,
    ) -> Result<()> {
        for (name, raw) in param_pairs(rest, line)? {
            params.insert(name, crate::value::parse_value(&raw, line)?);
        }
        Ok(())
    }

    #[test]
    fn node_gnd_and_zero() {
        assert_eq!(node("gnd", 1).unwrap(), NodeRef::Ground);
        assert_eq!(node("0", 1).unwrap(), NodeRef::Ground);
        // `gnd` is exact lowercase; `GND` is an ordinary node name.
        assert_eq!(node("GND", 1).unwrap(), NodeRef::Named("GND".into()));
        // Device-shaped names are legal nodes (separate namespaces).
        assert_eq!(node("R1", 1).unwrap(), NodeRef::Named("R1".into()));
    }

    #[test]
    fn node_invalid() {
        assert!(node("$", 1).is_err());
        assert!(node("-5", 1).is_err());
        assert_eq!(node("$", 2).unwrap_err().message, "invalid node name '$'");
    }

    #[test]
    fn classify_prefixes() {
        assert_eq!(classify("R1").unwrap().0, DevicePrefix::Lin(ElementKind::R));
        assert_eq!(classify("v2").unwrap().0, DevicePrefix::Lin(ElementKind::V));
        assert_eq!(classify("I9x").unwrap().1, "9x");
        assert_eq!(classify("D1").unwrap().0, DevicePrefix::Diode);
        assert_eq!(classify("q2").unwrap().0, DevicePrefix::Bjt);
        assert_eq!(classify("S3").unwrap().0, DevicePrefix::Switch);
        assert_eq!(classify("H4").unwrap().0, DevicePrefix::Cvcs);
        assert_eq!(classify("e5").unwrap().0, DevicePrefix::Vvcs);
        assert_eq!(classify("G6").unwrap().0, DevicePrefix::Vccs);
        assert_eq!(classify("f7").unwrap().0, DevicePrefix::Cccs);
        // Flattened (T1b) instance-chain names carry `.` in the tail.
        assert_eq!(
            classify("R.x1.R1").unwrap().0,
            DevicePrefix::Lin(ElementKind::R)
        );
        assert_eq!(classify("R.x1.R1").unwrap().1, ".x1.R1");
        // `x`/`X` is an instance prefix, not a device prefix.
        assert!(classify("X1").is_none());
        assert!(classify("x1.X2").is_none());
        assert_eq!(classify("R").unwrap().1, "");
        assert!(classify("R-1").is_none());
    }

    #[test]
    fn model_name_grammar() {
        assert!(is_valid_model_name("DM"));
        assert!(is_valid_model_name("d_1.x"));
        assert!(is_valid_model_name("x1:md"));
        assert!(!is_valid_model_name(""));
        assert!(!is_valid_model_name("A-B"));
        assert!(!is_valid_model_name("a b"));
    }

    #[test]
    fn inst_token_and_renames() {
        // Instance tokens: `x`/`X` prefix with a non-empty plain remainder.
        assert!(is_inst_token("x1"));
        assert!(is_inst_token("X9b"));
        assert!(!is_inst_token("x"));
        assert!(!is_inst_token("x1.X2"));
        assert!(!is_inst_token("r1"));
        assert!(!is_inst_token(""));

        // The device-name rename (`translate_inst_name`); the chain is
        // never empty here (an instance always extends it).
        assert_eq!(inst_rename("R1", "x1"), "R.x1.R1");
        assert_eq!(inst_rename("X2", "x1"), "x1.X2");

        // The node rename: ground first, then the port map, then the chain.
        let map = vec![("p".to_string(), "1".to_string())];
        assert_eq!(rename_node("0", "x1", &map), "0");
        assert_eq!(rename_node("gnd", "x1", &map), "gnd");
        assert_eq!(rename_node("p", "x1", &map), "1");
        assert_eq!(rename_node("m", "x1", &map), "x1.m");
        assert_eq!(rename_node("m", "", &map), "m");
    }

    #[test]
    fn split_token_forms() {
        assert_eq!(split_token("is"), ("is", None));
        assert_eq!(split_token("is=1e-14"), ("is", Some("1e-14")));
        assert_eq!(split_token("area="), ("area", Some("")));
        // A leading `=`: the whole token is the (invalid) name.
        assert_eq!(split_token("=5"), ("=5", None));
    }

    #[test]
    fn level_from_value_truncation() {
        assert_eq!(level_from_value(0.4), 0);
        assert_eq!(level_from_value(1.4), 1);
        assert_eq!(level_from_value(2.5), 3);
        assert_eq!(level_from_value(-1.0), 0);
        assert_eq!(level_from_value(100.0), 1);
        assert_eq!(level_from_value(-3.0), 1);
    }

    #[test]
    fn source_value_forms() {
        let p = no_params();
        let one = vec!["5".to_string()];
        let a = spec_source(&one, &p, 1).unwrap();
        assert_eq!(
            a,
            SourceSpec {
                value: 5.0,
                ac: None
            }
        );

        let dc = vec!["DC".to_string(), "5".to_string()];
        assert_eq!(
            spec_source(&dc, &p, 1).unwrap(),
            SourceSpec {
                value: 5.0,
                ac: None
            }
        );

        let dca = [
            "DC".to_string(),
            "5".to_string(),
            "AC".to_string(),
            "10".to_string(),
        ];
        assert_eq!(
            spec_source(&dca, &p, 1).unwrap(),
            SourceSpec {
                value: 5.0,
                ac: Some(10.0)
            }
        );

        let vca = ["5".to_string(), "AC".to_string(), "10".to_string()];
        assert_eq!(
            spec_source(&vca, &p, 1).unwrap(),
            SourceSpec {
                value: 5.0,
                ac: Some(10.0)
            }
        );

        let ac = ["AC".to_string(), "10".to_string()];
        assert_eq!(
            spec_source(&ac, &p, 1).unwrap(),
            SourceSpec {
                value: 0.0,
                ac: Some(10.0)
            }
        );
    }

    #[test]
    fn source_value_invalid() {
        let p = no_params();
        assert!(spec_source(&["DC".into()], &p, 1).is_err());
        assert!(spec_source(&["5".into(), "10".into()], &p, 1).is_err());
        assert!(spec_source(&["5".into(), "10".into(), "20".into()], &p, 1).is_err());
        let e = spec_source(&["DC".into(), "5".into(), "AC".into()], &p, 4).unwrap_err();
        assert_eq!(
            e.message,
            "invalid source value: 'DC 5 AC' (expected '<v>', 'DC <v> [AC <v>]', or '<v> AC <v>')"
        );
        assert_eq!(e.line, Some(4));
    }

    #[test]
    fn func_source_grouping_and_forms() {
        let p = no_params();
        // Whitespace-split tokens are regrouped by paren balance; PULSE at
        // t=0 evaluates to V1 (vsrcload.c:164-165).
        let src = ["PULSE(0 5 1n".to_string(), "1n 1n 1 1)".to_string()];
        assert_eq!(
            spec_source(&src, &p, 1).unwrap(),
            SourceSpec {
                value: 0.0,
                ac: None
            }
        );

        // SINE(0 1 1k 0 0 90) at t=0: Vo + Va*sin(90 deg) = 1.
        let sine = [
            "SINE(0".to_string(),
            "1".to_string(),
            "1k 0 0 90)".to_string(),
        ];
        assert_eq!(
            spec_source(&sine, &p, 1).unwrap(),
            SourceSpec {
                value: 1.0,
                ac: None
            }
        );

        // An explicit DC wins over the function (vsrcload.c:75-83).
        let dca = [
            "DC".to_string(),
            "5".to_string(),
            "SINE(0 1 1k)".to_string(),
        ];
        assert_eq!(
            spec_source(&dca, &p, 1).unwrap(),
            SourceSpec {
                value: 5.0,
                ac: None
            }
        );
        // AC parses alongside the function (ignored in .op).
        let sfa = [
            "SINE(0 1 1k 0 0 90)".to_string(),
            "AC".to_string(),
            "10".to_string(),
        ];
        assert_eq!(
            spec_source(&sfa, &p, 1).unwrap(),
            SourceSpec {
                value: 1.0,
                ac: Some(10.0)
            }
        );
        // SFFM/AM at t=0 with Td missing/0 -> 0 (vsrcload.c:284-287).
        let sffm = ["SFFM(0 1 1k 90 1k)".to_string()];
        assert_eq!(
            spec_source(&sffm, &p, 1).unwrap(),
            SourceSpec {
                value: 0.0,
                ac: None
            }
        );
    }

    #[test]
    fn func_source_errors() {
        let p = no_params();
        // A bare value next to a function is ambiguous; duplicate DC/AC and
        // two functions are errors (docs: grammar).
        let e = spec_source(&["5".into(), "PULSE(0 5 1n 1n 1n 1 1)".into()], &p, 2).unwrap_err();
        assert_eq!(
            e.message,
            "invalid source value: '5 PULSE(0 5 1n 1n 1n 1 1)' (expected '<v>', 'DC <v> [AC <v>]', or '<v> AC <v>')"
        );
        assert_eq!(e.line, Some(2));
        assert!(spec_source(
            &[
                "DC".into(),
                "5".into(),
                "AC".into(),
                "1".into(),
                "DC".into(),
                "6".into()
            ],
            &p,
            1
        )
        .is_err());
        assert!(spec_source(&["PULSE(0 5)".into(), "SINE(0 1 1k)".into()], &p, 1).is_err());

        // Unknown function / too few arguments, quoted as written.
        let e = spec_source(&["TRNOISE(0 1 1k)".into()], &p, 3).unwrap_err();
        assert_eq!(e.message, "unknown source function 'TRNOISE'");
        assert_eq!(e.line, Some(3));
        let e = spec_source(&["pulse(1)".into()], &p, 3).unwrap_err();
        assert_eq!(
            e.message,
            "source function 'pulse' requires at least 2 arguments"
        );
        assert_eq!(e.line, Some(3));

        // Unbalanced parens: unterminated `(` and a stray `)`.
        let e = spec_source(&["PULSE(0".into(), "5".into()], &p, 4).unwrap_err();
        assert_eq!(
            e.message,
            "unbalanced parentheses in source value 'PULSE(0 5'"
        );
        assert_eq!(e.line, Some(4));
        let e = spec_source(&["5)".into()], &p, 4).unwrap_err();
        assert_eq!(e.message, "unbalanced parentheses in source value '5)'");
        assert_eq!(e.line, Some(4));
    }

    #[test]
    fn multiplier_token() {
        assert!(is_multiplier("m=2"));
        assert!(is_multiplier("M=3"));
        assert!(!is_multiplier("5m"));
        assert!(!is_multiplier("5"));
        // R12: multi-byte characters must not panic the prefix check —
        // `µ` (U+00B5) starts at byte 1, so `token[..2]` is not a char
        // boundary for "1µ".
        assert!(!is_multiplier("1µ"));
        assert!(!is_multiplier("µ2"));
        assert!(is_multiplier("m=µ"));
        assert!(!is_multiplier("mµ"));
        assert!(!is_multiplier("m"));
    }

    #[test]
    fn value_expression_token() {
        assert!(value_expression_start("VALUE={x}"));
        assert!(value_expression_start("value=1"));
        assert!(value_expression_start("Value={a+b}"));
        assert!(!value_expression_start("value"));
        assert!(!value_expression_start("valu"));
        assert!(!value_expression_start("1value={x}"));
        // R12: `VALUE=µ` still matches the prefix (the expression body
        // fails later, not the check), and no panic when a multi-byte
        // character straddles byte 6 (`µ` occupies bytes 5–6 of `valueµx`).
        assert!(value_expression_start("value=µ"));
        assert!(!value_expression_start("valueµx"));
    }

    fn tokens_of(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn param_line_valid_forms() {
        let mut p = HashMap::new();
        parse_param_line(&tokens_of("Rv=1k Cx=10n"), 2, &mut p).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p["Rv"], 1e3);
        assert_eq!(p["Cx"], 10e-9);

        // `;`-separated pairs (the `;` may be its own token or glued).
        let mut p = HashMap::new();
        parse_param_line(&tokens_of("a=1 ; b=2 ; c=3"), 2, &mut p).unwrap();
        assert_eq!(p.len(), 3);
        assert_eq!(p["b"], 2.0);
        let mut p = HashMap::new();
        parse_param_line(&["a=1;b=2;c=3".to_string()], 2, &mut p).unwrap();
        assert_eq!(p.len(), 3);
        assert_eq!(p["c"], 3.0);

        // Detached form: `name = value`.
        let mut p = HashMap::new();
        parse_param_line(&tokens_of("a = 5"), 2, &mut p).unwrap();
        assert_eq!(p["a"], 5.0);

        // Last definition wins (silent redefinition, C-faithful).
        let mut p = HashMap::new();
        parse_param_line(&tokens_of("a=1 a=2"), 2, &mut p).unwrap();
        assert_eq!(p["a"], 2.0);
    }

    #[test]
    fn param_line_errors() {
        let mut p = HashMap::new();
        // Malformed (no value): the whole line, quoted with the keyword.
        let e = parse_param_line(&tokens_of("Rv"), 3, &mut p).unwrap_err();
        assert_eq!(e.message, "invalid .param line: '.param Rv'");
        assert_eq!(e.line, Some(3));

        // Bad parameter name (digit start).
        let e = parse_param_line(&tokens_of("1Rv=5"), 3, &mut p).unwrap_err();
        assert_eq!(e.message, "invalid parameter name '1Rv'");
        assert_eq!(e.line, Some(3));

        // Bad value.
        let e = parse_param_line(&tokens_of("Rv=abc"), 3, &mut p).unwrap_err();
        assert_eq!(e.message, "invalid value 'abc'");
        assert_eq!(e.line, Some(3));

        // Empty line.
        let e = parse_param_line(&[], 3, &mut p).unwrap_err();
        assert_eq!(e.message, "invalid .param line: '.param'");
        assert_eq!(e.line, Some(3));

        // Nothing was inserted on the failed lines.
        assert!(p.is_empty());
    }
}
