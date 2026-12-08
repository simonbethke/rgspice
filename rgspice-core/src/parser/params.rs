use std::collections::{HashMap, HashSet};

use crate::error::{Error, Result};
use crate::expression;
use crate::value::{brace_param, is_param_name, value_with_params};

use super::{rejoin, split_token, Collector, ParamContext, Statement};

/// Parse the `name=value` pairs of a `.param`-grammar line (simple form,
/// T1a): the pairs separated by whitespace and/or `;` (the detached form
/// `name = value` is accepted), as `(name, raw value token)`. The value is
/// returned un-parsed so the caller picks the substitution context (T1b).
pub(crate) fn param_pairs(rest: &[String], line: u32) -> Result<Vec<(String, String)>> {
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
pub(crate) enum ParamEntry {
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
pub(crate) fn param_line_entries(stmt: &Statement) -> Vec<ParamEntry> {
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
pub(crate) fn finalize_params(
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
pub(crate) fn param_value(raw: &str, scope: &HashMap<String, f64>, line: u32) -> Result<f64> {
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
pub(crate) fn parametric_cycle_error(items: &[(String, String, u32)]) -> Option<Error> {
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
pub(crate) fn resolve_items(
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

/// Replace parameter references in a parsed expression with constants
/// (R3 contract: scope-resolved at parse time, so evaluation needs
/// voltages only). The lookup mirrors `ParamContext::value`: a valueless formal of
/// the enclosing instance errors at the `X` line first; otherwise the
/// name must exist in the current scope — a miss falls back to the
/// built-in parameters (`expression::builtin_param`, docs "R6 — built-in
/// expression parameters") — else `unknown parameter '<p>' in expression`.
/// Parameter names are matched case-sensitively (the `pi`/`e` constants
/// were already folded in `expression::parser::Parser::atom`).
pub(crate) fn fold_expression_params(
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
