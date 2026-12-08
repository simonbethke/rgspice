//! Netlist device-line handling: the [`device`] dispatch over the
//! classified device prefix plus the per-family builders — the linear S1
//! elements (`linear.rs`), the nonlinear S2/R8 devices (`nonlinear.rs`)
//! and the controlled sources (`controlled.rs`). Normative contract:
//! `docs/netlist-subset.md`.

use std::collections::HashSet;

use crate::error::{Error, Result};
use crate::netlist::{Circuit, Model};

use super::{
    classify, starts_with_prefix_ignore_ascii_case, DevicePrefix, ParamContext, Statement,
};

mod controlled;
mod linear;
mod nonlinear;

use controlled::{device_cccs, device_cvcs, device_vccs, device_vvcs};
use linear::{device_lin, device_mutual};
use nonlinear::{device_bjt, device_diode, device_jfet, device_switch};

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

/// True for a `VALUE=` token (R3, LTspice dialect): case-insensitive,
/// and the `=` must follow the keyword immediately.
pub(crate) fn value_expression_start(token: &str) -> bool {
    starts_with_prefix_ignore_ascii_case(token, "value=")
}
