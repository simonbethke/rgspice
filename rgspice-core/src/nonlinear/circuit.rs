//! The full nonlinear circuit: base-MNA extension to full-system
//! coordinates (prime nodes), the per-device states and the `CKTload
//! rebuild (base + device stamps).

use super::bjt::{load_bjt, BjtState};
use super::diode::{load_diode, DiodeState};
use super::jfet::{load_jfet, JfetState};
use super::switch::{load_switch, SwitchState};
use super::tran::TranRun;
#[cfg(test)]
use super::BenchCounters;
use super::{eval_expression, ExpressionState, Phase};
use crate::error::{Error, Result};
use crate::expression;
use crate::lu::{self, Factor};
use crate::mna;
use crate::netlist::{BjtModel, Circuit, Device, JfetModel, ModelDef, SwitchModel};

/// The full nonlinear circuit: the base (linear) MNA system extended with
/// prime nodes, the diode, BJT and switch states and the `NIiter`
/// bookkeeping.
pub(crate) struct NonlinearCircuit {
    /// Base matrix in full-system coordinates (no `diagGmin`).
    pub(super) base_full_a: lu::Dense,
    /// Base right-hand side (source-induced) in full-system coordinates.
    pub(super) base_full_b: Vec<f64>,
    /// Number of external (non-ground) nodes.
    pub(super) n_ext: usize,
    /// Number of prime nodes.
    pub(super) n_prime: usize,
    /// Total unknowns (external + prime + branch rows).
    pub(super) n: usize,
    /// External node names (first appearance); the reported nodes.
    pub(super) node_names: Vec<String>,
    /// Diode states in netlist order.
    pub(super) diodes: Vec<DiodeState>,
    /// BJT states in netlist order.
    pub(super) bjts: Vec<BjtState>,
    /// JFET states in netlist order.
    pub(super) jfets: Vec<JfetState>,
    /// Switch states in netlist order.
    pub(super) switches: Vec<SwitchState>,
    /// Behavioral expression sources in netlist order.
    pub(super) expressions: Vec<ExpressionState>,
    /// First expression-evaluation error: set by `load_expressions` on an
    /// `f`-evaluation failure; aborts the iteration (`niiter`) and is
    /// reported by `solve` before the convergence check.
    pub(super) eval_error: Option<Error>,
    /// Current-iteration solution (written by `factorize_and_solve`).
    pub(super) rhs: Vec<f64>,
    /// Previous-iteration solution.
    pub(super) rhs_old: Vec<f64>,
    /// The rhs at the last accepted timepoint (C: `rhs_accepted`): the
    /// Newton-iterate restore point when a `.tran` step is rejected.
    pub(super) rhs_accepted: Vec<f64>,
    /// Loaded matrix of the current iteration (base + diode stamps, no
    /// `diagGmin`; added at each factorization attempt).
    pub(super) a: lu::Dense,
    /// Loaded right-hand side (source-scaled base + diode `cdeq`).
    pub(super) b: Vec<f64>,
    /// Iteration phase.
    pub(super) phase: Phase,
    /// Full factorization required (C `SHOULDREORDER`).
    pub(super) should_reorder: bool,
    /// Stored row order of the last successful full factorization.
    pub(super) factor: Option<Factor>,
    /// Gmin shunt added to every diagonal entry.
    pub(super) diag_gmin: f64,
    /// `CKTgmin` (stepped by `new_gmin`).
    pub(super) gmin: f64,
    /// `CKTgshunt`.
    pub(super) gshunt: f64,
    /// Source-stepping factor applied to the whole base rhs.
    pub(super) src_fact: f64,
    /// Non-convergence count of the last `CKTload`.
    pub(super) noncon: u32,
    /// Convergence tolerances.
    pub(super) reltol: f64,
    pub(super) abstol: f64,
    pub(super) vntol: f64,
    /// `gminFactor` (ladder step factor).
    pub(super) gmin_factor: f64,
    /// `NIiter` `maxIter` of the plain and final passes.
    pub(super) itl1: i32,
    /// `NIiter` `maxIter` of the ladder passes (`dcTrcvMaxIter`).
    pub(super) itl2: i32,
    /// `numGminSteps`.
    pub(super) gmin_steps: i32,
    /// `numSrcSteps`.
    pub(super) src_steps: i32,
    /// `noOpIter` (skip the plain Newton pass).
    pub(super) noopiter: bool,
    /// `iterno` of the last `niiter` call.
    pub(super) iters: i64,
    /// `.tran` transient state (`tran.rs`); `Some` only while a transient
    /// run is in flight (the driver takes it back out when the run ends).
    pub(super) tran: Option<TranRun>,
    /// Transient pre-tran-op phase (`MODETRANOP`): set by the `.tran`
    /// driver for the pre-tran `CKTop`, `false` for a plain `.op`.
    pub(super) tran_op: bool,
    /// `uic` on the `.tran` line (the `niiter` short-circuit gate).
    pub(super) uic: bool,
    /// R24 diagnostic (gated by `RGSPICE_TRAN_DEBUG`, temporary): the
    /// per-iteration Newton profile of the current `niiter` call —
    /// `(iterno, max |rhs − rhs_old|, argmax row, top conv-excess, excess
    /// row)` for the last iterations.
    pub(super) dbg_profile: Vec<(i64, f64, usize, f64, usize)>,
    /// R24 diagnostic (temporary): the failed stage of the last
    /// `factorize_and_solve` — 0 none, 1 refactor, 2 factor-after-refactor,
    /// 3 factor (fresh), 4 non-finite solve.
    pub(super) dbg_fail_stage: u8,
    /// R24 diagnostic (temporary): `max |rhs_old|` at the start of the
    /// current `niiter` call — the trial's initial-guess magnitude (the
    /// previous accepted solution).
    pub(super) dbg_init_guess: f64,
    /// R24 diagnostic (temporary): derivative-evaluation collapses —
    /// `load_expressions` folds a failing Jacobian-AST evaluation to 0.0.
    /// Run total, count of the current `niiter` call, split by error kind
    /// (C aborts the trial on +inf but stamps NaN silently), and a
    /// per-netlist-line histogram.
    pub(super) dbg_deriv_collapse_total: u64,
    pub(super) dbg_deriv_collapse_trial: u64,
    pub(super) dbg_deriv_collapse_inf: u64,
    pub(super) dbg_deriv_collapse_nan: u64,
    pub(super) dbg_deriv_collapse_lines: std::collections::HashMap<u32, u64>,
    /// Bench timing breakdown (test builds only).
    #[cfg(test)]
    pub(super) bench: BenchCounters,
}

