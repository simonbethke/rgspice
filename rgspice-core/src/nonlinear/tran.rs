//! The `.tran` transient analysis: trapezoidal integration (order 1/2) or
//! the BDF corrector (`.options method=gear`, R20), automatic step control
//! (truncation error, `chgtol`/`trtol`), the C/L companion models, the
//! `.ic` seeding and the source-function evaluation at the current time.
//! C-verified against `dctran.c`, `traninit.c`,
//! `niinteg.c`, `nicomcof.c`, `ckttrunc.c`, `cktterr.c`, `capload.c`,
//! `indload.c`, `vsrcload.c`, `isrcload.c`, `cktic.c`, `capgetic.c`,
//! `cktsetbk.c`, `cktclrbk.c`; normative contract:
//! `docs/netlist-subset.md` ("S3 — …").

use super::circuit::NonlinearCircuit;
use super::solver::restamp_all;
use super::{eval_expression, NiResult, Phase};
use crate::error::{Error, Result};
use crate::expression::almost_equal_ulps;
use crate::netlist::{Circuit, Device, ElementKind, NodeRef, TranSpec};
use crate::op::{PointData, TranProgress};
use crate::options::Method;
use std::collections::HashMap;

/// The GEAR truncation-error coefficients (`cktterr.c:24-31`), indexed
/// `order − 1`.
const GEAR_COEFF: [f64; 6] = [
    0.5,
    0.2222222222,
    0.1363636364,
    0.096,
    0.07299270073,
    0.05830903790,
];

/// One accepted timepoint of a `.tran` run: the solution in full-system
/// coordinates plus the per-snapshot report values (the device states of
/// the last load at the accepted timepoint and the source-function values;
/// see `netlist-subset.md`, "S3 — output").
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TranSnapshot {
    /// The simulation time of the timepoint.
    pub(crate) time: f64,
    /// Solution in full-system coordinates (node voltages, prime voltages,
    /// branch currents last); the dumped vector `rhs_old` of the accepted
    /// step (C-faithful, `dctran.c`/`cktdump.c`).
    pub(crate) x: Vec<f64>,
    /// The report payload (device currents/terminals, capacitor and source
    /// currents) at this timepoint.
    pub(crate) point: PointData,
}

/// The solved `.tran` analysis.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TranSolution {
    /// External node names (first appearance).
    pub(crate) node_names: Vec<String>,
    /// The accepted timepoints, in time order (the t = 0 point is included
    /// without `uic`, excluded with `uic`; `tstart` gates output only).
    pub(crate) times: Vec<f64>,
    /// One snapshot per accepted timepoint (same order as `times`).
    pub(crate) snapshots: Vec<TranSnapshot>,
    /// Warnings: the parser warnings (diode `m <= 0`, BJT `is <= 0`), the
    /// JFET `fc > 0.95` clamps and the SFFM/AM MDI clamps from the source
    /// evaluation.
    pub(crate) warnings: Vec<String>,
}

/// One capacitor of the transient run (C `CAPinstance` state).
struct CapState {
    /// Positive node (external index); `None` when grounded.
    pos: Option<usize>,
    /// Negative node (external index); `None` when grounded.
    neg: Option<usize>,
    /// Capacitance `C·m` (the instance multiplier is folded in).
    cap: f64,
    /// State-ring slot of the charge `q` (`C·v`).
    q: usize,
    /// State-ring slot of the companion current `ccap` (follows `q`).
    ccap: usize,
    /// Initial voltage `ic=` (never parsed in rgspice, so 0) or the `.ic`
    /// node voltage (`CAPgetic`, uic only); the `MODEINITTRAN` seed.
    init_cond: f64,
    /// Device name (R24 TRUNCDBG diagnostic).
    name: String,
}

/// One inductor of the transient run (C `INDinstance` state).
struct IndState {
    /// Branch slot (full index) of the branch current.
    br: usize,
    /// Inductance `L·m`.
    ind: f64,
    /// State-ring slot of the flux `L·i`.
    flux: usize,
    /// State-ring slot of the companion voltage (follows `flux`).
    volt: usize,
    /// Initial current `ic=` (never parsed in rgspice, so 0).
    init_cond: f64,
    /// Device name (R24 TRUNCDBG diagnostic).
    name: String,
}

/// One `V`/`I` source of the transient run (C `VSRCinstance`/`ISRCinstance`).
struct SrcState {
    /// `true` for a `V` source, `false` for an `I` source.
    is_v: bool,
    /// The plain value (`el.value`).
    f0: f64,
    /// The transient source function, if the line carried one.
    func: Option<crate::netlist::SourceFunc>,
    /// Device name (the MDI-clamp warnings).
    name: String,
    /// `V`: the branch slot (full index); unused for `I`.
    br: usize,
    /// `I`: the positive node (external index, `None` for ground); unused
    /// for `V`.
    pos: Option<usize>,
    /// `I`: the negative node (external index, `None` for ground); unused
    /// for `V`.
    neg: Option<usize>,
    /// The last load's source value (the `i(In)` report value; C
    /// `ISRCcurrent`).
    cur_value: f64,
}

/// One mutual-inductance pair of the transient run (C `MUTinstance` after
/// the pairwise expansion, R21; `netlist-subset.md` "S3 — mutual
/// inductance (`K`) stamp").
struct MutState {
    /// Branch slot (full index) of the first inductor.
    br1: usize,
    /// Branch slot (full index) of the second inductor.
    br2: usize,
    /// Index of the first inductor in `TranRun::inds`.
    i1: usize,
    /// Index of the second inductor in `TranRun::inds`.
    i2: usize,
    /// Mutual inductance `M = k·√(|L1·L2|)` (C `muttemp.c:56`).
    m: f64,
}

/// One `.ic` pair keyed by node name.
struct IcPin {
    /// The pinned node (external index).
    node: usize,
    /// The pinned voltage.
    value: f64,
}

