//! Netlist parsing. The grammar is normative in
//! `docs/netlist-subset.md`; device semantics are C-verified against
//! `ngspice-ngspice/`.

use std::collections::{HashMap, HashSet};

use crate::error::{Error, Result};
use crate::netlist::{Circuit, ElementKind, Model, NodeRef, TranSpec};
use crate::options;
use crate::value::{brace_param, is_param_name, value_with_params};

use devices::device;
use includes::splice_includes;
use models::{is_valid_model_name, parse_model};
use params::{finalize_params, param_line_entries, ParamEntry};
use postpass::{resolve_controls, resolve_mutual};
use subcircuits::{collect_subckts, param_ctx_for, Expander, FlatStatement};

mod devices;
mod includes;
mod models;
mod params;
mod postpass;
mod sources;
mod subcircuits;

#[cfg(test)]
mod tests;

/// The maximum number of errors kept in collect mode (see
/// `netlist-subset.md`): the first 50 distinct
/// errors; later ones are dropped (parsing continues).
const MAX_COLLECTED_ERRORS: usize = 50;

/// Error handling of one `parse_impl` run (see `netlist-subset.md`,
/// multi-error collection). Fail-fast mode (`collect == false`)
/// hands the first error back to the caller, exactly like the `?`
/// operator did before; collect mode records every error — deduplicated
/// by `(message, line)`, capped at `MAX_COLLECTED_ERRORS` — and lets the
/// caller recover (skip the offending line/instance) and continue.
pub(crate) struct Collector {
    collect: bool,
    errors: Vec<Error>,
}

impl Collector {
    /// The fail-fast collector (the unchanged default of `parse`).
    pub(crate) fn fail_fast() -> Self {
        Self {
            collect: false,
            errors: Vec::new(),
        }
    }

    /// The collecting collector of `parse_collect`.
    pub(crate) fn collecting() -> Self {
        Self {
            collect: true,
            errors: Vec::new(),
        }
    }

    /// Handle one parse error. Fail-fast: `Some(e)` — the caller returns
    /// it. Collect mode: the error is recorded (unless an identical
    /// `(message, line)` pair or the 50-error cap applies) and `None` is
    /// returned — the caller recovers and continues.
    pub(crate) fn handle(&mut self, e: Error) -> Option<Error> {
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
pub(crate) struct Statement {
    first: String,
    rest: Vec<String>,
    line: u32,
}

/// The device prefix (case-insensitive) and the name remainder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DevicePrefix {
    /// A linear element.
    Lin(ElementKind),
    /// A diode.
    Diode,
    /// A BJT.
    Bjt,
    /// A JFET.
    Jfet,
    /// A voltage-controlled switch.
    Switch,
    /// A current-controlled voltage source.
    Cvcs,
    /// A voltage-controlled voltage source.
    Vvcs,
    /// A voltage-controlled current source.
    Vccs,
    /// A current-controlled current source.
    Cccs,
    /// A mutual inductance coupling.
    Mutual,
}

/// A `.model` line collected in pass A (validated in pass 2a).
struct ModelLine {
    name: String,
    rest: Vec<String>,
    line: u32,
    /// The formal-parameter context the line was emitted from by the
    /// subcircuit expander; None for a top-level line.
    ctx: Option<usize>,
}

/// What a dot-statement did.
enum DotKind {
    /// A regular statement (title / op / end).
    Other,
    /// A `.model <name> …` line; the parameters follow the name.
    Model { name: String },
    /// A `.options` line; deferred until the `.param` table is built
    /// (error precedence, see `netlist-subset.md`).
    Options,
    /// A `.param` line; deferred until pass 1 is complete.
    Param,
}

/// The context of the line being parsed (selects the missing-value error).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    Model,
    Device,
}

/// The value-lookup context for one flattened statement: the
/// substitution with the instance's formal values and the valueless-formal
/// check (reported at the `X` line, see `netlist-subset.md`).
pub(crate) struct ParamContext<'a> {
    params: &'a HashMap<String, f64>,
    unvalued: &'a HashSet<String>,
    /// `(subckt, refdes, X line)` for a statement flattened from a body.
    error: Option<(&'a str, &'a str, u32)>,
}

