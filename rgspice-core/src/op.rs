//! The `.op` driver: parse, check, solve, report (stages S1–S2; the
//! nonlinear S2 path solves diodes, BJTs, JFETs and switches).

use crate::error::{Error, Result};
use crate::lu;
use crate::mna;
use crate::netlist::{Circuit, Device, ElementKind, NodeRef};
use crate::nlin;
use crate::parser;

/// One named waveform. For `.op`, `points` is `[0.0]` with the single value.
#[derive(Debug, Clone, PartialEq)]
pub struct Waveform {
    /// Display name, e.g. `v(2)` or `i(R1)`.
    pub name: String,
    /// Sample values (`.op`: one sample at `points[0] == 0.0`).
    pub points: Vec<f64>,
}

/// Result of a simulation.
#[derive(Debug, Clone, PartialEq)]
pub struct SimulationResult {
    /// The `.title` text, if present.
    pub title: Option<String>,
    /// Node voltages first (first-appearance order, including `v(0)` = 0),
    /// then device currents (netlist order).
    pub waveforms: Vec<Waveform>,
    /// Warnings; empty in stage S1, from S2: diode `m <= 0`, BJT
    /// `is <= 0`, JFET `fc > 0.95` (clamp).
    pub warnings: Vec<String>,
}

/// Simulate a netlist (S1: linear `.op` direct path; S2: diodes, BJTs,
/// JFETs and switches via the nonlinear solver).
pub fn simulate(input: &str) -> Result<SimulationResult> {
    let circuit = parser::parse(input)?;
    solve(&circuit)
}

/// Simulate a netlist with R10 multi-error collection (docs "R10 —
/// Multi-error collection at the parse level"): every parse error is
/// collected instead of the first one aborting. On a parse error the
/// returned `Vec` holds all collected errors (deck-line order,
/// deduplicated by `(message, line)`, capped at 50) and no partial
/// circuit is exposed; solver errors stay single-error (`Vec` of one
/// element, as from [`simulate`]).
pub fn simulate_collect(input: &str) -> std::result::Result<SimulationResult, Vec<Error>> {
    let circuit = parser::parse_collect(input)?;
    solve(&circuit).map_err(|e| vec![e])
}

