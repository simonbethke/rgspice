//! The `.op`/`.tran` driver: parse, check, solve, report (the nonlinear
//! path solves diodes, BJTs, JFETs, switches and — in `.tran` — the C/L
//! companion models and the time evaluation of the source functions).

use crate::error::{Error, Result};
use crate::lu;
use crate::mna;
use crate::netlist::{Circuit, Device, ElementKind, NodeRef};
use crate::nonlinear;
use crate::parser;

/// One named waveform. For `.op`, `points` holds a single sample; for
/// `.tran`, one sample per entry of `SimulationResult::times`.
#[derive(Debug, Clone, PartialEq)]
pub struct Waveform {
    /// Display name, e.g. `v(2)` or `i(R1)`.
    pub name: String,
    /// Sample values (`.op`: one sample, at the conceptual axis point 0.0).
    pub points: Vec<f64>,
}

/// The per-snapshot report payload: the device currents and the re-stamped
/// terminal currents of one solution, plus (in `.tran`) the capacitor
/// companion currents and the current-source function values. `None` marks
/// a payload the solution kind does not produce; the report then falls
/// back to its closed forms (`i(Cn) = 0`, `i(In)` the plain value). Shared
/// by the `.op` report and the `.tran` snapshots (`nonlinear/tran.rs`).
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct PointData {
    /// The diode currents (`cd`), netlist order.
    pub(crate) diode_currents: Option<Vec<f64>>,
    /// The BJT currents (`m·cc`), netlist order.
    pub(crate) bjt_currents: Option<Vec<f64>>,
    /// The JFET drain currents (`m·cdrain`), netlist order.
    pub(crate) jfet_currents: Option<Vec<f64>>,
    /// The switch currents (`g·(v(n+) − v(n−))`), netlist order.
    pub(crate) switch_currents: Option<Vec<f64>>,
    /// The expression-source currents (E the branch current, G the
    /// expression value), netlist order.
    pub(crate) expression_currents: Option<Vec<f64>>,
    /// The re-stamped diode terminal currents (`[f64; 2]` per device).
    pub(crate) diode_terminals: Option<Vec<[f64; 2]>>,
    /// The re-stamped BJT terminal currents (`[f64; 4]` per device).
    pub(crate) bjt_terminals: Option<Vec<[f64; 4]>>,
    /// The re-stamped JFET terminal currents (`[f64; 3]` per device).
    pub(crate) jfet_terminals: Option<Vec<[f64; 3]>>,
    /// The re-stamped expression-source terminal currents (`[f64; 2]`).
    pub(crate) expression_terminals: Option<Vec<[f64; 2]>>,
    /// The capacitor companion currents `state0[ccap]` of the last load (C
    /// netlist order; `.tran` only — `i(Cn)` is 0 in `.op`).
    pub(crate) cap_currents: Option<Vec<f64>>,
    /// The current-source function values `f(t)` of the last load (I
    /// netlist order; `.tran` only — `i(In)` is the plain value in `.op`).
    pub(crate) src_cur_values: Option<Vec<f64>>,
}

/// Result of a simulation.
#[derive(Debug, Clone, PartialEq)]
pub struct SimulationResult {
    /// The `.title` text, if present.
    pub title: Option<String>,
    /// Shared time axis: one entry per accepted timepoint, in time order.
    /// `.op`: `[0.0]`. `.tran`: the dumped timepoints — including t = 0
    /// without `uic`, excluding it with `uic` — gated by `Tstart`
    /// (`netlist-subset.md`, "S3 — output"). Every waveform's `points`
    /// has the same length.
    pub times: Vec<f64>,
    /// Node voltages first (first-appearance order, including `v(0)` = 0),
    /// then device currents (netlist order).
    pub waveforms: Vec<Waveform>,
    /// Warnings (warn-and-continue diagnostics): a diode instance
    /// `m <= 0`, a BJT model `is <= 0`, a JFET `fc > 0.95` (clamp); in
    /// `.tran` additionally the unknown-`.ic` node, `maxord` clamps and
    /// the PWL/SFFM/AM source warnings.
    pub warnings: Vec<String>,
}

/// Simulate a netlist (`.op` or `.tran`; the linear `.op` direct path,
/// diodes, BJTs, JFETs and switches via the nonlinear solver).
pub fn simulate(input: &str) -> Result<SimulationResult> {
    let circuit = parser::parse(input)?;
    solve(&circuit, None)
}

