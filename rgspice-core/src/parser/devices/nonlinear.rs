//! The nonlinear device lines: diode (S2), BJT (S2), JFET (R8) and
//! voltage-controlled switch (S2), with the instance-parameter loops
//! (rules 2–5).

use crate::error::{Error, Result};
use crate::netlist::{
    Bjt, BjtModel, Circuit, Device, Diode, Jfet, Model, ModelDef, NodeRef, Switch,
};
use crate::parser::models::{BJT_INST_RULE4, DIODE_INST_RULE4, JFET_INST_RULE4, SWITCH_INST_RULE4};
use crate::parser::{
    flag_value, node, rejoin, split_token, LineKind, ParamContext, Statement, Tokens,
};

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
pub(super) fn device_diode(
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
pub(super) fn device_bjt(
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
pub(super) fn device_jfet(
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
pub(super) fn device_switch(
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