/// The post-parse pipeline shared by [`simulate`] and [`simulate_collect`]:
/// the `.op`/reference checks, the solve (S1 direct or S2 nonlinear), and
/// the waveform report. Crate-visible for the R18 bench harness.
pub(crate) fn solve(circuit: &Circuit) -> Result<SimulationResult> {
    if !circuit.has_op {
        return Err(Error::new(
            "no analysis specified — stage S1 supports only '.op'",
        ));
    }
    if !has_reference(circuit) {
        return Err(Error::new("circuit has no reference node '0' (or 'gnd')"));
    }

    // S2: any diode, BJT, JFET or switch routes to the nonlinear solver;
    // R3 expression sources route there too (they need the Newton
    // iteration); a nonlinear-device-free circuit keeps the exact
    // one-step S1 direct path.
    let (
        node_names,
        x,
        diode_currents,
        bjt_currents,
        jfet_currents,
        switch_currents,
        expr_currents,
        solver_warnings,
    ) = if circuit.devices.iter().any(|d| {
        matches!(
            d,
            Device::Diode(_)
                | Device::Bjt(_)
                | Device::Jfet(_)
                | Device::Switch(_)
                | Device::Expr(_)
        )
    }) {
        let s = nlin::solve(circuit)?;
        (
            s.node_names,
            s.x,
            Some(s.diode_currents),
            Some(s.bjt_currents),
            Some(s.jfet_currents),
            Some(s.switch_currents),
            Some(s.expr_currents),
            s.warnings,
        )
    } else {
        let sys = mna::assemble(circuit);
        let x = lu::solve(sys.a, sys.b, circuit.options.pivtol)?;
        (sys.node_names, x, None, None, None, None, None, Vec::new())
    };

    // All nodes in first-appearance order (over all device terminals),
    // ground included and reported as `0` (docs: "v(<node>) ... including
    // the reference, reported as v(0) = 0.0").
    let mut all_nodes: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for d in &circuit.devices {
        for n in d.terminals() {
            let name: String = match n {
                NodeRef::Ground => "0".to_string(),
                NodeRef::Named(s) => s,
            };
            if seen.insert(name.clone()) {
                all_nodes.push(name);
            }
        }
    }

    let name_idx: std::collections::HashMap<&str, usize> = node_names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i))
        .collect();
    let v_of = |name: &str| -> f64 {
        if name == "0" {
            return 0.0;
        }
        x[name_idx[name]]
    };

    let mut waves = Vec::new();
    for name in &all_nodes {
        waves.push(Waveform {
            name: format!("v({name})"),
            points: vec![v_of(name)],
        });
    }

    // Device currents (netlist order). Diodes report the solver's `cd`,
    // BJTs `m·cc`, switches `g·(v(n+) − v(n−))`, R3 expression sources
    // their `expr_currents` entry. The branch-current slots (L/V, the T1a
    // `H`/`E` controlled voltage sources and the R3 `E`-expression
    // sources, netlist order) are counted from the end of the solution:
    // branch rows are the last rows in both the S1 and the S2
    // full-system layout (prime nodes, when present, sit between the node
    // rows and the branch rows).
    let n_branches = circuit.devices.iter().filter(|d| d.has_branch()).count();
    let mut slot = x.len() - n_branches;
    let mut slot_of: Vec<Option<usize>> = Vec::with_capacity(circuit.devices.len());
    for d in &circuit.devices {
        if d.has_branch() {
            slot_of.push(Some(slot));
            slot += 1;
        } else {
            slot_of.push(None);
        }
    }
    let branch = |i: usize| -> f64 {
        slot_of
            .get(i)
            .and_then(Option::as_ref)
            .and_then(|&s| x.get(s))
            .copied()
            .unwrap_or(0.0)
    };
    let mut dio_idx = 0usize;
    let mut bjt_idx = 0usize;
    let mut jf_idx = 0usize;
    let mut sw_idx = 0usize;
    let mut expr_idx = 0usize;
    for (di, d) in circuit.devices.iter().enumerate() {
        let value = match d {
            Device::Lin(el) => {
                let i = |n: &NodeRef| -> f64 {
                    match n {
                        NodeRef::Ground => 0.0,
                        NodeRef::Named(name) => x[name_idx[name.as_str()]],
                    }
                };
                match el.kind {
                    ElementKind::R => (i(&el.node_a) - i(&el.node_b)) / el.value,
                    ElementKind::C => 0.0, // open circuit in .op
                    ElementKind::L | ElementKind::V => {
                        // Branch current is a free unknown; positive a->b.
                        branch(di)
                    }
                    ElementKind::I => el.value,
                }
            }
            Device::Cvcs(_) | Device::Vvcs(_) => {
                // The controlled voltage-source branch current; positive
                // n+ -> n- (T1a, docs "T1a — reported currents").
                branch(di)
            }
            Device::Vccs(g) => {
                // i = gain*(v(cp) - v(cn)) (vccsload.c:34-37).
                let cp = match &g.node_ctrl_pos {
                    NodeRef::Ground => 0.0,
                    NodeRef::Named(name) => x[name_idx[name.as_str()]],
                };
                let cn = match &g.node_ctrl_neg {
                    NodeRef::Ground => 0.0,
                    NodeRef::Named(name) => x[name_idx[name.as_str()]],
                };
                g.gain * (cp - cn)
            }
            Device::Cccs(f) => {
                // i = gain*i(cbr) (cccsload.c:35-36).
                f.gain * branch(f.control_idx)
            }
            Device::Diode(_) => {
                let v = diode_currents
                    .as_ref()
                    .and_then(|c| c.get(dio_idx))
                    .copied()
                    .unwrap_or(0.0);
                dio_idx += 1;
                v
            }
            Device::Bjt(_) => {
                let v = bjt_currents
                    .as_ref()
                    .and_then(|c| c.get(bjt_idx))
                    .copied()
                    .unwrap_or(0.0);
                bjt_idx += 1;
                v
            }
            Device::Jfet(_) => {
                let v = jfet_currents
                    .as_ref()
                    .and_then(|c| c.get(jf_idx))
                    .copied()
                    .unwrap_or(0.0);
                jf_idx += 1;
                v
            }
            Device::Switch(_) => {
                let v = switch_currents
                    .as_ref()
                    .and_then(|c| c.get(sw_idx))
                    .copied()
                    .unwrap_or(0.0);
                sw_idx += 1;
                v
            }
            Device::Expr(_) => {
                // R3: E sources report the branch current (positive
                // n+ → n−), G sources the expression value — both taken
                // from the final solution (`expr_currents`).
                let v = expr_currents
                    .as_ref()
                    .and_then(|c| c.get(expr_idx))
                    .copied()
                    .unwrap_or(0.0);
                expr_idx += 1;
                v
            }
            // R11: a `K` mutual inductance has no terminals and no branch
            // current — no `i(K…)` waveform (C: K devices are not probeable).
            Device::Mutual(_) => continue,
        };
        waves.push(Waveform {
            name: format!("i({})", d.name()),
            points: vec![value],
        });
    }

    let mut warnings = circuit.warnings.clone();
    warnings.extend(solver_warnings);
    Ok(SimulationResult {
        title: circuit.title.clone(),
        waveforms: waves,
        warnings,
    })
}

/// True when at least one device references the ground node.
fn has_reference(c: &Circuit) -> bool {
    c.devices
        .iter()
        .any(|d| d.terminals().iter().any(|n| matches!(n, NodeRef::Ground)))
}