impl NonlinearCircuit {
    /// Build the full-system base and the diode/BJT states. The parser
    /// guarantees every nonlinear device references a declared model of
    /// the right type; the lookup errors are kept for safety.
    pub(super) fn new(circuit: &Circuit) -> Result<Self> {
        let sys = mna::assemble(circuit);
        let n_ext = sys.node_names.len();
        let ext_idx: std::collections::HashMap<&str, usize> = sys
            .node_names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.as_str(), i))
            .collect();
        let idx_of = |nr: &crate::netlist::NodeRef| -> Option<usize> {
            match nr {
                crate::netlist::NodeRef::Ground => None,
                crate::netlist::NodeRef::Named(n) => ext_idx.get(n.as_str()).copied(),
            }
        };

        let models: std::collections::HashMap<&str, &crate::netlist::DiodeModel> = circuit
            .models
            .iter()
            .filter_map(|m| match &m.def {
                ModelDef::Diode(d) => Some((m.name.as_str(), d)),
                _ => None,
            })
            .collect();
        let bjt_models: std::collections::HashMap<&str, &BjtModel> = circuit
            .models
            .iter()
            .filter_map(|m| match &m.def {
                ModelDef::Bjt(b) => Some((m.name.as_str(), b)),
                _ => None,
            })
            .collect();
        let jfet_models: std::collections::HashMap<&str, &JfetModel> = circuit
            .models
            .iter()
            .filter_map(|m| match &m.def {
                ModelDef::Jfet(j) => Some((m.name.as_str(), j)),
                _ => None,
            })
            .collect();
        let switch_models: std::collections::HashMap<&str, &SwitchModel> = circuit
            .models
            .iter()
            .filter_map(|m| match &m.def {
                ModelDef::Switch(s) => Some((m.name.as_str(), s)),
                _ => None,
            })
            .collect();

        // Prime nodes (docs: prime-node ordering): a diode contributes one
        // (model `rs != 0`); a BJT contributes up to three (`basePrime`
        // iff `rb != 0`, `emitPrime` iff `re != 0`, `collCX` iff
        // `rc != 0`), in that order per device, devices in netlist order,
        // all after the external nodes.
        let mut primes_by_device: Vec<Vec<usize>> = Vec::with_capacity(circuit.devices.len());
        let mut prime_next = n_ext;
        for d in &circuit.devices {
            let mut primes = Vec::new();
            match d {
                Device::Diode(dio) => {
                    if models
                        .get(dio.model.as_str())
                        .is_some_and(|dm| dm.rs != 0.0)
                    {
                        primes.push(prime_next);
                        prime_next += 1;
                    }
                }
                Device::Bjt(bj) => {
                    if let Some(bm) = bjt_models.get(bj.model.as_str()) {
                        if bm.rb != 0.0 {
                            primes.push(prime_next);
                            prime_next += 1;
                        }
                        if bm.re != 0.0 {
                            primes.push(prime_next);
                            prime_next += 1;
                        }
                        if bm.rc != 0.0 {
                            primes.push(prime_next);
                            prime_next += 1;
                        }
                    }
                }
                Device::Jfet(jf) => {
                    // Source prime first, then drain prime
                    // (`jfetset.c:130-173`).
                    if let Some(jm) = jfet_models.get(jf.model.as_str()) {
                        if jm.rs != 0.0 {
                            primes.push(prime_next);
                            prime_next += 1;
                        }
                        if jm.rd != 0.0 {
                            primes.push(prime_next);
                            prime_next += 1;
                        }
                    }
                }
                _ => {}
            }
            primes_by_device.push(primes);
        }
        let n_prime = prime_next - n_ext;
        let n_branches = sys.a.n() - n_ext;
        let n = n_ext + n_prime + n_branches;

        // Extend the base MNA into full-system coordinates: external rows
        // keep their index, branch rows shift by `n_prime`.
        let full = |i: usize| if i < n_ext { i } else { i + n_prime };
        let mut base_full_a = lu::Dense::zeros(n);
        let mut base_full_b = vec![0.0f64; n];
        for i in 0..sys.a.n() {
            let fi = full(i);
            for (j, &v) in sys.a.row(i).iter().enumerate() {
                if v != 0.0 {
                    base_full_a.add(fi, full(j), v);
                }
            }
        }
        for (i, &v) in sys.b.iter().enumerate() {
            if v != 0.0 {
                base_full_b[full(i)] = v;
            }
        }

        let mut diodes: Vec<DiodeState> = Vec::new();
        let mut bjts: Vec<BjtState> = Vec::new();
        let mut jfets: Vec<JfetState> = Vec::new();
        let mut switches: Vec<SwitchState> = Vec::new();
        let mut expressions: Vec<ExpressionState> = Vec::new();
        for (di, d) in circuit.devices.iter().enumerate() {
            match d {
                Device::Diode(dio) => {
                    let dm = models
                        .get(dio.model.as_str())
                        .ok_or_else(|| Error::new(format!("unknown model '{}'", dio.model)))?;
                    let pos_prime = primes_by_device[di]
                        .first()
                        .copied()
                        .or_else(|| idx_of(&dio.node_pos));
                    diodes.push(DiodeState::setup(
                        dio,
                        idx_of(&dio.node_pos),
                        idx_of(&dio.node_neg),
                        pos_prime,
                        &circuit.options,
                        dm,
                    ));
                }
                Device::Bjt(bj) => {
                    let bm = bjt_models
                        .get(bj.model.as_str())
                        .ok_or_else(|| Error::new(format!("unknown model '{}'", bj.model)))?;
                    let base = idx_of(&bj.node_base);
                    let col = idx_of(&bj.node_col);
                    let emit = idx_of(&bj.node_emit);
                    let subst = idx_of(&bj.node_subst);
                    // Prime rows of this device, pushed in the same order
                    // as the aliasing rules consume them.
                    let primes = &primes_by_device[di];
                    let mut pi = 0usize;
                    let base_prime = if bm.rb != 0.0 {
                        let p = primes[pi];
                        pi += 1;
                        Some(p)
                    } else {
                        base
                    };
                    let emit_prime = if bm.re != 0.0 {
                        let p = primes[pi];
                        pi += 1;
                        Some(p)
                    } else {
                        emit
                    };
                    let coll_cx = if bm.rc != 0.0 { Some(primes[pi]) } else { col };
                    let subst_con = if bm.subs < 0 { base_prime } else { coll_cx };
                    bjts.push(BjtState::setup(
                        bj,
                        bm,
                        &circuit.options,
                        base,
                        col,
                        emit,
                        subst,
                        base_prime,
                        emit_prime,
                        coll_cx,
                        subst_con,
                    ));
                }
                Device::Jfet(jf) => {
                    let jm = jfet_models
                        .get(jf.model.as_str())
                        .ok_or_else(|| Error::new(format!("unknown model '{}'", jf.model)))?;
                    let drain = idx_of(&jf.node_drain);
                    let gate = idx_of(&jf.node_gate);
                    let source = idx_of(&jf.node_source);
                    // Prime rows of this device, pushed source-first
                    // (`jfetset.c:130-173`); alias the main node when the
                    // resistance is 0 (C pointer-aliasing semantics).
                    let primes = &primes_by_device[di];
                    let mut pi = 0usize;
                    let source_prime = if jm.rs != 0.0 {
                        let p = primes[pi];
                        pi += 1;
                        Some(p)
                    } else {
                        source
                    };
                    let drain_prime = if jm.rd != 0.0 {
                        Some(primes[pi])
                    } else {
                        drain
                    };
                    jfets.push(JfetState::setup(
                        jf,
                        jm,
                        &circuit.options,
                        drain,
                        gate,
                        source,
                        drain_prime,
                        source_prime,
                    ));
                }
                Device::Switch(sw) => {
                    let sm = switch_models
                        .get(sw.model.as_str())
                        .ok_or_else(|| Error::new(format!("unknown model '{}'", sw.model)))?;
                    let gon = sm.ron.map(|r| 1.0 / r).unwrap_or(1.0);
                    // C `SWsetup`: the off-conductance default is a
                    // setup-time snapshot of the `gmin` option (model-level,
                    // unchanged by the `new_gmin` ladder).
                    let goff = sm.roff.map(|r| 1.0 / r).unwrap_or(circuit.options.gmin);
                    switches.push(SwitchState {
                        pos: idx_of(&sw.node_pos),
                        neg: idx_of(&sw.node_neg),
                        ctrl_pos: idx_of(&sw.node_ctrl_pos),
                        ctrl_neg: idx_of(&sw.node_ctrl_neg),
                        vt: sm.vt,
                        vh: sm.vh,
                        gon,
                        goff,
                        state_on: sw.initial_state.unwrap_or(false),
                        state: 0.0,
                        ctrl_value: 0.0,
                        g: 0.0,
                    });
                }
                Device::Expression(source) => {
                    // The branch row of an E source shifts by the
                    // prime count (full-system coordinates).
                    // Cache the Jacobian ASTs for the referenced
                    // nodes (in `node_names` order so `jsum` accumulates
                    // identically); see the `ExpressionState::jacs` doc comment.
                    let mut refs: Vec<String> = Vec::new();
                    expression::collect_node_refs(&source.expression, &mut refs);
                    let ref_set: std::collections::HashSet<&str> =
                        refs.iter().map(|s| s.as_str()).collect();
                    let mut jacs = Vec::new();
                    if !ref_set.is_empty() {
                        for name in &sys.node_names {
                            if ref_set.contains(name.as_str()) {
                                if let Some(&k) = ext_idx.get(name.as_str()) {
                                    jacs.push((
                                        k,
                                        expression::differentiate(
                                            &source.expression,
                                            &expression::DiffVar::Node(name.clone()),
                                        ),
                                    ));
                                }
                            }
                        }
                    }
                    expressions.push(ExpressionState {
                        pos: idx_of(&source.node_pos),
                        neg: idx_of(&source.node_neg),
                        is_v: source.is_v,
                        branch: sys.branch_x[di].map(|b| b + n_prime),
                        expression: source.expression.clone(),
                        jacs,
                        i0: 0.0,
                        line: source.line,
                    });
                }
                _ => {}
            }
        }

        // The `.tran` run state (only when the netlist carries `.tran`):
        // built here because it needs the external-node map and the
        // full-system branch slots (branch index + prime count).
        let branch_full: Vec<Option<usize>> = sys
            .branch_x
            .iter()
            .map(|b| b.map(|x| x + n_prime))
            .collect();
        let tran = circuit
            .tran
            .as_ref()
            .map(|spec| TranRun::new(circuit, &ext_idx, &branch_full, n_prime, spec));

        Ok(Self {
            base_full_a,
            base_full_b,
            n_ext,
            n_prime,
            n,
            node_names: sys.node_names.clone(),
            diodes,
            bjts,
            jfets,
            switches,
            expressions,
            eval_error: None,
            rhs: vec![0.0; n],
            rhs_old: vec![0.0; n],
            rhs_accepted: vec![0.0; n],
            a: lu::Dense::zeros(n),
            b: vec![0.0; n],
            phase: Phase::Jct,
            should_reorder: true,
            factor: None,
            diag_gmin: 0.0,
            gmin: circuit.options.gmin,
            gshunt: circuit.options.gshunt,
            src_fact: 1.0,
            noncon: 0,
            reltol: circuit.options.reltol,
            abstol: circuit.options.abstol,
            vntol: circuit.options.vntol,
            gmin_factor: circuit.options.gminfactor,
            itl1: circuit.options.itl1,
            itl2: circuit.options.itl2,
            gmin_steps: circuit.options.gminsteps,
            src_steps: circuit.options.srcsteps,
            noopiter: circuit.options.noopiter,
            iters: 0,
            tran,
            tran_op: false,
            uic: false,
            dbg_profile: Vec::new(),
            dbg_fail_stage: 0,
            dbg_init_guess: 0.0,
            dbg_deriv_collapse_total: 0,
            dbg_deriv_collapse_trial: 0,
            dbg_deriv_collapse_inf: 0,
            dbg_deriv_collapse_nan: 0,
            dbg_deriv_collapse_lines: std::collections::HashMap::new(),
            #[cfg(test)]
            bench: BenchCounters::default(),
        })
    }

    /// The loaded matrix (base + diode stamps, from the last `load`) with
    /// `diagGmin` added to every diagonal entry.
    pub(super) fn loaded_a_with_diag(&self) -> lu::Dense {
        let mut a = self.a.clone();
        for i in 0..a.n() {
            a.add_diag(i, self.diag_gmin);
        }
        a
    }

    /// One `CKTload`: rebuild the loaded matrix and rhs (base + diode,
    /// BJT and switch stamps), updating the device states and `noncon`.
    pub(super) fn load(&mut self) {
        #[cfg(test)]
        let t0 = std::time::Instant::now();
        let rhs_old = self.rhs_old.clone();
        let gmin = self.gmin;
        let phase = self.phase;
        let reltol = self.reltol;
        let abstol = self.abstol;
        let mut a = self.base_full_a.clone();
        let mut b: Vec<f64> = self.base_full_b.iter().map(|v| v * self.src_fact).collect();
        for d in &mut self.diodes {
            load_diode(d, phase, &rhs_old, gmin, &mut a, &mut b, &mut self.noncon);
        }
        for q in &mut self.bjts {
            load_bjt(q, phase, &rhs_old, gmin, &mut a, &mut b, &mut self.noncon);
        }
        for q in &mut self.jfets {
            load_jfet(
                q,
                phase,
                &rhs_old,
                gmin,
                reltol,
                abstol,
                &mut a,
                &mut b,
                &mut self.noncon,
            );
        }
        for sw in &mut self.switches {
            load_switch(sw, phase, &rhs_old, &mut a, &mut self.noncon);
        }
        #[cfg(test)]
        let t1 = t0.elapsed().as_nanos();
        self.load_expressions(&rhs_old, &mut a, &mut b);
        // The `.tran` load hook (`tran.rs`): C/L companion seeds and
        // stamps, source-time patches, then the `.ic` pinning. A no-op
        // outside a transient run. Reads the local clones only, so the
        // borrow of `self.tran` ends before the assignment below.
        let tran_op = self.tran_op;
        let src_fact = self.src_fact;
        if let Some(tr) = &mut self.tran {
            tr.load_hook(&rhs_old, src_fact, tran_op, &mut a, &mut b);
        }
        #[cfg(test)]
        {
            let t2 = t0.elapsed().as_nanos();
            self.bench.load_ns += t1;
            self.bench.expression_ns += t2 - t1;
        }
        self.a = a;
        self.b = b;
    }

    /// Stamp the expression sources (see `netlist-subset.md`): per source,
    /// `f` is evaluated at the previous iterate (`rhs_old`) and the
    /// Jacobian row `J_k = ∂f/∂v_k` analytically for every node. An
    /// `f`-evaluation error is stored in `eval_error` and aborts the load
    /// (the iteration reports singular); a *derivative*-evaluation error
    /// collapses that `J_k` to 0.0 — C does not range-check derivatives
    /// (e.g. `PWR(0, −0.5)` has an infinite derivative at the initial
    /// iterate while `f` itself is fine), so only `f` errors propagate.
    ///
    /// Stamps (row *k* = currents leaving node *k*, source injection at
    /// `b`):
    /// - **E source** (branch row *j*, structural `v(a) − v(b)` already
    ///   stamped): `a[j][k] −= J_k`, `b[j] += f − Σ J_k·v_k_old`
    ///   (linearization of `v(a) − v(b) = f`).
    /// - **G source**: `a[pos][k] += J_k`, `a[neg][k] −= J_k`,
    ///   `i0 = f − Σ J_k·v_k_old`, `b[pos] −= i0`, `b[neg] += i0` (the
    ///   linear `f = gain·(v(cp) − v(cn))` reproduces the Vccs
    ///   g-stamp with `i0 = 0`; row *k* = currents leaving node *k*, so
    ///   the source current `i0` leaves `pos` and enters `neg`).
    fn load_expressions(&mut self, rhs_old: &[f64], a: &mut lu::Dense, b: &mut [f64]) {
        for x in self.expressions.iter_mut() {
            let f = match eval_expression(&x.expression, rhs_old, &self.node_names) {
                Ok(v) => v,
                Err(e) => {
                    self.eval_error = Some(Error::at(e.msg, x.line));
                    return;
                }
            };
            // The Jacobian row at the previous iterate. Only the
            // referenced nodes (cached in `x.jacs`, in `node_names` order)
            // contribute; all others give a ±0.0 entry that is a bit no-op
            // (see the `ExpressionState::jacs` doc comment).
            let mut jsum = 0.0; // Σ J_k·v_k_old
            for (k, d) in x.jacs.iter() {
                // R24 diagnostic (temporary): count the collapses instead of
                // folding silently (see the `dbg_deriv_collapse_*` fields).
                let j = match eval_expression(d, rhs_old, &self.node_names) {
                    Ok(j) => j,
                    Err(e) => {
                        self.dbg_deriv_collapse_total += 1;
                        self.dbg_deriv_collapse_trial += 1;
                        if e.msg.contains("NaN") {
                            self.dbg_deriv_collapse_nan += 1;
                        } else {
                            self.dbg_deriv_collapse_inf += 1;
                        }
                        *self.dbg_deriv_collapse_lines.entry(x.line).or_insert(0) += 1;
                        0.0
                    }
                };
                jsum += j * rhs_old[*k];
                if x.is_v {
                    if let Some(jr) = x.branch {
                        a.add(jr, *k, -j);
                    }
                } else {
                    if let Some(p) = x.pos {
                        a.add(p, *k, j);
                    }
                    if let Some(n) = x.neg {
                        a.add(n, *k, -j);
                    }
                }
            }
            let i0 = f - jsum;
            // Keep the constant part of the last load's linearization
            // for the `G` terminal-current report.
            x.i0 = i0;
            if x.is_v {
                if let Some(jr) = x.branch {
                    b[jr] += i0;
                }
            } else {
                if let Some(p) = x.pos {
                    b[p] -= i0;
                }
                if let Some(n) = x.neg {
                    b[n] += i0;
                }
            }
        }
    }

    /// All device `state0` values (diode `vd`, then BJT
    /// `vbe`/`vbc`/`vsub`, then JFET `vgs`/`vgd`/`cg`/`cd`/`cgd`/`gm`/
    /// `gds`/`ggs`/`ggd`, then switch state/ctrl value) in device order;
    /// the C ladders save and restore the whole `CKTstate0` on retry.
    pub(super) fn device_state0(&self) -> Vec<f64> {
        let mut v = Vec::with_capacity(
            self.diodes.len()
                + 3 * self.bjts.len()
                + 9 * self.jfets.len()
                + 2 * self.switches.len(),
        );
        for d in &self.diodes {
            v.push(d.state0_vd);
        }
        for q in &self.bjts {
            v.push(q.state0_vbe);
            v.push(q.state0_vbc);
            v.push(q.state0_vsub);
        }
        for q in &self.jfets {
            v.extend_from_slice(&q.state0);
        }
        for sw in &self.switches {
            v.push(sw.state);
            v.push(sw.ctrl_value);
        }
        v
    }

    pub(super) fn zero_device_state0(&mut self) {
        for d in &mut self.diodes {
            d.state0_vd = 0.0;
        }
        for q in &mut self.bjts {
            q.state0_vbe = 0.0;
            q.state0_vbc = 0.0;
            q.state0_vsub = 0.0;
        }
        for q in &mut self.jfets {
            q.state0 = [0.0; 9];
        }
        for sw in &mut self.switches {
            sw.state = 0.0;
            sw.ctrl_value = 0.0;
        }
    }

    pub(super) fn restore_device_state0(&mut self, s: &[f64]) {
        let mut i = 0usize;
        for d in &mut self.diodes {
            d.state0_vd = s[i];
            i += 1;
        }
        for q in &mut self.bjts {
            q.state0_vbe = s[i];
            q.state0_vbc = s[i + 1];
            q.state0_vsub = s[i + 2];
            i += 3;
        }
        for q in &mut self.jfets {
            q.state0.copy_from_slice(&s[i..i + 9]);
            i += 9;
        }
        for sw in &mut self.switches {
            sw.state = s[i];
            sw.ctrl_value = s[i + 1];
            i += 2;
        }
    }
}
