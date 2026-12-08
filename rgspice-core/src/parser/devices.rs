use std::collections::HashSet;

use crate::error::{Error, Result};
use crate::expression;
use crate::netlist::{
    Bjt, BjtModel, Cccs, Circuit, Cvcs, Device, Diode, Element, ElementKind, ExpressionSource,
    Jfet, Model, ModelDef, Mutual, NodeRef, Switch, Vccs, Vvcs,
};

use super::{
    classify, flag_value, is_multiplier,
    models::{BJT_INST_RULE4, DIODE_INST_RULE4, JFET_INST_RULE4, SWITCH_INST_RULE4},
    node,
    params::fold_expression_params,
    rejoin,
    sources::spec_source,
    split_token, starts_with_prefix_ignore_ascii_case, DevicePrefix, LineKind, ParamContext,
    Statement, Tokens,
};

/// Handle one device line.
pub(crate) fn device(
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
pub(crate) fn value_expression_start(token: &str) -> bool {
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
