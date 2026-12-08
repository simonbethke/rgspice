use crate::error::{Error, Result};
use crate::netlist::{Circuit, Device, ElementKind};

use super::Collector;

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
pub(crate) fn resolve_controls(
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
pub(crate) fn resolve_mutual(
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
