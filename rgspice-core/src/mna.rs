//! Modified Nodal Analysis assembly for `.op`.
//!
//! Stamps and the unknown ordering are normative in
//! `docs/netlist-subset.md` ("S1 — MNA and sign conventions" and
//! "T1a — controlled sources"), C-verified. The linear S1 elements and
//! the T1a controlled sources are stamped here; the S2 nonlinear
//! devices are stamped by the nonlinear solver instead.

use std::collections::HashMap;

use crate::netlist::{Circuit, Device, ElementKind, NodeRef};

/// The assembled MNA system `A x = b`.
pub struct System {
    /// Coefficient matrix `A` (flat row-major, R18).
    pub a: crate::lu::Dense,
    /// Right-hand side `b`.
    pub b: Vec<f64>,
    /// Non-ground nodes in first-appearance order (over all devices);
    /// `x[i]` is the voltage of the `i`-th name.
    pub node_names: Vec<String>,
    /// For each device, the index of its branch-current unknown (`Some`
    /// for inductors, voltage sources, and the `H`/`E` controlled voltage
    /// sources — T1a — assigned in netlist order). The S2.1 linear path
    /// recounts the slots locally (no panic-prone indexing); this table is
    /// verified by the mna unit tests and is the slot map the S2.2
    /// nonlinear solver consumes.
    #[allow(dead_code)] // read by tests and the S2.2 solver, not the S2.1 linear path
    pub branch_x: Vec<Option<usize>>,
}