/// The `.tran` run state (C `CKTcircuit` transient fields): the companion
/// devices, the source states, the state ring, the step control and the
/// breakpoint list.
pub(crate) struct TranRun {
    // -- companion devices and sources (netlist order) --
    caps: Vec<CapState>,
    inds: Vec<IndState>,
    /// The mutual-inductance pairs (R21), in netlist order of the `K`
    /// lines, pairwise-expanded (C `inpcom.c:7124-7161`).
    muts: Vec<MutState>,
    srcs: Vec<SrcState>,
    ic_pins: Vec<IcPin>,
    /// The state ring: `max(2, max_ord) + 2` buffers of length
    /// `2·n_caps + 2·n_inds` (C `CKTstates[0..=MAX(2,maxOrder)+1]`,
    /// `cktsetup.c:126-128`). Capacitor `q`/`ccap` at `2i`/`2i+1`;
    /// inductor `flux`/`volt` at `2·n_caps + 2j` / `+1`.
    states: Vec<Vec<f64>>,
    /// The `MODEINITTRAN` first-step window: the first timepoint (including
    /// its retries) runs the first Newton pass in the init phase; the hook
    /// applies the `state1` copies and the `initCond` source seed under
    /// `firsttime && !seeded`, then freezes the history (`seeded`).
    firsttime: bool,
    /// The first load of the current `NIiter` already applied the init
    /// phase (the driver resets this before every `NIiter`).
    seeded: bool,
    // -- step control --
    tstep: f64,
    tstop: f64,
    tstart: f64,
    uic: bool,
    /// `CKTmaxStep`.
    max_step: f64,
    /// `CKTdelmin = 1e-11·maxStep`.
    delmin: f64,
    /// `CKTminBreak = 5e-5·maxStep`.
    min_break: f64,
    /// `tranMaxIter` (`itl4`).
    itl4: i32,
    /// `maxord` (1..=6).
    max_ord: i32,
    chgtol: f64,
    trtol: f64,
    abstol: f64,
    reltol: f64,
    /// `n_ext + n_prime`: the pinning rows only touch the node columns
    /// below this bound.
    split: usize,
    // -- time state --
    time: f64,
    delta: f64,
    order: i32,
    /// `CKTdeltaOld[0..6]` (the truncation-error history).
    delta_old: [f64; 7],
    /// `CKTsaveDelta`.
    save_delta: f64,
    /// `CKTbreaks` (sorted, ascending).
    breaks: Vec<f64>,
    /// `CKTag[0..6]` (the integration coefficients of the current step;
    /// trap uses `[0..1]`, GEAR `[0..=order]`).
    ag: [f64; 7],
    /// The integration method (`method` option, R20).
    method: Method,
    /// `xmu` — the trapezoidal damping coefficient (order-2 trap only,
    /// R20); the theta-method weight of the implicit current.
    xmu: f64,
    // -- output --
    times: Vec<f64>,
    snapshots: Vec<TranSnapshot>,
    warnings: Vec<String>,
}

/// R24 diagnostic (temporary): the `CKTterr` components of one C/L state
/// (the binding-state log in `ckt_trunc`).
struct TerrDetail {
    del: f64,
    tol: f64,
    volt_tol: f64,
    charge_tol: f64,
    diff0: f64,
}