/// One progress sample of a running `.tran` (see
/// [`simulate_with_progress`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TranProgress {
    /// Simulated time of the sample (seconds), monotonically
    /// non-decreasing over the run; the first sample is at t = 0.
    pub time: f64,
    /// The deck's `Tstop` (seconds) — constant for the whole run, so
    /// the consumer can render `time / tstop`.
    pub tstop: f64,
    /// Timepoints dumped so far (the eventual `SimulationResult::times`
    /// length at this point of the run).
    pub points: usize,
}

/// Simulate a netlist with a `.tran` progress callback (see
/// `netlist-subset.md`, "R22"): `progress` is invoked once before the
/// first step (t = 0 — the consumer learns `Tstop` immediately) and
/// then whenever the simulated time has advanced by at least 1 % of
/// `Tstop` since the previous sample (at most 101 samples per run; a
/// final sample exactly at `Tstop` is not guaranteed). `.op` runs never
/// invoke the callback. The callback observes only — it cannot abort
/// the run. Same fail-fast semantics and result as [`simulate`].
pub fn simulate_with_progress(
    input: &str,
    progress: &mut dyn FnMut(TranProgress),
) -> Result<SimulationResult> {
    let circuit = parser::parse(input)?;
    solve(&circuit, Some(progress))
}

/// Simulate a netlist with multi-error collection (see
/// `netlist-subset.md`): every parse error is
/// collected instead of the first one aborting. On a parse error the
/// returned `Vec` holds all collected errors (deck-line order,
/// deduplicated by `(message, line)`, capped at 50) and no partial
/// circuit is exposed; solver errors stay single-error (`Vec` of one
/// element, as from [`simulate`]).
pub fn simulate_collect(input: &str) -> std::result::Result<SimulationResult, Vec<Error>> {
    let circuit = parser::parse_collect(input)?;
    solve(&circuit, None).map_err(|e| vec![e])
}