/// Assemble the MNA system for the netlist.
pub fn assemble(c: &Circuit) -> System {
    // First-appearance order of non-ground nodes.
    let mut node_names: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for d in &c.devices {
        for n in d.terminals() {
            if let NodeRef::Named(name) = n {
                if seen.insert(name.clone()) {
                    node_names.push(name.clone());
                }
            }
        }
    }
    let node_idx: HashMap<&str, usize> = node_names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i))
        .collect();
    let idx = |n: &NodeRef| -> Option<usize> {
        match n {
            NodeRef::Ground => None,
            NodeRef::Named(name) => node_idx.get(name.as_str()).copied(),
        }
    };

    let n_nodes = node_names.len();
    // T1a: branch-bearing devices are the inductors, the voltage sources,
    // and the controlled voltage sources `H`/`E` (`has_branch`).
    let n_branches: usize = c.devices.iter().filter(|d| d.has_branch()).count();
    let n = n_nodes + n_branches;

    let mut a = crate::lu::Dense::zeros(n);
    let mut b = vec![0.0f64; n];
    let mut branch_x: Vec<Option<usize>> = vec![None; c.devices.len()];

    // Phase 1: assign the branch slots (netlist order) to every branch
    // device before stamping, so a controlled source may reference a
    // branch source that appears later in the netlist (forward reference).
    let mut branch_slot = n_nodes;
    for (ei, d) in c.devices.iter().enumerate() {
        if d.has_branch() {
            branch_x[ei] = Some(branch_slot);
            branch_slot += 1;
        }
    }

    // Phase 2: stamp.
    for (ei, d) in c.devices.iter().enumerate() {
        match d {
            Device::Lin(el) => {
                let ia = idx(&el.node_a);
                let ib = idx(&el.node_b);
                match el.kind {
                    ElementKind::R => {
                        let g = 1.0 / el.value;
                        stamp(&mut a, ia, ia, g);
                        stamp(&mut a, ib, ib, g);
                        stamp(&mut a, ia, ib, -g);
                        stamp(&mut a, ib, ia, -g);
                    }
                    ElementKind::C => {} // open circuit in `.op` (capload.c:30)
                    ElementKind::L | ElementKind::V => {
                        // Invariant: assigned in phase 1 (has_branch);
                        // the fallback keeps the indexing panic-free.
                        let Some(j) = branch_x[ei] else {
                            continue;
                        };
                        stamp(&mut a, ia, Some(j), 1.0);
                        stamp(&mut a, ib, Some(j), -1.0);
                        stamp(&mut a, Some(j), ia, 1.0);
                        stamp(&mut a, Some(j), ib, -1.0);
                        if el.kind == ElementKind::V {
                            b[j] = el.value; // vsrcload.c:75-83: b[branch] = dc value
                        }
                        // Inductor in `.op`: the same stamps with
                        // b[branch] = 0 (indload.c:93-95); the branch
                        // current is the free unknown. With `Rser` (R15,
                        // LTspice-specific, no C reference) the branch row
                        // becomes v(a) - v(b) = rser * i, i.e. one extra
                        // stamp on the branch column (negative, like the
                        // Cvcs control stamp above).
                        if el.kind == ElementKind::L {
                            if let Some(r) = el.rser {
                                stamp(&mut a, Some(j), Some(j), -r);
                            }
                        }
                    }
                    ElementKind::I => {
                        add(&mut b, ia, el.value);
                        add(&mut b, ib, -el.value); // isrcload.c:460-461
                    }
                }
            }
            Device::Cvcs(h) => {
                // ccvsload.c:35-39: branch row v(pos)-v(neg)-gain*i(c)=0.
                // Invariant: assigned in phase 1 (has_branch).
                let Some(j) = branch_x[ei] else {
                    continue;
                };
                let ia = idx(&h.node_pos);
                let ib = idx(&h.node_neg);
                stamp(&mut a, ia, Some(j), 1.0);
                stamp(&mut a, ib, Some(j), -1.0);
                stamp(&mut a, Some(j), ia, 1.0);
                stamp(&mut a, Some(j), ib, -1.0);
                if let Some(jc) = branch_x.get(h.control_idx).copied().flatten() {
                    stamp(&mut a, Some(j), Some(jc), -h.gain);
                }
            }
            Device::Vvcs(e) => {
                // vcvsload.c:34-39: branch row
                // v(pos)-v(neg)-gain*(v(cp)-v(cn))=0.
                // Invariant: assigned in phase 1 (has_branch).
                let Some(j) = branch_x[ei] else {
                    continue;
                };
                let ia = idx(&e.node_pos);
                let ib = idx(&e.node_neg);
                stamp(&mut a, ia, Some(j), 1.0);
                stamp(&mut a, ib, Some(j), -1.0);
                stamp(&mut a, Some(j), ia, 1.0);
                stamp(&mut a, Some(j), ib, -1.0);
                let icp = idx(&e.node_ctrl_pos);
                let icn = idx(&e.node_ctrl_neg);
                stamp(&mut a, Some(j), icp, -e.gain);
                stamp(&mut a, Some(j), icn, e.gain);
            }
            Device::Vccs(g) => {
                // vccsload.c:34-37: g-stamp on the control nodes.
                let ia = idx(&g.node_pos);
                let ib = idx(&g.node_neg);
                let icp = idx(&g.node_ctrl_pos);
                let icn = idx(&g.node_ctrl_neg);
                stamp(&mut a, ia, icp, g.gain);
                stamp(&mut a, ia, icn, -g.gain);
                stamp(&mut a, ib, icp, -g.gain);
                stamp(&mut a, ib, icn, g.gain);
            }
            Device::Cccs(f) => {
                // cccsload.c:35-36: f*i(c) injected at the branch.
                let ia = idx(&f.node_pos);
                let ib = idx(&f.node_neg);
                if let Some(jc) = branch_x.get(f.control_idx).copied().flatten() {
                    stamp(&mut a, ia, Some(jc), f.gain);
                    stamp(&mut a, ib, Some(jc), -f.gain);
                }
            }
            // R3: an E-expression source carries the structural stamps of
            // the branch row `v(pos) − v(neg) = VALUE` (as the T1a `E`);
            // the VALUE itself and the Jacobian are stamped per iteration
            // by the nonlinear solver (`nonlinear.rs`, mirroring the C
            // E-source load). The `b[j]` entry stays 0 here.
            Device::Expression(e) if e.is_v => {
                // Invariant: assigned in phase 1 (has_branch).
                let Some(j) = branch_x[ei] else {
                    continue;
                };
                let ia = idx(&e.node_pos);
                let ib = idx(&e.node_neg);
                stamp(&mut a, ia, Some(j), 1.0);
                stamp(&mut a, ib, Some(j), -1.0);
                stamp(&mut a, Some(j), ia, 1.0);
                stamp(&mut a, Some(j), ib, -1.0);
            }
            // S2 nonlinear devices are stamped by the solver; an R3
            // G-expression source has no structural stamp either (the
            // solver stamps its Jacobian and rhs per iteration). A `K`
            // mutual inductance stamps nothing in `.op`: the coupled
            // inductors are shorts and the mutual stamp scales with
            // `CKTag[0]` = 0 (C `indload.c`/`muttemp.c`, docs "R11").
            Device::Diode(_)
            | Device::Bjt(_)
            | Device::Jfet(_)
            | Device::Switch(_)
            | Device::Expression(_)
            | Device::Mutual(_) => {}
        }
    }

    System {
        a,
        b,
        node_names,
        branch_x,
    }
}