impl TranRun {
    /// Build the run state from the netlist. `ext_idx` maps the external
    /// node names to their row indices, `branch_full` the branch slots in
    /// full-system coordinates (branch index + prime count), `n_prime` the
    /// prime-node count (the pinning split).
    pub(crate) fn new(
        circuit: &Circuit,
        ext_idx: &HashMap<&str, usize>,
        branch_full: &[Option<usize>],
        n_prime: usize,
        spec: &TranSpec,
    ) -> Self {
        let opts = &circuit.options;
        let mut caps = Vec::new();
        let mut inds = Vec::new();
        let mut srcs = Vec::new();
        // Inductor name -> slot in `inds`, for the `K` pair resolution.
        let mut ind_slot: HashMap<String, usize> = HashMap::new();
        // The state-ring slots are per device type (C `cktsetup.c:100-106`:
        // `DEVsetup` per type consumes slots from a running counter): all
        // caps first, then all inds — regardless of the netlist order of
        // the lines. So the ind slots need the *total* cap count.
        let n_caps_total = circuit
            .devices
            .iter()
            .filter(|d| matches!(d, Device::Lin(el) if el.kind == ElementKind::C))
            .count();
        let mut n_caps = 0usize;
        let mut n_inds = 0usize;
        for (di, d) in circuit.devices.iter().enumerate() {
            if let Device::Lin(el) = d {
                match el.kind {
                    ElementKind::C => {
                        let q = 2 * n_caps;
                        caps.push(CapState {
                            pos: node_idx(ext_idx, &el.node_a),
                            neg: node_idx(ext_idx, &el.node_b),
                            cap: el.value,
                            q,
                            ccap: q + 1,
                            init_cond: 0.0,
                            name: el.name.clone(),
                        });
                        n_caps += 1;
                    }
                    ElementKind::L => {
                        let flux = 2 * n_caps_total + 2 * n_inds;
                        // The branch slot is always present for an `L`.
                        let br = branch_full[di].unwrap_or(0);
                        ind_slot.insert(el.name.clone(), n_inds);
                        inds.push(IndState {
                            br,
                            ind: el.value,
                            flux,
                            volt: flux + 1,
                            init_cond: 0.0,
                            name: el.name.clone(),
                        });
                        n_inds += 1;
                    }
                    ElementKind::V => {
                        let br = branch_full[di].unwrap_or(0);
                        srcs.push(SrcState {
                            is_v: true,
                            f0: el.value,
                            func: el.func.clone(),
                            name: el.name.clone(),
                            br,
                            pos: None,
                            neg: None,
                            cur_value: el.value,
                        });
                    }
                    ElementKind::I => {
                        srcs.push(SrcState {
                            is_v: false,
                            f0: el.value,
                            func: el.func.clone(),
                            name: el.name.clone(),
                            br: 0,
                            pos: node_idx(ext_idx, &el.node_a),
                            neg: node_idx(ext_idx, &el.node_b),
                            cur_value: el.value,
                        });
                    }
                    ElementKind::R => {}
                }
            }
        }
        // The mutual pairs (R21): every `K` line expands pairwise (C
        // `inpcom.c:7124-7161`: all unordered pairs `i<j` of the listed
        // inductors), each pair getting `M = k·√(|L1·L2|)` (C
        // `muttemp.c:56`). The references resolve by device name — the
        // parse post-pass validated them, an unresolvable name is skipped
        // defensively (such a deck never reaches the solve).
        let mut muts = Vec::new();
        for d in &circuit.devices {
            let Device::Mutual(k) = d else {
                continue;
            };
            let slots: Vec<usize> = k
                .inds
                .iter()
                .filter_map(|n| ind_slot.get(n.as_str()).copied())
                .collect();
            for (a, &ia) in slots.iter().enumerate() {
                for &ib in slots.get(a + 1..).unwrap_or(&[]) {
                    let m = k.k * (inds[ia].ind * inds[ib].ind).abs().sqrt();
                    muts.push(MutState {
                        br1: inds[ia].br,
                        br2: inds[ib].br,
                        i1: ia,
                        i2: ib,
                        m,
                    });
                }
            }
        }
        // The `.ic` pins (node-indexed) and the capacitor `CAPgetic`
        // initial conditions (uic only; without `uic` the op solution —
        // which includes the pinning — is the history, see the contract).
        let ic_pins: Vec<IcPin> = circuit
            .ics
            .iter()
            .filter_map(|(name, value)| {
                ext_idx.get(name.as_str()).map(|&node| IcPin {
                    node,
                    value: *value,
                })
            })
            .collect();
        if spec.uic {
            for c in caps.iter_mut() {
                let vp = c.pos.map(|i| {
                    circuit
                        .ics
                        .iter()
                        .find(|(n, _)| ext_idx.get(n.as_str()) == Some(&i))
                        .map(|(_, v)| *v)
                        .unwrap_or(0.0)
                });
                let vn = c.neg.map(|i| {
                    circuit
                        .ics
                        .iter()
                        .find(|(n, _)| ext_idx.get(n.as_str()) == Some(&i))
                        .map(|(_, v)| *v)
                        .unwrap_or(0.0)
                });
                // `CAPgetic` (`capgetic.c:29-31`): only for a cap without
                // a device `ic=` (never parsed in rgspice, so always).
                c.init_cond = vp.unwrap_or(0.0) - vn.unwrap_or(0.0);
            }
        }

        // maxStep (`traninit.c:29-34`): Tmax if > 0, else
        // MIN(tstep, (tstop − tstart)/50).
        let max_step = if spec.tmax > 0.0 {
            spec.tmax
        } else {
            let span = (spec.tstop - spec.tstart) / 50.0;
            if spec.tstep < span {
                spec.tstep
            } else {
                span
            }
        };
        let delmin = 1e-11 * max_step;
        let min_break = max_step * 5e-5;
        // delta₀ (`dctran.c:199`): MIN(tstop/100, tstep)/10.
        let delta = (spec.tstop / 100.0).min(spec.tstep) / 10.0;
        let n_states = 2 * n_caps + 2 * n_inds;
        let n_buf = (2).max(usize::try_from(opts.max_ord).unwrap_or(2)) + 2;
        Self {
            caps,
            inds,
            muts,
            srcs,
            ic_pins,
            states: vec![vec![0.0; n_states]; n_buf],
            firsttime: true,
            seeded: false,
            tstep: spec.tstep,
            tstop: spec.tstop,
            tstart: spec.tstart,
            uic: spec.uic,
            max_step,
            delmin,
            min_break,
            itl4: opts.itl4,
            max_ord: opts.max_ord,
            method: opts.method,
            xmu: opts.xmu,
            chgtol: opts.chgtol,
            trtol: opts.trtol,
            abstol: opts.abstol,
            reltol: opts.reltol,
            split: ext_idx.len() + n_prime,
            time: 0.0,
            delta,
            order: 1,
            delta_old: [max_step; 7],
            save_delta: spec.tstop / 50.0,
            breaks: vec![0.0, spec.tstop],
            ag: [0.0; 7],
            times: Vec::new(),
            snapshots: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// The `.tran` load hook (`circuit.rs::load`): the source-time patches
    /// (every load), the C/L companion seeds and stamps (outside the
    /// pre-tran op) and the `.ic` pinning (pre-tran op, non-uic only,
    /// last). Mirrors `vsrcload.c`/`isrcload.c`, `capload.c`,
    /// `indload.c` and `cktload.c`/`ZeroNoncurRow`.
    pub(crate) fn load_hook(
        &mut self,
        rhs_old: &[f64],
        src_fact: f64,
        tran_op: bool,
        a: &mut crate::lu::Dense,
        b: &mut [f64],
    ) {
        // The source functions evaluate at the current time; during the
        // pre-tran op C takes the function branch with `time = 0`
        // (`MODETRANOP & MODEDC` is true — `MODEDC = 0x70` masks it —
        // `vsrcload.c:85-89`).
        let t_eval = if tran_op { 0.0 } else { self.time };
        for s in self.srcs.iter_mut() {
            // The C total stamped at this load (`vsrcload.c:472-478`,
            // `isrcload.c:455-461`): the function (or DC) value, scaled by
            // `srcFact` under the pre-tran op only. The plain-`I` quirk
            // (docs "S3 — source functions"): the `I` default branch
            // already carries `srcFact` (`isrcload.c:69`) and the
            // `MODETRANOP` branch applies it again — `dcValue·srcFact²`.
            let total = match s.func.as_ref() {
                Some(f) => {
                    let v = f.eval(t_eval, self.tstep, self.tstop, &s.name, &mut self.warnings);
                    if tran_op {
                        v * src_fact
                    } else {
                        v
                    }
                }
                None if s.is_v => {
                    if tran_op {
                        s.f0 * src_fact
                    } else {
                        s.f0
                    }
                }
                None => {
                    if tran_op {
                        s.f0 * src_fact * src_fact
                    } else {
                        s.f0 * src_fact
                    }
                }
            };
            // The base stamp carries `f0·srcFact` (`mna.rs:104,119-122`
            // plus the `srcFact` scaling of the base rhs); inject the delta
            // so the load reproduces the C total.
            let delta = total - s.f0 * src_fact;
            if s.is_v {
                // The branch row is dedicated to this source, so the delta
                // lands the C total.
                b[s.br] += delta;
            } else {
                // `isrcload.c:460-461`: the stamp is additive at the nodes.
                if let Some(p) = s.pos {
                    b[p] += delta;
                }
                if let Some(n) = s.neg {
                    b[n] -= delta;
                }
                // `ISRCcurrent = m·value` (`isrcload.c:465`).
                s.cur_value = total;
            }
        }

        if !tran_op {
            // The `MODEINITTRAN` first-step window: the first load of the
            // first timepoint (and of its retries) applies the `state1`
            // copies and the `initCond` seed; later loads (and later
            // timepoints) are pure FLOAT.
            let init_tran = self.firsttime && !self.seeded;
            if init_tran {
                self.seeded = true;
            }
            for c in self.caps.iter_mut() {
                // `capload.c:32-51`: the init phase (the pre-tran op's
                // `MODEDC & MODEINITJCT`, or `uic & MODEINITTRAN`) seeds
                // `vcap` from `initCond`; otherwise from the `rhs_old`
                // difference.
                let vcap = if init_tran && self.uic {
                    c.init_cond
                } else {
                    let vp = c.pos.map(|i| rhs_old[i]).unwrap_or(0.0);
                    let vn = c.neg.map(|i| rhs_old[i]).unwrap_or(0.0);
                    vp - vn
                };
                let q0 = c.cap * vcap;
                self.states[0][c.q] = q0;
                if init_tran {
                    self.states[1][c.q] = q0;
                }
                // `NIintegrate` (`niinteg.c:23-70`): trap orders 1/2 as
                // before; GEAR sums the whole state ring
                // (`niinteg.c:42-64`, no `ccap_prev` term).
                let ccap0 = match (self.method, self.order) {
                    (Method::Gear, _) => {
                        let mut sum = 0.0;
                        for i in 0..=usize::try_from(self.order).unwrap_or(1) {
                            sum += self.ag[i] * self.states[i][c.q];
                        }
                        sum
                    }
                    (Method::Trap, 1) => {
                        self.ag[0] * self.states[0][c.q] + self.ag[1] * self.states[1][c.q]
                    }
                    (Method::Trap, _) => {
                        -self.states[1][c.ccap] * self.ag[1]
                            + self.ag[0] * (self.states[0][c.q] - self.states[1][c.q])
                    }
                };
                self.states[0][c.ccap] = ccap0;
                if init_tran {
                    self.states[1][c.ccap] = ccap0;
                }
                let ceq = ccap0 - self.ag[0] * self.states[0][c.q];
                let geq = self.ag[0] * c.cap;
                // `capload.c:74-79`: C stamps all four cross terms
                // unconditionally — safe there because ground is the dummy
                // row/col 0. rgspice guards them so a grounded terminal
                // never corrupts a diagonal.
                if let Some(p) = c.pos {
                    a.add(p, p, geq);
                    b[p] -= ceq;
                    if let Some(n) = c.neg {
                        a.add(p, n, -geq);
                        a.add(n, p, -geq);
                        a.add(n, n, geq);
                        b[n] += ceq;
                    }
                } else if let Some(n) = c.neg {
                    a.add(n, n, geq);
                    b[n] += ceq;
                }
            }
            // The mutual flux-seed additions (R21; C `indload.c:61-78`):
            // every pair adds `M·i(other)` from the previous iterate to
            // each partner's flux (the uic first-step window uses the
            // partner's `initCond`, always 0 in rgspice). The terms read
            // `rhs_old` only, so the per-inductor order is irrelevant (as
            // in C).
            let mut flux_add = vec![0.0f64; self.inds.len()];
            for mu in &self.muts {
                let (v1, v2) = if init_tran && self.uic {
                    (self.inds[mu.i1].init_cond, self.inds[mu.i2].init_cond)
                } else {
                    (rhs_old[self.inds[mu.i1].br], rhs_old[self.inds[mu.i2].br])
                };
                flux_add[mu.i1] += mu.m * v2;
                flux_add[mu.i2] += mu.m * v1;
            }
            for (li, l) in self.inds.iter_mut().enumerate() {
                // `indload.c:41-49`: the flux seed — `(L/m)·initCond` under
                // `uic & MODEINITTRAN`, else `(L/m)·rhsOld[brEq]` (m = 1;
                // `indinit.c` has no `DEVsetic`, so `initCond` is always 0).
                // The seed is gated by `!(MODEDC|MODEINITPRED)` in C — i.e.
                // every tran load, the pre-tran op and `.op` excluded — so
                // rgspice seeds on every load outside the pre-tran op (the
                // contract's first-step history: the op solution for
                // non-uic, 0 for uic). The mutual terms (R21) add on top.
                let flux0 = if init_tran && self.uic {
                    l.ind * l.init_cond
                } else {
                    l.ind * rhs_old[l.br]
                } + flux_add[li];
                self.states[0][l.flux] = flux0;
                if init_tran {
                    self.states[1][l.flux] = flux0;
                }
                // `NIintegrate` for the inductor (`newmind = L/m`): the
                // GEAR sum runs over the flux states (`niinteg.c:42-64`).
                let ccap0 = match (self.method, self.order) {
                    (Method::Gear, _) => {
                        let mut sum = 0.0;
                        for i in 0..=usize::try_from(self.order).unwrap_or(1) {
                            sum += self.ag[i] * self.states[i][l.flux];
                        }
                        sum
                    }
                    (Method::Trap, 1) => {
                        self.ag[0] * self.states[0][l.flux] + self.ag[1] * self.states[1][l.flux]
                    }
                    (Method::Trap, _) => {
                        -self.states[1][l.volt] * self.ag[1]
                            + self.ag[0] * (self.states[0][l.flux] - self.states[1][l.flux])
                    }
                };
                let ag0 = self.ag[0];
                self.states[0][l.volt] = ccap0;
                if init_tran {
                    self.states[1][l.volt] = ccap0;
                }
                let veq = ccap0 - ag0 * self.states[0][l.flux];
                let req = ag0 * l.ind;
                // Only the branch row is stamped; the KCL ±1 rows are in
                // the base matrix (`mna.rs`).
                b[l.br] += veq;
                a.add(l.br, l.br, -req);
            }
            // The mutual off-diagonal stamp (R21; C `indload.c:80-81`):
            // `A[br1][br2] −= M·ag[0]` and `A[br2][br1] −= M·ag[0]`
            // (`ag[0]` = `CKTag[0]` of the current step); the branch rows
            // themselves are unchanged.
            for mu in &self.muts {
                let t = mu.m * self.ag[0];
                a.add(mu.br1, mu.br2, -t);
                a.add(mu.br2, mu.br1, -t);
            }
        }

        // The `.ic` pinning (`cktload.c:107-160`, `ZeroNoncurRow`): only
        // in the pre-tran op and only without `uic` (with `uic` the op is
        // skipped, so nothing to pin). Runs last.
        if tran_op && !self.uic && !self.ic_pins.is_empty() {
            for pin in &self.ic_pins {
                let row = pin.node;
                for j in 0..self.split {
                    a.set(row, j, 0.0);
                }
                let mut has_nonzero = false;
                for j in self.split..a.n() {
                    if a.get(row, j) != 0.0 {
                        has_nonzero = true;
                        break;
                    }
                }
                if has_nonzero {
                    b[row] = 1e10 * pin.value;
                    a.add_diag(row, 1e10);
                } else {
                    b[row] = pin.value;
                    a.set(row, row, 1.0);
                }
            }
        }
    }

    /// Rotate the state ring once per timepoint (C `dctran.c:742-746`:
    /// `temp = states[maxOrder+1]`, then `states[i+1] ← states[i]` for
    /// `i = maxOrder..0`, then `states[0] = temp` — a right-rotation of
    /// the window `states[0..=maxOrder+1]`; `states[maxOrder+2]` and
    /// beyond are never touched).
    fn rotate_states(&mut self) {
        let w = usize::try_from(self.max_ord).unwrap_or(2);
        self.states[..w + 2].rotate_right(1);
    }

    /// Copy `states[0]` into `states[1]` (the driver's first-timepoint
    /// seeding, `dctran.c:392-395`).
    pub(crate) fn seed_state1(&mut self) {
        let state0 = self.states[0].clone();
        self.states[1].clone_from(&state0);
    }

    /// The `i(Cn)` report values: the companion current `state0[ccap]` of
    /// the last load (C `capask.c:71-79`).
    pub(crate) fn cap_currents(&self) -> Vec<f64> {
        self.caps.iter().map(|c| self.states[0][c.ccap]).collect()
    }

    /// The `i(In)` report values: the last load's stored source value of
    /// the current sources, in netlist order (C `isrcask.c:95-96` returns
    /// the last load's stored `m·value`).
    pub(crate) fn src_cur_values(&self) -> Vec<f64> {
        self.srcs
            .iter()
            .filter(|s| !s.is_v)
            .map(|s| s.cur_value)
            .collect()
    }

    /// `CKTtrunc` (`ckttrunc.c:20-57`, classic `newtrunc = 0`): the
    /// truncation-error step estimate. `timetemp = HUGE`; every C/L state
    /// runs `CKTterr` (MIN); the result is `MIN(2·delta, timetemp)`. A
    /// circuit without C/L doubles the step.
    fn ckt_trunc(&self) -> f64 {
        let mut timetemp = f64::MAX;
        let mut bind: Option<(usize, TerrDetail)> = None;
        for (i, c) in self.caps.iter().enumerate() {
            let d = self.ckt_terr(c.q, c.ccap);
            if d.del < timetemp {
                timetemp = d.del;
                bind = Some((i, d));
            }
        }
        for (i, l) in self.inds.iter().enumerate() {
            let d = self.ckt_terr(l.flux, l.volt);
            if d.del < timetemp {
                timetemp = d.del;
                bind = Some((self.caps.len() + i, d));
            }
        }
        // R24 diagnostic (temporary): the binding state of the truncation
        // estimate — which C/L limits the step and with which components.
        if std::env::var_os("RGSPICE_TRUNC_DEBUG").is_some() {
            if let Some((i, d)) = bind {
                let name = if i < self.caps.len() {
                    self.caps[i].name.as_str()
                } else {
                    self.inds[i - self.caps.len()].name.as_str()
                };
                eprintln!(
                    "TRUNCDBG bind={} (caps={}, {}, name={}) timetemp={:.6e} delta={:.6e} tol={:.6e} volttol={:.6e} chargetol={:.6e} diff0={:.6e} order={}",
                    i,
                    if i < self.caps.len() { "cap" } else { "ind" },
                    i,
                    name,
                    timetemp,
                    self.delta,
                    d.tol,
                    d.volt_tol,
                    d.charge_tol,
                    d.diff0,
                    self.order
                );
            }
        }
        (2.0 * self.delta).min(timetemp)
    }

    /// `CKTterr` (`cktterr.c:13-78`) for one C/L state (`q` = the charge
    /// slot, `ccap` = the companion slot).
    fn ckt_terr(&self, q: usize, ccap: usize) -> TerrDetail {
        let s0 = &self.states[0];
        let s1 = &self.states[1];
        let volttol = self.abstol + self.reltol * s0[ccap].abs().max(s1[ccap].abs());
        let charge = s0[q].abs().max(s1[q].abs());
        let chargetol = self.reltol * charge.max(self.chgtol) / self.delta;
        let tol = volttol.max(chargetol);
        // Divided differences over `states[0..=order+1]` with the
        // `deltaOld` history (`cktterr.c:44-59`): the seed loop covers
        // `order+1` too — the inner difference reads `diff[i+1]`.
        let mut diff = vec![0.0f64; (self.order as usize) + 2];
        for i in (0..=(self.order as usize + 1)).rev() {
            diff[i] = self.states[i][q];
        }
        let mut deltmp = self.delta_old[..(self.order as usize + 1)].to_vec();
        let mut j = self.order as usize;
        loop {
            for i in 0..=j {
                diff[i] = (diff[i] - diff[i + 1]) / deltmp[i];
            }
            if j == 0 {
                break;
            }
            j -= 1;
            for i in 0..=j {
                deltmp[i] = deltmp[i + 1] + self.delta_old[i];
            }
        }
        // Method-dependent factor (`cktterr.c:24-35`, `:60-67`): trap →
        // `trapCoeff[order−1]` (the C literal `0.08333333333` for order
        // 2, not the exact 1/12); gear → `gearCoeff[order−1]`.
        let factor = match (self.method, self.order) {
            (Method::Gear, o) => GEAR_COEFF[usize::try_from(o).unwrap_or(1) - 1],
            (_, 1) => 0.5,
            (_, _) => 0.08333333333,
        };
        let mut del = self.trtol * tol / self.abstol.max(factor * diff[0].abs());
        // The order root (`:70-76`, both methods). Above order 2 the
        // ladder is unreachable through the driver (the order raise stops
        // at 2, `dctran.c:915`), but is ported as in C.
        match self.order {
            2 => del = del.sqrt(),
            3 => del = del.cbrt(),
            o if o > 3 => del = (del.ln() / f64::from(o)).exp(),
            _ => {}
        }
        TerrDetail {
            del,
            tol,
            volt_tol: volttol,
            charge_tol: chargetol,
            diff0: diff[0],
        }
    }

    /// `NIcomCof` (`nicomcof.c:32-122`): the integration coefficients of
    /// the current step. Trap: order 1 = backward Euler
    /// (`ag = [1/h, −1/h]`), order 2 = the theta method
    /// (`nicomcof.c:42-45`, `ag = [1/(h·(1−xmu)), xmu/(1−xmu)]`):
    /// `xmu = 0.5` (default) is the trapezoid (`[2/h, 1]`), `xmu = 0`
    /// backward Euler, and `xmu < 0.5` damps the stiff modes the
    /// non-dissipative trapezoid preserves (R20).
    /// GEAR (R20): the BDF corrector-matrix build + LU
    /// (`nicomcof.c:65-115`); order 1 falls through to the same block
    /// (C's case 1 is commented out) and reduces to backward Euler,
    /// because `delta_old[0] = h` at this point (`dctran.c:740,763`).
    // The GEAR loops keep the C index structure of `nicomcof.c:67-115`
    // (matrix build, LU, substitutions) so the 1:1 correspondence with
    // the reference stays readable; an iterator rewrite would obscure it.
    #[allow(clippy::needless_range_loop)]
    fn ni_com_cof(&mut self) {
        let h = self.delta;
        match self.method {
            Method::Trap => {
                // C writes only `CKTag[0..1]` for trap; the upper slots
                // are never read there. Order 2 is the theta method
                // (`nicomcof.c:42-45`): `xmu = 0.5` is the trapezoid,
                // `xmu = 0` backward Euler, `xmu < 0.5` damps stiff modes.
                let (a0, a1) = match self.order {
                    1 => (1.0 / h, -1.0 / h),
                    _ => (1.0 / (h * (1.0 - self.xmu)), self.xmu / (1.0 - self.xmu)),
                };
                self.ag[0] = a0;
                self.ag[1] = a1;
            }
            Method::Gear => {
                let mut ag = [0.0f64; 7];
                ag[1] = -1.0 / h;
                let order = usize::try_from(self.order).unwrap_or(1);
                // The corrector matrix (`nicomcof.c:67-85`): row 0 all
                // ones, column 0 (rows 1..=order) zero, and
                // `mat[j][i] = (Σ_{k<i} delta_old[k] / h)^j`. The C
                // comment at `:71-77` explains the ratio scaling (h^7
                // would underflow).
                let mut mat = vec![vec![0.0f64; order + 1]; order + 1];
                for i in 0..=order {
                    mat[0][i] = 1.0;
                }
                let mut arg = 0.0;
                for i in 1..=order {
                    arg += self.delta_old[i - 1];
                    let mut arg1 = 1.0;
                    for j in 1..=order {
                        arg1 *= arg / h;
                        mat[j][i] = arg1;
                    }
                }
                // No-pivoting LU (`:94-101`); the first column is the
                // special case `1 0 0 …`, so both loops start at 1.
                for i in 1..=order {
                    for j in (i + 1)..=order {
                        mat[j][i] /= mat[i][i];
                        for k in (i + 1)..=order {
                            mat[j][k] -= mat[j][i] * mat[i][k];
                        }
                    }
                }
                // Forward substitution (`:103-107`).
                for i in 1..=order {
                    for j in (i + 1)..=order {
                        ag[j] -= mat[j][i] * ag[i];
                    }
                }
                // Backward substitution (`:109-115`).
                ag[order] /= mat[order][order];
                for i in (0..order).rev() {
                    for j in (i + 1)..=order {
                        ag[i] -= mat[i][j] * ag[j];
                    }
                    ag[i] /= mat[i][i];
                }
                self.ag = ag;
            }
        }
    }

    /// `CKTsetBreak` (`cktsetbk.c:20-110`): add a breakpoint. Ignored when
    /// ULP-close to the current time; a breakpoint in the past is a panic
    /// (unreachable from the driver). Close-together breakpoints replace
    /// or skip per the C rules.
    fn set_break(&mut self, time: f64) {
        if almost_equal_ulps(time, self.time, 3) {
            return;
        }
        if self.time > time {
            // C panics ("breakpoint in the past"); the driver never sets a
            // past breakpoint, so this is unreachable.
            return;
        }
        for (i, &bk) in self.breaks.iter().enumerate() {
            if bk > time {
                if bk - time <= self.min_break {
                    // Don't modify the final-time breakpoint.
                    if bk == self.tstop {
                        return;
                    }
                    self.breaks[i] = time;
                    return;
                }
                if i > 0 && time - self.breaks[i - 1] <= self.min_break {
                    return;
                }
                self.breaks.insert(i, time);
                return;
            }
        }
        // Beyond the end: skip when close to the last breakpoint.
        if let Some(&last) = self.breaks.last() {
            if time - last <= self.min_break {
                return;
            }
        }
        self.breaks.push(time);
    }

    /// `CKTclrBreak` (`cktclrbk.c:24-36`): drop the head breakpoint (the
    /// size-≤2 case collapses to `[breaks[1], tstop]`).
    fn clear_break(&mut self) {
        if self.breaks.len() > 2 {
            self.breaks.remove(0);
        } else if self.breaks.len() >= 2 {
            self.breaks[0] = self.breaks[1];
            self.breaks[1] = self.tstop;
        }
    }
}

/// The external-node index of a node reference (`None` for ground).
fn node_idx(ext_idx: &HashMap<&str, usize>, n: &NodeRef) -> Option<usize> {
    match n {
        NodeRef::Ground => None,
        NodeRef::Named(name) => ext_idx.get(name.as_str()).copied(),
    }
}

/// The `.tran` run state, mutably (always present in a transient run:
/// `NonlinearCircuit::new` populates it from the netlist's `.tran`).
fn tran_mut(nc: &mut NonlinearCircuit) -> Result<&mut TranRun> {
    nc.tran
        .as_mut()
        .ok_or_else(|| Error::new("internal: '.tran' run without run state"))
}

/// The `.tran` run state, immutably (see [`tran_mut`]).
fn tran_ref(nc: &NonlinearCircuit) -> Result<&TranRun> {
    nc.tran
        .as_ref()
        .ok_or_else(|| Error::new("internal: '.tran' run without run state"))
}

/// The progress-callback throttle (R22): a further sample only once the
/// simulated time has advanced by this fraction of `Tstop` since the
/// previous sample (the first sample at t = 0 is unconditional).
const PROGRESS_STEP: f64 = 0.01;

/// The `.tran` driver (`dctran.c`): the pre-tran op, the initialization,
/// the t = 0 dump and the nextTime/trial loop with the truncation control.
/// `progress` (R22, optional) observes the run: a first sample at t = 0,
/// then one per `PROGRESS_STEP`·`Tstop` of simulated-time advance.
/// Returns the accepted timepoints and their snapshots.
pub(crate) fn run(
    circuit: &Circuit,
    mut progress: Option<&mut dyn FnMut(TranProgress)>,
) -> Result<TranSolution> {
    let spec = match circuit.tran {
        Some(s) => s,
        None => {
            return Err(Error::new(
                "internal: '.tran' run without a '.tran' specification",
            ));
        }
    };
    let mut nc = NonlinearCircuit::new(circuit)?;

    // `CKTic` (`cktic.c:13-84`): zero the rhs, seed `rhs`/`rhs_old` from
    // the `.ic` pairs. (The parser drops unknown-node `.ic` pairs with a
    // warning, so every pair here names an external node.)
    nc.rhs = vec![0.0; nc.n];
    nc.rhs_old = vec![0.0; nc.n];
    for (name, value) in &circuit.ics {
        if let Some(i) = nc.node_names.iter().position(|n| n == name) {
            nc.rhs[i] = *value;
            nc.rhs_old[i] = *value;
        }
    }
    // The pre-tran op (`dctran.c:311-314`): `MODETRANOP | MODEINITJCT`
    // (no `MODEDCOP`, so the sources take the function/default branch at
    // t = 0). Without `uic` the full op chain; with `uic` the `niiter`
    // short-circuit (swap, one load, done).
    nc.tran_op = true;
    nc.uic = spec.uic;
    nc.phase = Phase::Jct;
    let converged = if spec.uic {
        matches!(nc.niiter(nc.itl1), NiResult::Converged)
    } else {
        nc.op_chain(nc.itl1)
    };
    // An expression-evaluation error outranks the convergence check.
    if let Some(e) = nc.eval_error {
        return Err(e);
    }
    if !converged {
        return Err(Error::new("operating point did not converge"));
    }
    nc.tran_op = false;

    // The initialization block (`dctran.c:356-395`): order 1, `deltaOld`
    // at maxStep, `saveDelta`, the state ring seeding (`states[1] ←
    // states[0]` — the pre-tran op solution for non-uic, 0 for uic).
    if let Some(tr) = nc.tran.as_mut() {
        tr.seed_state1();
    }

    // The nextTime/trial loop. The t = 0 point is dumped by the first
    // `nextTime` entry (non-uic: `time >= tstart` at time = 0 —
    // `dctran.c:496-499`); there is no separate pre-loop dump.
    // `-inf` makes the first loop iteration emit the t = 0 sample (R22).
    let mut last_progress = f64::NEG_INFINITY;
    loop {
        // nextTime (`dctran.c:429-628`).
        let (dump, end) = {
            // `rhs_accepted ← rhs` (NEWRETRY, `dctran.c:448-454`).
            nc.rhs_accepted.clone_from(&nc.rhs);
            let tr = tran_mut(&mut nc)?;
            // The stale-breakpoint clear (strict `>`, `dctran.c:456-457`).
            if tr.time > tr.breaks[0] {
                tr.clear_break();
            }
            // The dump gate (`dctran.c:496-499`): `(uic && time > 0 &&
            // time >= tstart) || (!uic && time >= tstart)` — simplified to
            // `time >= tstart && (!uic || time > 0)`.
            let dump = tr.time >= tr.tstart && (!tr.uic || tr.time > 0.0);
            // The end check (`dctran.c:515-516`).
            let end = tr.time >= tr.tstop || almost_equal_ulps(tr.time, tr.tstop, 100);
            (dump, end)
        };
        // The progress callback (R22): the first sample at t = 0 (so the
        // consumer learns `Tstop` before any step), then one per
        // `PROGRESS_STEP`·`Tstop` of simulated-time advance. The callback
        // observes only; it cannot abort the run.
        if let (Some(cb), Some(tr)) = (progress.as_mut(), nc.tran.as_ref()) {
            if tr.time - last_progress >= PROGRESS_STEP * tr.tstop {
                cb(TranProgress {
                    time: tr.time,
                    tstop: tr.tstop,
                    points: tr.times.len(),
                });
                last_progress = tr.time;
            }
        }
        if dump {
            let time = tran_ref(&nc)?.time;
            let snap = build_snapshot(&nc, time, circuit)?;
            let tr = tran_mut(&mut nc)?;
            tr.times.push(time);
            tr.snapshots.push(snap);
        }
        let done = if end {
            true
        } else {
            let tr = tran_mut(&mut nc)?;
            // resume (`dctran.c:561`): limit the step.
            tr.delta = tr.delta.min(tr.max_step);
            // The breakpoint handling (`dctran.c:569-628`).
            let at_break = almost_equal_ulps(tr.time, tr.breaks[0], 100)
                || tr.breaks[0] - tr.time <= tr.delmin;
            if at_break {
                tr.order = 1;
                let lim = 0.1 * tr.save_delta.min(tr.breaks[1] - tr.breaks[0]);
                tr.delta = tr.delta.min(lim);
                if tr.firsttime {
                    if tr.uic {
                        tr.set_break(tr.tstep);
                    }
                    tr.delta /= 10.0;
                }
                tr.delta = tr.delta.max(2.0 * tr.delmin);
            } else if tr.time + tr.delta >= tr.breaks[0] {
                tr.save_delta = tr.delta;
                tr.delta = tr.breaks[0] - tr.time;
            } else if tr.time + 1.9 * tr.delta > tr.breaks[0] {
                tr.save_delta = tr.delta;
                tr.delta = (tr.breaks[0] - tr.time) / 2.0;
            }
            false
        };
        if done {
            break;
        }

        // The per-timepoint shift and rotation (`dctran.c:738-746`).
        {
            let tr = tran_mut(&mut nc)?;
            for i in (0..6).rev() {
                tr.delta_old[i + 1] = tr.delta_old[i];
            }
            tr.delta_old[0] = tr.delta;
            tr.rotate_states();
        }

        // The trial loop (`dctran.c:749-1007`).
        loop {
            let old_delta = {
                let tr = tran_mut(&mut nc)?;
                // The INITTRAN window opens for every trial (the driver
                // resets `seeded`; the hook's first load consumes it).
                tr.seeded = false;
                let old_delta = tr.delta;
                tr.time += tr.delta;
                tr.delta_old[0] = tr.delta;
                tr.ni_com_cof();
                old_delta
            };
            // Every trial is a fresh `NIiter` (`niiter.c:74-84`,
            // `dctran.c:806-834`): a failed expression evaluation aborts
            // only that trial, and the retry re-evaluates from the
            // restored accepted state. C keeps no error state between
            // calls, so `eval_error` is cleared per trial — a sticky
            // error would turn one transient domain crossing into an
            // endless chain of instant `Singular` results until the
            // two-strikes rule fires the "timestep too small" error.
            nc.eval_error = None;
            nc.phase = Phase::Float;
            let itl4 = tran_ref(&nc)?.itl4;
            let result = nc.niiter(itl4);
            // TEMPORARY R24 root-cause diagnostic (gated, remove before finish):
            // per-trial time/delta/outcome/eval-error around the collapse.
            if std::env::var_os("RGSPICE_TRAN_DEBUG").is_some() {
                let (t, d, od, ee, bad) = {
                    let tr = tran_ref(&nc)?;
                    (
                        tr.time,
                        tr.delta,
                        old_delta,
                        nc.eval_error
                            .as_ref()
                            .map(|e| format!("{} @line {:?}", e.message, e.line)),
                        nc.rhs.iter().any(|v| v.is_nan() || v.is_infinite()),
                    )
                };
                eprintln!(
                    "TRANDBG t={t} delta={d:e} old_delta={od:e} result={result:?} eval_err={ee:?} rhs_bad={bad}"
                );
                // R24 step 1: Newton convergence order on converged trials —
                // the per-iteration max_dx sequence (quadratic decay
                // dx_{k+1} ~ c*dx_k^2 vs. a constant ratio indicates a
                // Jacobian that does not match the residual).
                if matches!(result, NiResult::Converged) && !nc.dbg_profile.is_empty() {
                    let dxs: Vec<String> = nc
                        .dbg_profile
                        .iter()
                        .map(|&(_, dx, _, _, _)| format!("{dx:.3e}"))
                        .collect();
                    eprintln!(
                        "CONVPROF t={t} iters={} dx=[{}]",
                        nc.dbg_profile.len(),
                        dxs.join(",")
                    );
                }
            }

            // The post-NIiter state handling (`dctran.c:793-799`).
            {
                let tr = tran_mut(&mut nc)?;
                if tr.firsttime {
                    let state1 = tr.states[1].clone();
                    tr.states[2].clone_from(&state1);
                    tr.states[3].clone_from(&state1);
                }
            }

            // The outcome dispatch.
            enum Outcome {
                Noncon,
                FirstAccept,
                Accept(f64),
                Reject(f64),
            }
            let outcome = match result {
                NiResult::Converged => {
                    if tran_ref(&nc)?.firsttime {
                        Outcome::FirstAccept
                    } else {
                        let tr = tran_ref(&nc)?;
                        let newdelta = tr.ckt_trunc();
                        if newdelta > 0.9 * tr.delta {
                            Outcome::Accept(newdelta)
                        } else {
                            Outcome::Reject(newdelta)
                        }
                    }
                }
                _ => Outcome::Noncon,
            };

            match outcome {
                Outcome::Noncon => {
                    // `dctran.c:806-834`: back up, cut the step by 8, retry
                    // from the last accepted solution. The INITTRAN reset
                    // for a first-timepoint retry (`dctran.c:831-833`) is
                    // covered by the per-trial `seeded` reset above.
                    // NEWRETRY: restore the last accepted solution.
                    nc.rhs_old.clone_from(&nc.rhs_accepted);
                    let tr = tran_mut(&mut nc)?;
                    tr.time -= tr.delta;
                    tr.delta /= 8.0;
                    tr.order = 1;
                }
                Outcome::FirstAccept => {
                    // `dctran.c:862-884`: the first timepoint is accepted
                    // without a truncation check.
                    tran_mut(&mut nc)?.firsttime = false;
                    break;
                }
                Outcome::Accept(newdelta) => {
                    // `dctran.c:894-967`: the order-raise test (re-run the
                    // truncation estimate at order 2; keep order 1 when the
                    // estimate stays within 1.05·delta — C's dead
                    // `newdelta = CKTdelta` before the re-run is dropped),
                    // then accept.
                    {
                        let tr = tran_mut(&mut nc)?;
                        let mut newdelta = newdelta;
                        if tr.order == 1 && tr.max_ord > 1 {
                            tr.order = 2;
                            newdelta = tr.ckt_trunc();
                            if newdelta <= 1.05 * tr.delta {
                                tr.order = 1;
                            }
                        }
                        tr.delta = newdelta;
                    }
                    break;
                }
                Outcome::Reject(newdelta) => {
                    // `dctran.c:972-987`: redo the step with the reduced
                    // delta.
                    let tr = tran_mut(&mut nc)?;
                    tr.time -= tr.delta;
                    tr.delta = newdelta;
                }
            }

            // The two-strikes rule (`dctran.c:992-1007`).
            let mut collapse = false;
            {
                let tr = tran_mut(&mut nc)?;
                if tr.delta <= tr.delmin {
                    if old_delta > tr.delmin {
                        tr.delta = tr.delmin;
                    } else {
                        collapse = true;
                    }
                }
            }
            if collapse {
                return Err(Error::new(
                    "timestep too small during '.tran' — circuit may be unstable or contain a loop of ideal elements",
                ));
            }
        }
    }

    let tr = nc
        .tran
        .take()
        .ok_or_else(|| Error::new("internal: '.tran' run without run state"))?;
    // The warnings: the parser warnings, the JFET `fc` clamps and the
    // run-state warnings (the SFFM/AM MDI clamps).
    let mut warnings = circuit.warnings.clone();
    warnings.extend(circuit.models.iter().filter_map(|m| match &m.def {
        crate::netlist::ModelDef::Jfet(jm) if jm.fc > 0.95 => Some(format!(
            "'{}': Depletion cap. coefficient too large, limited to .95",
            m.name
        )),
        _ => None,
    }));
    warnings.extend(tr.warnings);
    Ok(TranSolution {
        node_names: nc.node_names,
        times: tr.times,
        snapshots: tr.snapshots,
        warnings,
    })
}

/// Build one accepted-timepoint snapshot: the solution (`rhs_old`, the
/// dumped vector), the per-snapshot device currents (the last load's
/// states), the capacitor/source currents and the terminal currents
/// (re-stamped at the converged `rhs`, gated on `X` instances).
fn build_snapshot(nc: &NonlinearCircuit, time: f64, circuit: &Circuit) -> Result<TranSnapshot> {
    let x = nc.rhs_old.clone();
    let (cap_currents, src_cur_values) = {
        let tr = tran_ref(nc)?;
        (tr.cap_currents(), tr.src_cur_values())
    };
    // The nonlinear device currents: the last load's states.
    let diode_currents: Vec<f64> = nc.diodes.iter().map(|d| d.cd).collect();
    let bjt_currents: Vec<f64> = nc.bjts.iter().map(|q| q.m * q.cc).collect();
    let jfet_currents: Vec<f64> = nc.jfets.iter().map(|q| q.m * q.cdrain).collect();
    let switch_currents: Vec<f64> = nc
        .switches
        .iter()
        .map(|sw| {
            let vp = sw.pos.map(|i| x[i]).unwrap_or(0.0);
            let vn = sw.neg.map(|i| x[i]).unwrap_or(0.0);
            sw.g * (vp - vn)
        })
        .collect();
    // The expression sources: E the branch current, G the expression
    // re-evaluated at the snapshot solution (the `.op` report shape).
    let expression_currents: Vec<f64> = nc
        .expressions
        .iter()
        .map(|state| {
            if let Some(jr) = state.branch {
                Ok(x[jr])
            } else {
                eval_expression(&state.expression, &x, &nc.node_names)
                    .map_err(|e| Error::at(e.msg, state.line))
            }
        })
        .collect::<Result<Vec<_>>>()?;
    // The terminal currents (re-stamp at the converged `rhs`), gated on
    // `X` instances like the `.op` report.
    let (diode_terminals, bjt_terminals, jfet_terminals, expression_terminals) =
        if circuit.instances.is_empty() {
            (Vec::new(), Vec::new(), Vec::new(), Vec::new())
        } else {
            let (dt, bt, jt, et) = restamp_all(nc, &nc.rhs);
            (dt, bt, jt, et)
        };
    Ok(TranSnapshot {
        time,
        x,
        point: PointData {
            diode_currents: Some(diode_currents),
            bjt_currents: Some(bjt_currents),
            jfet_currents: Some(jfet_currents),
            switch_currents: Some(switch_currents),
            expression_currents: Some(expression_currents),
            diode_terminals: Some(diode_terminals),
            bjt_terminals: Some(bjt_terminals),
            jfet_terminals: Some(jfet_terminals),
            expression_terminals: Some(expression_terminals),
            cap_currents: Some(cap_currents),
            src_cur_values: Some(src_cur_values),
        },
    })
}
