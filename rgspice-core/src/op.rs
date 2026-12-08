//! The `.op` driver: parse, check, solve, report (stages S1–S2; the
//! nonlinear S2 path solves diodes, BJTs, JFETs and switches).

use crate::error::{Error, Result};
use crate::lu;
use crate::mna;
use crate::netlist::{Circuit, Device, ElementKind, NodeRef};
use crate::nonlinear;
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
        expression_currents,
        diode_terminals,
        bjt_terminals,
        jfet_terminals,
        expression_terminals,
        solver_warnings,
    ) = if circuit.devices.iter().any(|d| {
        matches!(
            d,
            Device::Diode(_)
                | Device::Bjt(_)
                | Device::Jfet(_)
                | Device::Switch(_)
                | Device::Expression(_)
        )
    }) {
        let sol = nonlinear::solve(circuit)?;
        (
            sol.node_names,
            sol.x,
            Some(sol.diode_currents),
            Some(sol.bjt_currents),
            Some(sol.jfet_currents),
            Some(sol.switch_currents),
            Some(sol.expression_currents),
            Some(sol.diode_terminals),
            Some(sol.bjt_terminals),
            Some(sol.jfet_terminals),
            Some(sol.expression_terminals),
            sol.warnings,
        )
    } else {
        let sys = mna::assemble(circuit);
        let x = lu::solve(sys.a, sys.b, circuit.options.pivtol)?;
        (
            sys.node_names,
            x,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Vec::new(),
        )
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
    // their `expression_currents` entry. The branch-current slots (L/V, the T1a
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
    let mut expression_idx = 0usize;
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
            Device::Expression(_) => {
                // R3: E sources report the branch current (positive
                // n+ → n−), G sources the expression value — both taken
                // from the final solution (`expression_currents`).
                let v = expression_currents
                    .as_ref()
                    .and_then(|c| c.get(expression_idx))
                    .copied()
                    .unwrap_or(0.0);
                expression_idx += 1;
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

    // R17: the subcircuit pin currents, appended after the device
    // currents (docs "R17 — Subcircuit pin currents"): `i(<chain>:<port>)`
    // per `.SUBCKT` pin (1-based port number), positive into the
    // subcircuit, from the sum of the instance's own internal devices'
    // terminal currents at the pin's net (exact in all cases, LTspice
    // semantics).
    if !circuit.instances.is_empty() {
        // The terminal current per device (in `terminals()` order), the
        // current flowing **into** the device; nonlinear devices read the
        // solver's re-stamped terminal currents (S2), the rest are closed
        // forms of the final solution.
        let mut term_of: Vec<Vec<f64>> = Vec::with_capacity(circuit.devices.len());
        let mut dio_t = 0usize;
        let mut bjt_t = 0usize;
        let mut jf_t = 0usize;
        let mut sw_t = 0usize;
        let mut expr_t = 0usize;
        for (di, d) in circuit.devices.iter().enumerate() {
            let t = match d {
                Device::Lin(el) => {
                    let v = |n: &NodeRef| -> f64 {
                        match n {
                            NodeRef::Ground => 0.0,
                            NodeRef::Named(name) => x[name_idx[name.as_str()]],
                        }
                    };
                    match el.kind {
                        ElementKind::R => {
                            let i = (v(&el.node_a) - v(&el.node_b)) / el.value;
                            vec![i, -i]
                        }
                        ElementKind::C => vec![0.0, 0.0], // open in `.op`
                        ElementKind::L | ElementKind::V => {
                            let i = branch(di);
                            vec![i, -i]
                        }
                        ElementKind::I => vec![-el.value, el.value],
                    }
                }
                Device::Diode(_) => {
                    let t = diode_terminals
                        .as_ref()
                        .and_then(|c| c.get(dio_t))
                        .copied()
                        .unwrap_or([0.0; 2]);
                    dio_t += 1;
                    t.to_vec()
                }
                Device::Bjt(_) => {
                    let t = bjt_terminals
                        .as_ref()
                        .and_then(|c| c.get(bjt_t))
                        .copied()
                        .unwrap_or([0.0; 4]);
                    bjt_t += 1;
                    t.to_vec()
                }
                Device::Jfet(_) => {
                    let t = jfet_terminals
                        .as_ref()
                        .and_then(|c| c.get(jf_t))
                        .copied()
                        .unwrap_or([0.0; 3]);
                    jf_t += 1;
                    t.to_vec()
                }
                Device::Switch(_) => {
                    // The control terminals are never stamped: 0.
                    let i = switch_currents
                        .as_ref()
                        .and_then(|c| c.get(sw_t))
                        .copied()
                        .unwrap_or(0.0);
                    sw_t += 1;
                    vec![i, -i, 0.0, 0.0]
                }
                Device::Cvcs(_) => {
                    let i = branch(di);
                    vec![i, -i]
                }
                Device::Vvcs(_) => {
                    let i = branch(di);
                    vec![i, -i, 0.0, 0.0]
                }
                Device::Vccs(g) => {
                    let cp = match &g.node_ctrl_pos {
                        NodeRef::Ground => 0.0,
                        NodeRef::Named(name) => x[name_idx[name.as_str()]],
                    };
                    let cn = match &g.node_ctrl_neg {
                        NodeRef::Ground => 0.0,
                        NodeRef::Named(name) => x[name_idx[name.as_str()]],
                    };
                    let i = g.gain * (cp - cn);
                    vec![i, -i, 0.0, 0.0]
                }
                Device::Cccs(f) => {
                    let i = f.gain * branch(f.control_idx);
                    vec![i, -i]
                }
                Device::Expression(_) => {
                    let t = expression_terminals
                        .as_ref()
                        .and_then(|c| c.get(expr_t))
                        .copied()
                        .unwrap_or([0.0; 2]);
                    expr_t += 1;
                    t.to_vec()
                }
                // R11: a `K` line has no terminals.
                Device::Mutual(_) => Vec::new(),
            };
            term_of.push(t);
        }

        // Net -> (device, terminal) index map, one pass over all device
        // terminals (ground collected separately). The keys are owned:
        // `terminals()` clones the node names, so they must outlive the
        // per-device temporary.
        let mut by_net: std::collections::HashMap<String, Vec<(usize, usize)>> =
            std::collections::HashMap::new();
        let mut by_ground: Vec<(usize, usize)> = Vec::new();
        for (di, d) in circuit.devices.iter().enumerate() {
            for (j, n) in d.terminals().iter().enumerate() {
                match n {
                    NodeRef::Ground => by_ground.push((di, j)),
                    NodeRef::Named(s) => by_net.entry(s.clone()).or_default().push((di, j)),
                }
            }
        }

        for inst in &circuit.instances {
            for (port, (_formal, actual)) in inst.pins.iter().enumerate() {
                let ground = actual == "0" || actual == "gnd";
                let list: &[(usize, usize)] = match (ground, by_net.get(actual.as_str())) {
                    (true, _) => &by_ground,
                    (false, Some(v)) => v.as_slice(),
                    (false, None) => &[],
                };
                let mut sum = 0.0;
                for &(di, j) in list {
                    // Only this instance's own internal devices contribute;
                    // their terminal currents at the pin's net are exactly
                    // what the net delivers into the subcircuit (the name
                    // test is the documented partition, docs R17).
                    if internal_to(circuit.devices[di].name(), &inst.chain) {
                        sum += term_of[di][j];
                    }
                }
                waves.push(Waveform {
                    name: format!("i({}:{})", inst.chain, port + 1),
                    points: vec![sum],
                });
            }
        }
    }

    let mut warnings = circuit.warnings.clone();
    warnings.extend(solver_warnings);
    Ok(SimulationResult {
        title: circuit.title.clone(),
        waveforms: waves,
        warnings,
    })
}

/// R17: whether `name` is a device internal to instance `chain` — the
/// flattened internal-device name form `<typechar>.<chain>.<local>` (the
/// `inst_rename` result; `<local>` may itself contain `.` for nested
/// instances). The trailing `.` boundary keeps instance `x1` from
/// capturing `R.x10.R2` (docs "R17 — Definition (KCL at the pin node)").
///
/// Name-based by contract: a top-level device literally named
/// `<type>.<chain>.<local>` (reachable only via a quoted refdes) would be
/// misclassified — pathological, documented in the contract.
fn internal_to(name: &str, chain: &str) -> bool {
    let b = name.as_bytes();
    b.len() >= chain.len() + 3
        && b[1] == b'.'
        && name.get(2..2 + chain.len()) == Some(chain)
        && b[chain.len() + 2] == b'.'
}

/// True when at least one device references the ground node.
fn has_reference(c: &Circuit) -> bool {
    c.devices
        .iter()
        .any(|d| d.terminals().iter().any(|n| matches!(n, NodeRef::Ground)))
}
