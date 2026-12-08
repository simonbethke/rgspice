//! The controlled-source device lines: `H`/`F` (ccvs/cccs, T1a) and
//! `E`/`G` (vcvs/vccs, T1a) including the R3 `VALUE={expr}` behavioral
//! form.

use crate::error::{Error, Result};
use crate::expression;
use crate::netlist::{Cccs, Circuit, Cvcs, Device, ExpressionSource, Vccs, Vvcs};
use crate::parser::params::fold_expression_params;
use crate::parser::{node, rejoin, ParamContext, Statement};

use super::value_expression_start;

/// Handle one `H` (ccvs) line: `Hn n+ n- cbr gain` (T1a). The control
/// source `cbr` is resolved in the `resolve_controls` post-pass.
pub(super) fn device_cvcs(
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

/// Handle one `E` (vcvs) line: `En n+ n- cpos cneg gain` (T1a) or
/// `En n+ n- VALUE={expr}` (R3).
pub(super) fn device_vvcs(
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
pub(super) fn device_vccs(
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
pub(super) fn device_cccs(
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