/// The post-parse pipeline shared by [`simulate`], [`simulate_collect`]
/// and [`simulate_with_progress`]: the `.op`/reference checks, the solve
/// (linear direct or nonlinear), and the waveform report. `progress`
/// (R22) is passed to the `.tran` driver and ignored elsewhere.
/// Crate-visible for the bench harness.
pub(crate) fn solve(
    circuit: &Circuit,
    progress: Option<&mut dyn FnMut(TranProgress)>,
) -> Result<SimulationResult> {
    if !circuit.has_op && circuit.tran.is_none() {
        return Err(Error::new(
            "no analysis specified — only '.op' is supported",
        ));
    }
    if !has_reference(circuit) {
        return Err(Error::new("circuit has no reference node '0' (or 'gnd')"));
    }

    // The `.tran` analysis (D5: one analysis per netlist, so `.op` is
    // absent whenever `.tran` is present). The driver solves the time
    // axis; the report consumes the per-timepoint snapshots.
    if circuit.tran.is_some() {
        let sol = nonlinear::run(circuit, progress)?;
        let xs: Vec<&[f64]> = sol.snapshots.iter().map(|s| s.x.as_slice()).collect();
        let points: Vec<&PointData> = sol.snapshots.iter().map(|s| &s.point).collect();
        return Ok(SimulationResult {
            title: circuit.title.clone(),
            times: sol.times,
            waveforms: build_waves(circuit, &sol.node_names, &xs, &points),
            warnings: sol.warnings,
        });
    }

    // Any diode, BJT, JFET or switch routes to the nonlinear solver;
    // expression sources route there too (they need the Newton
    // iteration); a nonlinear-device-free circuit keeps the exact
    // one-step linear direct path.
    let (node_names, x, point, solver_warnings) = if circuit.devices.iter().any(|d| {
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
        let point = PointData {
            diode_currents: Some(sol.diode_currents),
            bjt_currents: Some(sol.bjt_currents),
            jfet_currents: Some(sol.jfet_currents),
            switch_currents: Some(sol.switch_currents),
            expression_currents: Some(sol.expression_currents),
            diode_terminals: Some(sol.diode_terminals),
            bjt_terminals: Some(sol.bjt_terminals),
            jfet_terminals: Some(sol.jfet_terminals),
            expression_terminals: Some(sol.expression_terminals),
            // The `.op` report computes `i(Cn)` and `i(In)` in closed
            // form (0 and the plain value), so these payloads stay `None`.
            cap_currents: None,
            src_cur_values: None,
        };
        (sol.node_names, sol.x, point, sol.warnings)
    } else {
        let sys = mna::assemble(circuit);
        let x = lu::solve(sys.a, sys.b, circuit.options.pivtol)?;
        (sys.node_names, x, PointData::default(), Vec::new())
    };

    let waves = build_waves(circuit, &node_names, &[x.as_slice()], &[&point]);
    let mut warnings = circuit.warnings.clone();
    warnings.extend(solver_warnings);
    Ok(SimulationResult {
        title: circuit.title.clone(),
        times: vec![0.0],
        waveforms: waves,
        warnings,
    })
}

/// Build all waveforms over the shared time axis (the report body, shared
/// by the `.op` and the `.tran` path): `v(<node>)` in first-appearance
/// order (including `v(0)`), then device currents in netlist order, then
/// the subcircuit pin currents (R17). `.op` passes a single timepoint
/// (`xs`/`points` of length 1); `.tran` passes the accepted timepoints —
/// `xs[t]` the dumped solution (`rhs_old` of the accepted step), `points[t]`
/// the per-snapshot report payload.
fn build_waves(
    circuit: &Circuit,
    node_names: &[String],
    xs: &[&[f64]],
    points: &[&PointData],
) -> Vec<Waveform> {
    let nt = xs.len();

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
    let node_v = |t: usize, n: &NodeRef| -> f64 {
        match n {
            NodeRef::Ground => 0.0,
            NodeRef::Named(name) => xs[t][name_idx[name.as_str()]],
        }
    };
    // The reported node voltage by name (`v(0)` = 0; the reference has no
    // MNA row).
    let name_v = |t: usize, name: &str| -> f64 {
        if name == "0" {
            return 0.0;
        }
        xs[t][name_idx[name]]
    };

    let mut waves = Vec::new();
    for name in &all_nodes {
        waves.push(Waveform {
            name: format!("v({name})"),
            points: (0..nt).map(|t| name_v(t, name)).collect(),
        });
    }

    // Device currents (netlist order). Diodes report the solver's `cd`,
    // BJTs `m·cc`, switches `g·(v(n+) − v(n−))`, expression sources
    // their `expression_currents` entry; in `.tran` the capacitors the
    // companion current `state0[ccap]` of the last load and the current
    // sources the source-function value `f(t)` of the last load (the
    // `.op` closed forms — 0 and the plain value — are the `None`
    // fallbacks). The branch-current slots (L/V, the `H`/`E` controlled
    // voltage sources and the `E`-expression sources, netlist order) are
    // counted from the end of the solution: branch rows are the last rows
    // in both the linear and the nonlinear full-system layout (prime
    // nodes, when present, sit between the node rows and the branch
    // rows).
    let n_branches = circuit.devices.iter().filter(|d| d.has_branch()).count();
    let x_len = xs.first().map_or(0, |x| x.len());
    let mut slot = x_len.saturating_sub(n_branches);
    let mut slot_of: Vec<Option<usize>> = Vec::with_capacity(circuit.devices.len());
    for d in &circuit.devices {
        if d.has_branch() {
            slot_of.push(Some(slot));
            slot += 1;
        } else {
            slot_of.push(None);
        }
    }
    // The per-kind report indices (netlist order), precomputed once: each
    // device carries its index into the payload of its kind.
    let mut dio_of = Vec::with_capacity(circuit.devices.len());
    let mut bjt_of = Vec::with_capacity(circuit.devices.len());
    let mut jf_of = Vec::with_capacity(circuit.devices.len());
    let mut sw_of = Vec::with_capacity(circuit.devices.len());
    let mut expr_of = Vec::with_capacity(circuit.devices.len());
    let mut cap_of = Vec::with_capacity(circuit.devices.len());
    let mut src_of = Vec::with_capacity(circuit.devices.len());
    let mut dio = 0usize;
    let mut bjt = 0usize;
    let mut jf = 0usize;
    let mut sw = 0usize;
    let mut expr = 0usize;
    let mut cap = 0usize;
    let mut src = 0usize;
    for d in &circuit.devices {
        dio_of.push(dio);
        bjt_of.push(bjt);
        jf_of.push(jf);
        sw_of.push(sw);
        expr_of.push(expr);
        cap_of.push(cap);
        src_of.push(src);
        match d {
            Device::Diode(_) => dio += 1,
            Device::Bjt(_) => bjt += 1,
            Device::Jfet(_) => jf += 1,
            Device::Switch(_) => sw += 1,
            Device::Expression(_) => expr += 1,
            Device::Lin(el) => match el.kind {
                ElementKind::C => cap += 1,
                ElementKind::I => src += 1,
                _ => {}
            },
            _ => {}
        }
    }
    let branch = |di: usize, t: usize| -> f64 {
        slot_of[di]
            .and_then(|s| xs[t].get(s))
            .copied()
            .unwrap_or(0.0)
    };
    // The reported device current at timepoint `t` (the `.op` closed forms
    // and the `.tran` report values; see `netlist-subset.md`).
    let dev_value = |di: usize, t: usize| -> f64 {
        match &circuit.devices[di] {
            Device::Lin(el) => match el.kind {
                ElementKind::R => (node_v(t, &el.node_a) - node_v(t, &el.node_b)) / el.value,
                ElementKind::C => points[t]
                    .cap_currents
                    .as_ref()
                    .and_then(|c| c.get(cap_of[di]))
                    .copied()
                    .unwrap_or(0.0),
                ElementKind::L | ElementKind::V => {
                    // Branch current is a free unknown; positive a->b.
                    branch(di, t)
                }
                ElementKind::I => points[t]
                    .src_cur_values
                    .as_ref()
                    .and_then(|c| c.get(src_of[di]))
                    .copied()
                    .unwrap_or(el.value),
            },
            Device::Cvcs(_) | Device::Vvcs(_) => {
                // The controlled voltage-source branch current; positive
                // n+ -> n- (see `netlist-subset.md`).
                branch(di, t)
            }
            Device::Vccs(g) => {
                // i = gain*(v(cp) - v(cn)) (vccsload.c:34-37).
                g.gain * (node_v(t, &g.node_ctrl_pos) - node_v(t, &g.node_ctrl_neg))
            }
            Device::Cccs(f) => {
                // i = gain*i(cbr) (cccsload.c:35-36).
                f.gain * branch(f.control_idx, t)
            }
            Device::Diode(_) => points[t]
                .diode_currents
                .as_ref()
                .and_then(|c| c.get(dio_of[di]))
                .copied()
                .unwrap_or(0.0),
            Device::Bjt(_) => points[t]
                .bjt_currents
                .as_ref()
                .and_then(|c| c.get(bjt_of[di]))
                .copied()
                .unwrap_or(0.0),
            Device::Jfet(_) => points[t]
                .jfet_currents
                .as_ref()
                .and_then(|c| c.get(jf_of[di]))
                .copied()
                .unwrap_or(0.0),
            Device::Switch(_) => points[t]
                .switch_currents
                .as_ref()
                .and_then(|c| c.get(sw_of[di]))
                .copied()
                .unwrap_or(0.0),
            Device::Expression(_) => {
                // E sources report the branch current (positive
                // n+ → n−), G sources the expression value — both taken
                // from the solution of the timepoint.
                points[t]
                    .expression_currents
                    .as_ref()
                    .and_then(|c| c.get(expr_of[di]))
                    .copied()
                    .unwrap_or(0.0)
            }
            Device::Mutual(_) => 0.0,
        }
    };
    for (di, d) in circuit.devices.iter().enumerate() {
        // A `K` mutual inductance has no terminals and no branch
        // current — no `i(K…)` waveform (C: K devices are not probeable).
        if matches!(d, Device::Mutual(_)) {
            continue;
        }
        waves.push(Waveform {
            name: format!("i({})", d.name()),
            points: (0..nt).map(|t| dev_value(di, t)).collect(),
        });
    }

    // The subcircuit pin currents, appended after the device
    // currents (see `netlist-subset.md`): `i(<chain>:<port>)`
    // per `.SUBCKT` pin (1-based port number), positive into the
    // subcircuit, from the sum of the instance's own internal devices'
    // terminal currents at the pin's net (exact in all cases, LTspice
    // semantics).
    if !circuit.instances.is_empty() {
        // The terminal current per device (in `terminals()` order), the
        // current flowing **into** the device at timepoint `t`; nonlinear
        // devices read the re-stamped terminal currents of the snapshot,
        // the rest are closed forms of that timepoint's solution.
        let dev_terminals = |di: usize, t: usize| -> Vec<f64> {
            match &circuit.devices[di] {
                Device::Lin(el) => match el.kind {
                    ElementKind::R => {
                        let i = (node_v(t, &el.node_a) - node_v(t, &el.node_b)) / el.value;
                        vec![i, -i]
                    }
                    ElementKind::C => {
                        // `.op`: open (0); `.tran`: the companion current
                        // (into the positive terminal), both signs.
                        let i = points[t]
                            .cap_currents
                            .as_ref()
                            .and_then(|c| c.get(cap_of[di]))
                            .copied()
                            .unwrap_or(0.0);
                        vec![i, -i]
                    }
                    ElementKind::L | ElementKind::V => {
                        let i = branch(di, t);
                        vec![i, -i]
                    }
                    ElementKind::I => {
                        let i = points[t]
                            .src_cur_values
                            .as_ref()
                            .and_then(|c| c.get(src_of[di]))
                            .copied()
                            .unwrap_or(el.value);
                        vec![-i, i]
                    }
                },
                Device::Diode(_) => points[t]
                    .diode_terminals
                    .as_ref()
                    .and_then(|c| c.get(dio_of[di]))
                    .copied()
                    .unwrap_or([0.0; 2])
                    .to_vec(),
                Device::Bjt(_) => points[t]
                    .bjt_terminals
                    .as_ref()
                    .and_then(|c| c.get(bjt_of[di]))
                    .copied()
                    .unwrap_or([0.0; 4])
                    .to_vec(),
                Device::Jfet(_) => points[t]
                    .jfet_terminals
                    .as_ref()
                    .and_then(|c| c.get(jf_of[di]))
                    .copied()
                    .unwrap_or([0.0; 3])
                    .to_vec(),
                Device::Switch(_) => {
                    // The control terminals are never stamped: 0.
                    let i = points[t]
                        .switch_currents
                        .as_ref()
                        .and_then(|c| c.get(sw_of[di]))
                        .copied()
                        .unwrap_or(0.0);
                    vec![i, -i, 0.0, 0.0]
                }
                Device::Cvcs(_) => {
                    let i = branch(di, t);
                    vec![i, -i]
                }
                Device::Vvcs(_) => {
                    let i = branch(di, t);
                    vec![i, -i, 0.0, 0.0]
                }
                Device::Vccs(g) => {
                    let i = g.gain * (node_v(t, &g.node_ctrl_pos) - node_v(t, &g.node_ctrl_neg));
                    vec![i, -i, 0.0, 0.0]
                }
                Device::Cccs(f) => {
                    let i = f.gain * branch(f.control_idx, t);
                    vec![i, -i]
                }
                Device::Expression(_) => points[t]
                    .expression_terminals
                    .as_ref()
                    .and_then(|c| c.get(expr_of[di]))
                    .copied()
                    .unwrap_or([0.0; 2])
                    .to_vec(),
                // A `K` line has no terminals.
                Device::Mutual(_) => Vec::new(),
            }
        };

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
                let mut pts = Vec::with_capacity(nt);
                for t in 0..nt {
                    let mut sum = 0.0;
                    for &(di, j) in list {
                        // Only this instance's own internal devices contribute;
                        // their terminal currents at the pin's net are exactly
                        // what the net delivers into the subcircuit (the name
                        // test is the documented partition, see
                        // `netlist-subset.md`).
                        if internal_to(circuit.devices[di].name(), &inst.chain) {
                            sum += dev_terminals(di, t)[j];
                        }
                    }
                    pts.push(sum);
                }
                waves.push(Waveform {
                    name: format!("i({}:{})", inst.chain, port + 1),
                    points: pts,
                });
            }
        }
    }

    waves
}

/// Whether `name` is a device internal to instance `chain` — the
/// flattened internal-device name form `<typechar>.<chain>.<local>` (the
/// `inst_rename` result; `<local>` may itself contain `.` for nested
/// instances). The trailing `.` boundary keeps instance `x1` from
/// capturing `R.x10.R2` (see `netlist-subset.md`).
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
