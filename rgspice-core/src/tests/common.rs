//! Shared test helpers for the domain modules.

use crate::netlist::{
    Bjt, BjtModel, Circuit, Device, Diode, DiodeModel, Jfet, ModelDef, Switch, SwitchModel,
};
use crate::parser;
use crate::{simulate, Error, SimulationResult};

/// Relative/absolute mixed comparison with a 1e-9 band — ample for an exact
/// linear solve (LU error is ~1e-15).
pub(super) fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * (1.0 + a.abs().max(b.abs()))
}

/// Value of waveform `name` (panic message includes the name on failure).
pub(super) fn waveform_value(r: &SimulationResult, name: &str) -> f64 {
    r.waveforms
        .iter()
        .find(|waveform| waveform.name == name)
        .map(|waveform| waveform.points[0])
        .unwrap_or_else(|| {
            panic!(
                "waveform '{name}' missing (have {:?})",
                r.waveforms
                    .iter()
                    .map(|waveform| &waveform.name)
                    .collect::<Vec<_>>()
            )
        })
}

/// Panic message that includes both message and line for debugging.
pub(super) fn detail(e: &Error) -> String {
    format!("message={} line={:?}", e.message, e.line)
}

pub(super) fn expect_err(input: &str, msg: &str, line: Option<u32>) {
    let e = simulate(input).expect_err(&detail(&simulate(input).unwrap_err()));
    let d = detail(&e);
    assert_eq!(e.message, msg, "{}", d);
    assert_eq!(e.line, line, "{}", d);
}

pub(super) fn parsed(input: &str) -> Circuit {
    parser::parse(input).unwrap_or_else(|e| panic!("parse failed: {}", detail(&e)))
}

pub(super) fn expect_parse_err(input: &str, msg: &str, line: Option<u32>) {
    let e = parser::parse(input).unwrap_err();
    let d = detail(&e);
    assert_eq!(e.message, msg, "{}", d);
    assert_eq!(e.line, line, "{}", d);
}

pub(super) fn diode_of<'a>(circuit: &'a Circuit, name: &str) -> &'a Diode {
    match circuit.devices.iter().find(|d| d.name() == name) {
        Some(Device::Diode(d)) => d,
        Some(other) => panic!("device '{name}' is not a diode: {other:?}"),
        None => panic!("device '{name}' not found"),
    }
}

pub(super) fn bjt_of<'a>(circuit: &'a Circuit, name: &str) -> &'a Bjt {
    match circuit.devices.iter().find(|d| d.name() == name) {
        Some(Device::Bjt(b)) => b,
        Some(other) => panic!("device '{name}' is not a bjt: {other:?}"),
        None => panic!("device '{name}' not found"),
    }
}

pub(super) fn jfet_of<'a>(circuit: &'a Circuit, name: &str) -> &'a Jfet {
    match circuit.devices.iter().find(|d| d.name() == name) {
        Some(Device::Jfet(j)) => j,
        Some(other) => panic!("device '{name}' is not a jfet: {other:?}"),
        None => panic!("device '{name}' not found"),
    }
}

pub(super) fn switch_of<'a>(circuit: &'a Circuit, name: &str) -> &'a Switch {
    match circuit.devices.iter().find(|d| d.name() == name) {
        Some(Device::Switch(s)) => s,
        Some(other) => panic!("device '{name}' is not a switch: {other:?}"),
        None => panic!("device '{name}' not found"),
    }
}

pub(super) fn diode_model_of<'a>(circuit: &'a Circuit, name: &str) -> &'a DiodeModel {
    match circuit.models.iter().find(|m| m.name == name) {
        Some(m) => match &m.def {
            ModelDef::Diode(d) => d,
            other => panic!("model '{name}' is not a diode model: {other:?}"),
        },
        None => panic!("model '{name}' not found"),
    }
}

pub(super) fn bjt_model_of<'a>(circuit: &'a Circuit, name: &str) -> &'a BjtModel {
    match circuit.models.iter().find(|m| m.name == name) {
        Some(m) => match &m.def {
            ModelDef::Bjt(b) => b,
            other => panic!("model '{name}' is not a bjt model: {other:?}"),
        },
        None => panic!("model '{name}' not found"),
    }
}

pub(super) fn switch_model_of<'a>(circuit: &'a Circuit, name: &str) -> &'a SwitchModel {
    match circuit.models.iter().find(|m| m.name == name) {
        Some(m) => match &m.def {
            ModelDef::Switch(s) => s,
            other => panic!("model '{name}' is not a switch model: {other:?}"),
        },
        None => panic!("model '{name}' not found"),
    }
}

/// Join netlist lines — keeps the multi-line T1b netlists readable.
pub(super) fn nl(lines: &[&str]) -> String {
    lines.join("\n")
}

/// Assert a collected-error list: exact length, then each `(message, line)`
/// pair in order (the list is sorted by deck line, `None` first).
pub(super) fn expect_collect_errs(errs: &[Error], expected: &[(&str, Option<u32>)]) {
    assert_eq!(
        errs.len(),
        expected.len(),
        "got {:?}, want {} error(s)",
        errs.iter()
            .map(|e| (&e.message, e.line))
            .collect::<Vec<_>>(),
        expected.len()
    );
    for (e, (msg, line)) in errs.iter().zip(expected) {
        let d = detail(e);
        assert_eq!(e.message, *msg, "{d}");
        assert_eq!(e.line, *line, "{d}");
    }
}