fn stamp(a: &mut crate::lu::Dense, i: Option<usize>, j: Option<usize>, v: f64) {
    if let (Some(i), Some(j)) = (i, j) {
        a.add(i, j, v);
    }
}

fn add(b: &mut [f64], i: Option<usize>, v: f64) {
    if let Some(i) = i {
        b[i] += v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netlist::{Circuit, Device, Element, NodeRef};

    fn el(kind: ElementKind, a: &str, b: &str, value: f64) -> Element {
        Element {
            name: "x".to_string(),
            kind,
            node_a: if a == "0" {
                NodeRef::Ground
            } else {
                NodeRef::Named(a.to_string())
            },
            node_b: if b == "0" {
                NodeRef::Ground
            } else {
                NodeRef::Named(b.to_string())
            },
            value,
            ac: None,
            rser: None,
        }
    }

    #[test]
    fn resistor_stamp() {
        let c = Circuit {
            devices: vec![Device::Lin(el(ElementKind::R, "1", "2", 10.0))],
            ..Default::default()
        };
        let s = assemble(&c);
        assert_eq!(s.node_names, vec!["1".to_string(), "2".to_string()]);
        let g = 0.1;
        assert_eq!(s.a.get(0, 0), g);
        assert_eq!(s.a.get(1, 1), g);
        assert_eq!(s.a.get(0, 1), -g);
        assert_eq!(s.a.get(1, 0), -g);
        assert!(s.branch_x.iter().all(Option::is_none));
    }

    #[test]
    fn vsource_branch_and_rhs() {
        let c = Circuit {
            devices: vec![Device::Lin(el(ElementKind::V, "1", "0", 5.0))],
            ..Default::default()
        };
        let s = assemble(&c);
        assert_eq!(s.node_names, vec!["1".to_string()]);
        let j = s.branch_x[0].unwrap();
        assert_eq!(j, 1);
        assert_eq!(s.a.get(0, j), 1.0);
        assert_eq!(s.a.get(j, 0), 1.0);
        assert_eq!(s.b[j], 5.0);
    }

    #[test]
    fn isrc_rhs_only() {
        let c = Circuit {
            devices: vec![Device::Lin(el(ElementKind::I, "1", "0", 2e-3))],
            ..Default::default()
        };
        let s = assemble(&c);
        assert_eq!(s.b[0], 2e-3);
        assert!(s.branch_x.iter().all(Option::is_none));
    }

    fn cvcs(name: &str, pos: &str, neg: &str, control_idx: usize, gain: f64) -> Device {
        let gnd = |s: &str| {
            if s == "0" {
                NodeRef::Ground
            } else {
                NodeRef::Named(s.to_string())
            }
        };
        Device::Cvcs(crate::netlist::Cvcs {
            name: name.to_string(),
            node_pos: gnd(pos),
            node_neg: gnd(neg),
            control: String::new(),
            control_idx,
            gain,
        })
    }

    #[test]
    fn cvcs_stamp_and_forward_ref() {
        // V1 at index 0, H1 at index 1 referencing it (forward order ok).
        let c = Circuit {
            devices: vec![
                Device::Lin(el(ElementKind::V, "1", "0", 5.0)),
                cvcs("H1", "2", "0", 0, 2.0),
            ],
            ..Default::default()
        };
        let s = assemble(&c);
        let jv = s.branch_x[0].unwrap();
        let jh = s.branch_x[1].unwrap();
        assert_eq!(s.branch_x.len(), 2);
        // H branch row: v(2) - gain*i(V1) = 0 -> a[jh][jv] == -2.
        assert_eq!(s.a.get(jh, jv), -2.0);
        // v(2) is forced through the branch: a[jh][1] == 1 (node 2 is x[1]).
        assert_eq!(s.a.get(jh, 1), 1.0);
        // The H branch current is a free unknown (no rhs entry).
        assert_eq!(s.b[jh], 0.0);
    }

    #[test]
    fn vvcs_stamp() {
        // E1 output nodes 2/0, control nodes 1/0, gain 3.
        let e = crate::netlist::Vvcs {
            name: "E1".to_string(),
            node_pos: NodeRef::Named("2".into()),
            node_neg: NodeRef::Ground,
            node_ctrl_pos: NodeRef::Named("1".into()),
            node_ctrl_neg: NodeRef::Ground,
            gain: 3.0,
        };
        let c = Circuit {
            devices: vec![
                Device::Lin(el(ElementKind::V, "1", "0", 2.0)),
                Device::Vvcs(e),
            ],
            ..Default::default()
        };
        let s = assemble(&c);
        // Node order: 1 -> x[0], 2 -> x[1]; branches: jv=2, je=3.
        let je = s.branch_x[1].unwrap();
        assert_eq!(je, 3);
        // Branch row: v(2) - 3*v(1) = 0 -> a[je][1] == 1, a[je][0] == -3.
        assert_eq!(s.a.get(je, 1), 1.0);
        assert_eq!(s.a.get(je, 0), -3.0);
    }

    #[test]
    fn vccs_stamp() {
        // G1 output 2/0, control 1/0, gain 0.5.
        let g = crate::netlist::Vccs {
            name: "G1".to_string(),
            node_pos: NodeRef::Named("2".into()),
            node_neg: NodeRef::Ground,
            node_ctrl_pos: NodeRef::Named("1".into()),
            node_ctrl_neg: NodeRef::Ground,
            gain: 0.5,
        };
        let c = Circuit {
            devices: vec![
                Device::Lin(el(ElementKind::V, "1", "0", 4.0)),
                Device::Vccs(g),
            ],
            ..Default::default()
        };
        let s = assemble(&c);
        // G adds no branch unknown.
        assert!(s.branch_x[1].is_none());
        // Node 2 row: +g at ctrl pos, -g at ctrl neg (ground skipped).
        assert_eq!(s.a.get(1, 0), 0.5);
        // Node 1 (control pos) column gets the -g at node 2's row only via
        // the G stamps; node 1 itself has no equation here.
        assert_eq!(s.a.get(0, 1), 0.0);
    }

    #[test]
    fn cccs_stamp() {
        // F1 output 2/0, controls V1 (index 0), gain -2.
        let f = crate::netlist::Cccs {
            name: "F1".to_string(),
            node_pos: NodeRef::Named("2".into()),
            node_neg: NodeRef::Ground,
            control: "V1".to_string(),
            control_idx: 0,
            gain: -2.0,
        };
        let c = Circuit {
            devices: vec![
                Device::Lin(el(ElementKind::V, "1", "0", 3.0)),
                Device::Cccs(f),
            ],
            ..Default::default()
        };
        let s = assemble(&c);
        let jv = s.branch_x[0].unwrap();
        // F adds no own branch; stamps f*i(c) at its terminals.
        assert!(s.branch_x[1].is_none());
        // Node 2 row, col jv: gain (-2). Node 0 (ground) skipped.
        assert_eq!(s.a.get(1, jv), -2.0);
    }
}