impl<'a> ParamContext<'a> {
    /// A value at a value position: a valueless formal of the enclosing
    /// instance is an error at the `X` line (bare name or `{name}` brace);
    /// otherwise the substitution applies.
    pub(crate) fn value(&self, token: &str, line: u32) -> Result<f64> {
        // The brace check runs first so an unterminated `{` errors
        // before any lookup.
        let name = match brace_param(token, line)? {
            Some(n) if !n.is_empty() => n,
            _ if is_param_name(token) => token,
            _ => "",
        };
        self.check_valueless(name)?;
        value_with_params(token, self.params, line)
    }

    /// The valueless-formal check for a bare name (expression folding):
    /// a valueless formal of the enclosing instance is an error at the `X`
    /// line (see `netlist-subset.md`); any other name (including "") passes,
    /// leaving the lookup to the caller.
    pub(crate) fn check_valueless(&self, name: &str) -> Result<()> {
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

/// Parse a full netlist into a validated `Circuit`.
///
/// Pipeline (faithful to the C pass1/pass2 split): the `.include`/`.inc`/
/// `.lib` lines are spliced at the text level first (see
/// `netlist-subset.md`);
/// the logical lines are then split into the top deck and the `.subckt`
/// definitions;
/// the top-level `.param` table (last definition wins; expression values
/// resolved to a fixed point) is built, then the top-level `.options`
/// lines are applied — both before any value is parsed (error
/// precedence). The `X` instances are then expanded
/// (flattened) into a plain deck; pass A collects the `.model` lines
/// (in flattened-deck order, with their parameter context) and the body
/// `.options` lines, pass 2a resolves every model and pass 2b the device
/// lines. A final post-pass checks the controlled sources (`H`/`E`
/// shorted, `H`/`F` control lookup).
pub fn parse(input: &str) -> Result<Circuit> {
    parse_impl(input, &mut Collector::fail_fast())
}

/// Multi-error collection at the parse level (see
/// `netlist-subset.md`): like [`parse`], but every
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
/// aborts, exactly like `?` did) or collect mode (every error is
/// recorded via [`Collector`] and the offending line/instance is skipped).
fn parse_impl(input: &str, collector: &mut Collector) -> Result<Circuit> {
    let mut circuit = Circuit::default();

    // The text-level include splice runs before everything else, so an
    // include error precedes any parse error.
    let input = splice_includes(input, collector)?;

    // The structural subcircuit pass runs first (a subcircuit error
    // precedes every other error, see `netlist-subset.md`).
    let lines = logical_lines(&input, collector)?;
    let (top, subs) = collect_subckts(lines, collector)?;

    // The top-level `.param` lines are collected (deck order,
    // last definition wins) and resolved to a fixed point, then the
    // top-level `.options` lines are applied (deck order) — before any
    // value is parsed (error precedence).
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
        if let Err(e) = options::apply_opts(
            &stmt.rest,
            &mut circuit.options,
            stmt.line,
            &params,
            &mut circuit.warnings,
        ) {
            match collector.handle(e) {
                Some(e) => return Err(e),
                None => continue,
            }
        }
    }

    // Expand the `X` instances (deck order) into the flattened deck.
    let global_bjt_models: HashSet<String> = top
        .iter()
        .filter(|stmt| stmt.first.eq_ignore_ascii_case(".model") && stmt.rest.len() >= 2)
        // Case-insensitive like the `.model` type dispatch.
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
            let param_ctx = param_ctx_for(fs.ctx, &deck.ctxs, &params);
            let kind = match dot_statement(&mut circuit, stmt, &param_ctx) {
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
    // edge, see `netlist-subset.md`).
    for stmt in &body_option_stmts {
        if let Err(e) = options::apply_opts(
            &stmt.rest,
            &mut circuit.options,
            stmt.line,
            &params,
            &mut circuit.warnings,
        ) {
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
    // name stays reserved in `seen` (documented edge, see
    // `netlist-subset.md`).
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
    // The expanded `X` instances (chain + pins), in expansion order.
    circuit.instances = deck.instances;

    // Post-pass: shorted `H`/`E` checks and the `H`/`F`
    // control-source resolution (forward references are valid).
    resolve_controls(&mut circuit, &device_lines, collector)?;
    // Post-pass: `K` reference validation (forward references valid).
    resolve_mutual(&circuit, &device_lines, collector)?;
    // Post-pass: `.ic` node existence (only meaningful with `.tran`; an
    // `.op`-only deck accepts and ignores the `.ic`).
    resolve_ics(&mut circuit);
    Ok(circuit)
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
/// drop the title line (the first line unless it is a dot-statement —
/// LTspice/ngspice convention), and stop after `.end` (the rest of the
/// input is ignored). `collector` is the active error collector: fail-fast
/// aborts on the first problem, collect records it and skips the offending
/// line.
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
        // The first line of the deck is the title (LTspice/ngspice
        // convention, ngspice `inpcom.c` "skip title line"): unless it is a
        // dot-statement it is never parsed as a device. A dot-first deck
        // keeps working (lenient rgspice extension — LTspice would drop the
        // analysis instead).
        if i == 0 && !t.starts_with('.') {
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

/// Handle one dot-statement. `param_ctx` enables the `.param`/unit value
/// substitution of the `.tran`/`.ic` arguments (the other statements carry
/// no value tokens).
fn dot_statement(
    circuit: &mut Circuit,
    stmt: &Statement,
    param_ctx: &ParamContext,
) -> Result<DotKind> {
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
                    "unsupported arguments to '.op' (not yet implemented)",
                    stmt.line,
                ));
            }
            if circuit.tran.is_some() {
                return Err(Error::at(
                    "'.op' and '.tran' are mutually exclusive (one analysis per netlist)",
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
        ".tran" => {
            if circuit.has_op {
                return Err(Error::at(
                    "'.op' and '.tran' are mutually exclusive (one analysis per netlist)",
                    stmt.line,
                ));
            }
            if circuit.tran.is_some() {
                return Err(Error::at(".tran given more than once", stmt.line));
            }
            // Scan the tokens: `uic` (any case, any position — divergence D3)
            // sets the flag; otherwise a numeric argument (full value grammar,
            // incl. units and `.param`); anything else is an unknown-parameter
            // error (D3: hard error, where C warns and ignores).
            let mut nums: Vec<f64> = Vec::new();
            let mut uic = false;
            for tok in &stmt.rest {
                if tok.eq_ignore_ascii_case("uic") {
                    uic = true;
                } else if let Ok(v) = param_ctx.value(tok, stmt.line) {
                    nums.push(v);
                } else {
                    return Err(Error::at(
                        format!("unknown parameter '{tok}' on '.tran'"),
                        stmt.line,
                    ));
                }
            }
            if nums.len() < 2 {
                return Err(Error::at(
                    "'.tran' requires at least two arguments (Tstep Tstop)",
                    stmt.line,
                ));
            }
            let (tstep, tstop) = (nums[0], nums[1]);
            if tstep < 0.0 {
                return Err(Error::at(
                    "TSTEP is invalid, must be greater than zero.",
                    stmt.line,
                ));
            }
            if tstop <= 0.0 {
                return Err(Error::at(
                    "TSTOP is invalid, must be greater than zero.",
                    stmt.line,
                ));
            }
            // `Tstep = 0` is accepted as „not specified" (LTspice compat,
            // divergence D10): substitute the internal default `Tstop/1000`.
            let tstep = if tstep == 0.0 { tstop / 1000.0 } else { tstep };
            let tstart = if nums.len() > 2 { nums[2] } else { 0.0 };
            if tstart >= tstop {
                return Err(Error::at(
                    "TSTART is invalid, must be less than TSTOP.",
                    stmt.line,
                ));
            }
            // Tmax: any value accepted (no validation); `<= 0` derives it from
            // tstep/tstop in the driver.
            let tmax = if nums.len() > 3 { nums[3] } else { 0.0 };
            circuit.tran = Some(TranSpec {
                tstep,
                tstop,
                tstart,
                tmax,
                uic,
                line: stmt.line,
            });
            Ok(DotKind::Other)
        }
        ".ic" => {
            // `V(<node>) = <value>` pairs (several per line), collected in deck
            // order. The node-existence check runs after Pass 2b
            // (`resolve_ics`); `.ic` without `.tran` is accepted and ignored.
            let rest = &stmt.rest;
            let mut i = 0;
            while i < rest.len() {
                let invalid = || {
                    Error::at(
                        "invalid '.ic' entry (expected 'V(<node>) = <value>')",
                        stmt.line,
                    )
                };
                if rest.len() - i < 3 {
                    return Err(invalid());
                }
                let Some(node) = ic_node(&rest[i]) else {
                    return Err(invalid());
                };
                if rest[i + 1] != "=" {
                    return Err(invalid());
                }
                let value = param_ctx.value(&rest[i + 2], stmt.line)?;
                circuit.ics.push((node, value));
                i += 3;
            }
            Ok(DotKind::Other)
        }
        ".options" => Ok(DotKind::Options), // deferred: needs the `.param` table
        ".param" => Ok(DotKind::Param),     // deferred: built after pass 1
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

/// Re-join a line the way the error message quotes it.
fn rejoin(name: &str, rest: &[String]) -> String {
    [vec![name.to_string()], rest.to_vec()].concat().join(" ")
}

/// True if `token` starts with the ASCII prefix `prefix`, case-insensitively.
/// Char-boundary safe: unlike `&token[..prefix.len()]`, tokens whose prefix
/// region ends inside a multi-byte character (e. g. `1µ`) do not panic.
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

/// The device prefix (case-insensitive) and the name remainder. The name
/// part may contain `.` (flattened instance chains, e.g.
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

/// Extract the node name of an `.ic` `V(<node>)` token: the token must be
/// `V(...)` / `v(...)` with a non-empty node and a closing `)`. `None` for
/// any other token (an invalid `.ic` entry). Node names are ASCII, so the
/// byte slicing is char-boundary safe.
fn ic_node(token: &str) -> Option<String> {
    let bytes = token.as_bytes();
    if bytes.len() < 4 || bytes[1] != b'(' || bytes[bytes.len() - 1] != b')' {
        return None;
    }
    if !matches!(bytes[0], b'V' | b'v') {
        return None;
    }
    Some(token[2..token.len() - 1].to_string())
}

/// Post-pass: `.ic` node existence (docs "S3 — `.ic` initial conditions").
/// With `.tran` present, an ic on a node no device references (and that is
/// not the reference node `0`/`gnd`) is dropped with a warning; without
/// `.tran` the `.ic` is accepted and ignored (no check, no warning). C:
/// `inppas3.c:143-147`.
fn resolve_ics(circuit: &mut Circuit) {
    if circuit.tran.is_none() || circuit.ics.is_empty() {
        return;
    }
    let mut existing: HashSet<String> = HashSet::new();
    for d in &circuit.devices {
        for n in d.terminals() {
            if let NodeRef::Named(name) = n {
                existing.insert(name);
            }
        }
    }
    let ics = std::mem::take(&mut circuit.ics);
    let mut kept: Vec<(String, f64)> = Vec::with_capacity(ics.len());
    for (node, value) in ics {
        if node == "0" || node == "gnd" || existing.contains(&node) {
            kept.push((node, value));
        } else {
            circuit
                .warnings
                .push(format!("IC on non-existent node '{node}', ignored"));
        }
    }
    circuit.ics = kept;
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
    /// The value-lookup context (`.param` substitution; the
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
    /// next token, with `.param` bare-name substitution. A missing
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
/// allowed, `.param` substitution) and discarded; the flag is set.
fn flag_value(inline: Option<&str>, param_ctx: &ParamContext, line: u32) -> Result<()> {
    if let Some(v) = inline {
        param_ctx.value(v, line)?;
    }
    Ok(())
}

/// The missing-value error for the kind of line being parsed.
fn missing_value_err(kind: LineKind, line_str: &str, line: u32) -> Error {
    let msg = match kind {
        LineKind::Model => format!("not a valid model line: '{line_str}'"),
        LineKind::Device => format!("not a valid device line: '{line_str}'"),
    };
    Error::at(msg, line)
}

/// The empty valueless-formal set (top-level statements); lazily built
/// because `HashSet::new` is not const.
fn empty_set() -> &'static HashSet<String> {
    static SET: std::sync::OnceLock<HashSet<String>> = std::sync::OnceLock::new();
    SET.get_or_init(HashSet::new)
}
