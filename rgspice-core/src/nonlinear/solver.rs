//! The Newton iteration (`niiter.c`), the convergence test (`niconv.c`),
//! the gmin/source ladders (`cktop.c`) and the solve driver.

use super::bjt::load_bjt;
use super::circuit::NonlinearCircuit;
use super::diode::load_diode;
use super::jfet::load_jfet;
#[cfg(test)]
use super::BenchCounters;
use super::{eval_expression, NiResult, Phase};
use crate::error::{Error, Result};
use crate::lu;
use crate::netlist::{Circuit, ModelDef};

impl NonlinearCircuit {
    /// `NIconvTest` (`niconv.c`): converged iff no NaN and every step is
    /// within `reltol·max(|old|,|new|) + vntol` (voltage rows: external
    /// and prime) or `+ abstol` (branch rows).
    fn conv_test(&self) -> bool {
        let volt_rows = self.n_ext + self.n_prime;
        for i in 0..self.n {
            let new = self.rhs[i];
            if new.is_nan() {
                return false;
            }
            let old = self.rhs_old[i];
            let tol = self.reltol * old.abs().max(new.abs())
                + if i < volt_rows {
                    self.vntol
                } else {
                    self.abstol
                };
            if (new - old).abs() > tol {
                return false;
            }
        }
        true
    }

    /// Factor (or refactor) the loaded matrix with `diagGmin` on the
    /// diagonal and solve the loaded rhs; the solution is written into
    /// `rhs`. A failed refactor is retried with a full factorization in
    /// the same iteration (KLU-variant divergence, see the docs), where
    /// `should_reorder` stays set.
    fn factorize_and_solve(&mut self) -> std::result::Result<(), ()> {
        #[cfg(test)]
        let t0 = std::time::Instant::now();
        let r = self.factorize_and_solve_inner();
        #[cfg(test)]
        {
            self.bench.factor_ns += t0.elapsed().as_nanos();
            self.bench.solves += 1;
        }
        r
    }

    fn factorize_and_solve_inner(&mut self) -> std::result::Result<(), ()> {
        // R24 diagnostic (temporary, gated): force a full pivoted
        // factorization on every Newton iteration instead of the
        // pivoting-free refactor, to test whether the refactor/ordering
        // is what makes the failing trial diverge.
        if std::env::var_os("RGSPICE_FULLFACT").is_some() {
            self.should_reorder = true;
        }
        let mut a = self.loaded_a_with_diag();
        let mut b = self.b.clone();
        let mut keep_reorder = false;
        let factor = match (self.factor.as_ref(), self.should_reorder) {
            (Some(f), false) => match lu::refactor(&mut a, &mut b, f) {
                Ok(()) => f.clone(),
                Err(_) => {
                    self.dbg_fail_stage = 1;
                    keep_reorder = true;
                    self.should_reorder = true;
                    let mut a2 = self.loaded_a_with_diag();
                    let mut b2 = self.b.clone();
                    match lu::factor(&mut a2, &mut b2) {
                        Ok(f2) => {
                            a = a2;
                            b = b2;
                            self.dbg_fail_stage = 0;
                            f2
                        }
                        Err(_) => {
                            self.dbg_fail_stage = 2;
                            return Err(());
                        }
                    }
                }
            },
            _ => match lu::factor(&mut a, &mut b) {
                Ok(f) => f,
                Err(_) => {
                    self.dbg_fail_stage = 3;
                    return Err(());
                }
            },
        };
        self.factor = Some(factor);
        if !keep_reorder {
            self.should_reorder = false;
        }
        match lu::solve_factorized(&a, &b) {
            Ok(x) => {
                self.rhs = x;
                Ok(())
            }
            Err(_) => {
                self.dbg_fail_stage = 4;
                Err(())
            }
        }
    }

    /// R24 diagnostic (gated by `RGSPICE_TRAN_DEBUG`, temporary): dump the
    /// failed `niiter` call — the failing stage, the loaded-matrix and rhs
    /// magnitudes, the per-iteration Newton profile (the last 24 iterations:
    /// `max |x_k − x_{k−1}|` and its dominant row, plus the row with the
    /// largest convergence-tolerance excess), and the conv-failing rows of
    /// the last iteration.
    fn dbg_report(&self, result: NiResult, max_iter: i32) {
        let row = |i: usize| -> String {
            if i < self.n_ext {
                self.node_names[i].clone()
            } else if i < self.n_ext + self.n_prime {
                format!("prime{}", i - self.n_ext)
            } else {
                format!("br{}", i - self.n_ext - self.n_prime)
            }
        };
        // The conv-tolerance excess per row: `|dx| − tol` (positive = the
        // row keeps the convergence test from passing).
        let volt_rows = self.n_ext + self.n_prime;
        let excess = |i: usize| -> f64 {
            let new = self.rhs[i];
            let old = self.rhs_old[i];
            let tol = self.reltol * old.abs().max(new.abs())
                + if i < volt_rows {
                    self.vntol
                } else {
                    self.abstol
                };
            (new - old).abs() - tol
        };
        let mut max_a = 0.0f64;
        let mut arg_a = (0usize, 0usize);
        for i in 0..self.n {
            for (j, &v) in self.a.row(i).iter().enumerate() {
                let av = v.abs();
                if av > max_a {
                    max_a = av;
                    arg_a = (i, j);
                }
            }
        }
        let mut max_b = 0.0f64;
        let mut arg_b = 0usize;
        for i in 0..self.n {
            if self.b[i].abs() > max_b {
                max_b = self.b[i].abs();
                arg_b = i;
            }
        }
        let mut max_x = 0.0f64;
        let mut arg_x = 0usize;
        for i in 0..self.n {
            if self.rhs[i].abs() > max_x {
                max_x = self.rhs[i].abs();
                arg_x = i;
            }
        }
        eprintln!(
            "NIDBG fail result={result:?} iterno={} max_iter={max_iter} noncon={} stage={} init_guess={}\n\
             NIDBG   stage: 1=refactor 2=factor-after-refactor 3=factor 4=solve-nonfinite\n\
             NIDBG   max|A|={max_a:e} at ({}, {}) [{} vs {}]; max|b|={max_b:e} at row {} [{}]; max|rhs(last solve)|={max_x:e} at row {} [{}]",
            self.iters,
            self.noncon,
            self.dbg_fail_stage,
            self.dbg_init_guess,
            arg_a.0,
            arg_a.1,
            row(arg_a.0),
            row(arg_a.1),
            arg_b,
            row(arg_b),
            arg_x,
            row(arg_x),
        );
        eprintln!(
            "NIDBG   deriv-collapse trial={} total={} inf={} nan={} lines={:?}",
            self.dbg_deriv_collapse_trial,
            self.dbg_deriv_collapse_total,
            self.dbg_deriv_collapse_inf,
            self.dbg_deriv_collapse_nan,
            self.dbg_deriv_collapse_lines,
        );
        for &(it, dx, r, ex, er) in &self.dbg_profile {
            eprintln!(
                "NIDBG   iter={it} max_dx={dx:e} at row {} [{}]; excess={ex:e} at row {} [{}]",
                r,
                row(r),
                er,
                row(er)
            );
        }
        // Column structure of the loaded (factored) matrix: which variable
        // lost all its coupling. A column with no nonzero finite entry is
        // the exact-zero pivot (structural singularity); inf/NaN entries
        // point at an overflow stamp. Empty lists => the matrix is
        // structurally healthy and the singularity is rank deficiency from
        // elimination (ill-conditioning), not a zero column.
        let la = self.loaded_a_with_diag();
        let ncol = la.n();
        let mut zero_cols: Vec<String> = Vec::new();
        let mut nan_cols: Vec<String> = Vec::new();
        let mut inf_cols: Vec<String> = Vec::new();
        for j in 0..ncol {
            let mut n_nan = 0usize;
            let mut n_inf = 0usize;
            let mut n_fin = 0usize;
            for i in 0..ncol {
                let v = la.get(i, j);
                if v.is_nan() {
                    n_nan += 1;
                } else if v.is_infinite() {
                    n_inf += 1;
                } else if v != 0.0 {
                    n_fin += 1;
                }
            }
            if n_fin == 0 && n_inf == 0 {
                if n_nan > 0 {
                    nan_cols.push(row(j));
                } else {
                    zero_cols.push(row(j));
                }
            }
            if (n_inf > 0 || n_nan > 0) && inf_cols.len() < 20 {
                inf_cols.push(format!("{}(inf={} nan={})", row(j), n_inf, n_nan));
            }
        }
        eprintln!(
            "NIDBG   colscan zero=[{:?}] nan=[{:?}] inf/nan={:?}",
            zero_cols, nan_cols, inf_cols
        );
        // The conv-failing rows of the last iteration (the tolerance
        // excess |dx| − tol, descending): the dominant-dx profile hides the
        // low-voltage rows that actually keep the test from passing.
        let mut rows: Vec<(f64, usize)> = (0..self.n).map(|i| (excess(i), i)).collect();
        rows.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        for &(ex, i) in rows.iter().take(12) {
            let new = self.rhs[i];
            let old = self.rhs_old[i];
            eprintln!(
                "NIDBG   convfail row {} [{}]: dx={:e} excess={:e} old={:e} new={:e}",
                i,
                row(i),
                (new - old).abs(),
                ex,
                old,
                new
            );
        }
    }

    /// One `NIiter` call (`niiter.c`): load → solve → convergence/phase
    /// protocol; at most `max_iter + 1` solves (the limit is checked after
    /// the solve).
    pub(super) fn niiter(&mut self, max_iter: i32) -> NiResult {
        // R24 diagnostic (gated, temporary): per-iteration Newton profile.
        let dbg = std::env::var_os("RGSPICE_TRAN_DEBUG").is_some();
        if dbg {
            self.dbg_profile.clear();
            self.dbg_fail_stage = 0;
            self.dbg_deriv_collapse_trial = 0;
        }
        // An expression-evaluation error from an earlier pass aborts
        // every further pass (the ladders too).
        if self.eval_error.is_some() {
            return NiResult::Singular;
        }
        // The uic short-circuit (`niiter.c:37-43`): under the transient
        // pre-tran op with `uic`, swap the ic-filled rhs with `rhs_old`,
        // do one load and stop — no Newton iteration.
        if self.tran_op && self.uic {
            std::mem::swap(&mut self.rhs, &mut self.rhs_old);
            self.noncon = 0;
            self.load();
            self.iters = 0;
            if self.eval_error.is_some() {
                return NiResult::Singular;
            }
            return NiResult::Converged;
        }
        let mut iterno: i64 = 0;
        if dbg {
            // The trial's initial guess: `rhs_old` before the first load.
            self.dbg_init_guess = self
                .rhs_old
                .iter()
                .map(|v| v.abs())
                .fold(0.0f64, f64::max);
        }
        loop {
            self.noncon = 0;
            self.load();
            if self.eval_error.is_some() {
                self.iters = iterno;
                return NiResult::Singular;
            }
            iterno += 1;
            if self.phase == Phase::Jct {
                self.should_reorder = true;
            }
            if let Err(()) = self.factorize_and_solve() {
                self.iters = iterno;
                if dbg {
                    self.dbg_report(NiResult::Singular, max_iter);
                }
                return NiResult::Singular;
            }
            if dbg {
                let mut max_dx = 0.0f64;
                let mut argmax = 0usize;
                let mut top_ex = f64::NEG_INFINITY;
                let mut arg_ex = 0usize;
                let volt_rows = self.n_ext + self.n_prime;
                for i in 0..self.n {
                    let d = (self.rhs[i] - self.rhs_old[i]).abs();
                    if d > max_dx {
                        max_dx = d;
                        argmax = i;
                    }
                    let old = self.rhs_old[i];
                    let new = self.rhs[i];
                    let tol = self.reltol * old.abs().max(new.abs())
                        + if i < volt_rows {
                            self.vntol
                        } else {
                            self.abstol
                        };
                    let ex = d - tol;
                    if ex > top_ex {
                        top_ex = ex;
                        arg_ex = i;
                    }
                }
                self.dbg_profile
                    .push((iterno, max_dx, argmax, top_ex, arg_ex));
                if self.dbg_profile.len() > 200 {
                    self.dbg_profile.remove(0);
                }
            }
            if iterno > i64::from(max_iter) {
                self.iters = iterno;
                if dbg {
                    self.dbg_report(NiResult::IterLim, max_iter);
                }
                return NiResult::IterLim;
            }
            let converged = if self.noncon == 0 && iterno != 1 {
                self.conv_test()
            } else {
                false
            };
            if self.phase == Phase::Float && converged {
                self.iters = iterno;
                return NiResult::Converged;
            }
            if self.phase == Phase::Jct {
                self.phase = Phase::Fix;
                self.should_reorder = true;
            }
            if self.phase == Phase::Fix && converged {
                self.phase = Phase::Float;
            }
            std::mem::swap(&mut self.rhs, &mut self.rhs_old);
        }
    }

    /// `dynamic_gmin` (`cktop.c`): step `diagGmin` down from
    /// `OldGmin = 1e-2` by the ladder factor until `diagGmin <= gtarget`.
    fn dynamic_gmin(&mut self) -> bool {
        let itl2 = self.itl2;
        let gtarget = self.gmin.max(self.gshunt);
        let mut factor = self.gmin_factor;
        let mut old_gmin = 1e-2;
        self.phase = Phase::Jct;
        self.rhs_old.fill(0.0);
        self.zero_device_state0();
        self.diag_gmin = old_gmin / factor;

        let mut save_rhs_old = vec![0.0f64; self.n];
        let mut save_state0 = vec![
            0.0f64;
            self.diodes.len()
                + 3 * self.bjts.len()
                + 9 * self.jfets.len()
                + 2 * self.switches.len()
        ];

        loop {
            self.noncon = 1;
            match self.niiter(itl2) {
                NiResult::Converged => {
                    if self.diag_gmin <= gtarget {
                        break;
                    }
                    save_rhs_old = self.rhs_old.clone();
                    save_state0 = self.device_state0();
                    let iters = self.iters;
                    if iters <= i64::from(itl2 / 4) {
                        factor = (factor * factor.sqrt()).min(self.gmin_factor);
                    }
                    if iters > i64::from(3 * itl2 / 4) {
                        factor = factor.sqrt().max(1.00005);
                    }
                    old_gmin = self.diag_gmin;
                    if self.diag_gmin < factor * gtarget {
                        factor = self.diag_gmin / gtarget;
                        self.diag_gmin = gtarget;
                    } else {
                        self.diag_gmin /= factor;
                    }
                }
                _ => {
                    if factor < 1.00005 {
                        break;
                    }
                    factor = factor.powf(0.25);
                    self.diag_gmin = old_gmin / factor;
                    self.rhs_old = save_rhs_old.clone();
                    self.restore_device_state0(&save_state0);
                }
            }
        }
        self.diag_gmin = self.gshunt;
        self.niiter(self.itl1) == NiResult::Converged
    }

    /// `new_gmin` (`cktop.c`): the `dynamic_gmin` shape, but steps
    /// `CKTgmin` itself (which the diode loads use) instead of
    /// `diagGmin`; the slow-iteration floor is `max(sqrt, 3)`.
    fn new_gmin(&mut self) -> bool {
        let itl2 = self.itl2;
        let start_gmin = self.gmin;
        let gtarget = start_gmin.max(self.gshunt);
        let mut factor = self.gmin_factor;
        let mut old_gmin = 1e-2 / factor;
        self.gmin = old_gmin;
        self.phase = Phase::Jct;
        self.rhs_old.fill(0.0);
        self.zero_device_state0();

        let mut save_rhs_old = vec![0.0f64; self.n];
        let mut save_state0 = vec![
            0.0f64;
            self.diodes.len()
                + 3 * self.bjts.len()
                + 9 * self.jfets.len()
                + 2 * self.switches.len()
        ];

        loop {
            self.noncon = 1;
            match self.niiter(itl2) {
                NiResult::Converged => {
                    if self.gmin <= gtarget {
                        break;
                    }
                    save_rhs_old = self.rhs_old.clone();
                    save_state0 = self.device_state0();
                    let iters = self.iters;
                    if iters <= i64::from(itl2 / 4) {
                        factor = (factor * factor.sqrt()).min(self.gmin_factor);
                    }
                    if iters > i64::from(3 * itl2 / 4) {
                        factor = factor.sqrt().max(3.0);
                    }
                    old_gmin = self.gmin;
                    if self.gmin < factor * gtarget {
                        factor = self.gmin / gtarget;
                        self.gmin = gtarget;
                    } else {
                        self.gmin /= factor;
                    }
                }
                _ => {
                    if factor < 1.00005 {
                        break;
                    }
                    factor = factor.powf(0.25);
                    self.gmin = old_gmin / factor;
                    self.rhs_old = save_rhs_old.clone();
                    self.restore_device_state0(&save_state0);
                }
            }
        }
        self.gmin = start_gmin.max(self.gshunt);
        self.niiter(self.itl1) == NiResult::Converged
    }

    /// `spice3_gmin` (`cktop.c`): `diagGmin` starts at
    /// `(gshunt == 0 ? gmin : gshunt)·gminFactor^steps` and is divided by
    /// `gminFactor` per successful pass; no state zeroing.
    fn spice3_gmin(&mut self) -> bool {
        let itl2 = self.itl2;
        let base = if self.gshunt == 0.0 {
            self.gmin
        } else {
            self.gshunt
        };
        let steps = self.gmin_steps.max(0);
        let mut diag = base;
        for _ in 0..steps {
            diag *= self.gmin_factor;
        }
        self.diag_gmin = diag;
        for _ in 0..=steps {
            self.noncon = 1;
            if self.niiter(itl2) != NiResult::Converged {
                self.diag_gmin = self.gshunt;
                break;
            }
            self.diag_gmin /= self.gmin_factor;
        }
        self.diag_gmin = self.gshunt;
        self.niiter(self.itl1) == NiResult::Converged
    }

    /// `gillespie_src` (`cktop.c`): source stepping from 0 to 1 with an
    /// adaptive `raise` (the `iterlim` argument is ignored by C); success
    /// iff `ConvFact == 1` exactly, no final `NIiter`.
    fn gillespie_src(&mut self) -> bool {
        let itl2 = self.itl2;
        let gmin_start = self.gmin;
        let mut conv_fact = 0.0;
        let mut raise = 0.001;
        self.phase = Phase::Jct;
        self.rhs_old.fill(0.0);
        self.zero_device_state0();

        let mut save_rhs_old = vec![0.0f64; self.n];
        let mut save_state0 = vec![
            0.0f64;
            self.diodes.len()
                + 3 * self.bjts.len()
                + 9 * self.jfets.len()
                + 2 * self.switches.len()
        ];

        self.src_fact = 0.0;
        if self.niiter(itl2) == NiResult::Converged {
            save_rhs_old = self.rhs_old.clone();
            save_state0 = self.device_state0();
        } else {
            // Inner gmin ladder at `srcFact = 0`.
            let base = if self.gshunt <= 0.0 {
                self.gmin
            } else {
                self.gshunt
            };
            self.diag_gmin = base * 1e10;
            for _ in 0..=10 {
                self.noncon = 1;
                if self.niiter(itl2) == NiResult::Converged {
                    self.diag_gmin /= 10.0;
                } else {
                    self.diag_gmin = self.gshunt;
                    break;
                }
            }
            self.diag_gmin = self.gshunt;
        }

        let mut src_fact = conv_fact + raise;
        loop {
            self.src_fact = src_fact;
            if self.niiter(itl2) == NiResult::Converged {
                save_rhs_old = self.rhs_old.clone();
                save_state0 = self.device_state0();
                conv_fact = src_fact;
                src_fact = conv_fact + raise;
                let iters = self.iters;
                if iters <= i64::from(itl2 / 4) {
                    raise *= 1.5;
                }
                if iters > i64::from(3 * itl2 / 4) {
                    raise *= 0.5;
                }
            } else {
                if src_fact - conv_fact < 1e-8 {
                    break;
                }
                raise = (raise / 10.0).min(0.01);
                src_fact = conv_fact;
                self.rhs_old = save_rhs_old.clone();
                for (d, v) in self.diodes.iter_mut().zip(save_state0.iter()) {
                    d.state0_vd = *v;
                }
            }
            if src_fact > 1.0 {
                src_fact = 1.0;
            }
            if raise < 1e-7 || conv_fact >= 1.0 {
                break;
            }
        }

        self.src_fact = 1.0;
        if conv_fact == 1.0 {
            self.diag_gmin = gmin_start;
            self.gmin = gmin_start;
            true
        } else {
            false
        }
    }

    /// `spice3_src` (`cktop.c`): `numSrcSteps + 1` passes with
    /// `srcFact = i/numSrcSteps` (the `iterlim` argument is ignored by C);
    /// called only for `src_steps > 1`.
    fn spice3_src(&mut self) -> bool {
        let itl2 = self.itl2;
        let steps = self.src_steps.max(0);
        self.phase = Phase::Jct;
        for i in 0..=steps {
            self.src_fact = i as f64 / steps as f64;
            if self.niiter(itl2) != NiResult::Converged {
                self.src_fact = 1.0;
                return false;
            }
        }
        self.src_fact = 1.0;
        true
    }

    /// The `CKTop` ladder chain (gmin ladders, then source ladders); true
    /// iff some ladder converged the circuit.
    fn ladders(&mut self) -> bool {
        let mut converged = false;
        match self.gmin_steps {
            1 => {
                converged = self.dynamic_gmin();
                if !converged {
                    converged = self.new_gmin();
                }
            }
            2.. => {
                converged = self.spice3_gmin();
            }
            _ => {}
        }
        if !converged {
            match self.src_steps {
                1 => {
                    converged = self.gillespie_src();
                }
                2.. => {
                    converged = self.spice3_src();
                }
                _ => {}
            }
        }
        converged
    }

    /// The `CKTop` chain (`cktop.c:26-116`): the plain Newton pass
    /// (`noOpIter` goes straight to the ladders), then the gmin and source
    /// ladders on failure. `true` when converged.
    pub(super) fn op_chain(&mut self, iterlim: i32) -> bool {
        if self.noopiter {
            return self.ladders();
        }
        match self.niiter(iterlim) {
            NiResult::Converged => true,
            _ => self.ladders(),
        }
    }
}

/// The terminal currents of one re-stamped device: for every terminal
/// with a row (external node), the row sum `(a·x)[r] − b[r]` — the current
/// flowing from that node **into** the device. A grounded terminal (`None`)
/// has no row; it receives the KCL complement (the negative sum of the
/// known terminal currents), split evenly between all grounded terminals
/// (see `netlist-subset.md`; the split never affects a pin
/// current, as all grounded terminals sit on the same net).
pub(super) fn restamped_terminals(
    a: &lu::Dense,
    b: &[f64],
    x: &[f64],
    rows: &[Option<usize>],
) -> Vec<f64> {
    let mut out = vec![0.0; rows.len()];
    let mut known = 0.0;
    let mut grounded = 0usize;
    for (slot, r) in out.iter_mut().zip(rows.iter().copied()) {
        if let Some(i) = r {
            let v = a
                .row(i)
                .iter()
                .zip(x)
                .map(|(&av, &xv)| av * xv)
                .sum::<f64>()
                - b[i];
            *slot = v;
            known += v;
        } else {
            grounded += 1;
        }
    }
    if grounded > 0 {
        let c = -known / grounded as f64;
        for (slot, r) in out.iter_mut().zip(rows.iter().copied()) {
            if r.is_none() {
                *slot = c;
            }
        }
    }
    out
}

/// The re-stamped terminal currents of the nonlinear devices, in netlist
/// order — `(diode, bjt, jfet, expression)` (the return of
/// [`restamp_all`]).
pub(super) type RestampedTerminals = (Vec<[f64; 2]>, Vec<[f64; 4]>, Vec<[f64; 3]>, Vec<[f64; 2]>);

/// Re-stamp every nonlinear device of `nc` into a fresh zero matrix with
/// the last load's inputs (`phase`/`rhs_old`/`gmin`/tolerances) and read
/// the terminal row sums at the converged solution `x` (the shared body of
/// the `.op` pin-current report and the `.tran` per-snapshot terminals;
/// see `netlist-subset.md`). At convergence `noncon == 0`, so the re-stamp
/// reproduces the last load's stamps bit-identically. Returns
/// `(diode, bjt, jfet, expression)` terminals in netlist order.
pub(super) fn restamp_all(nc: &NonlinearCircuit, x: &[f64]) -> RestampedTerminals {
    let phase = nc.phase;
    let gmin = nc.gmin;
    let reltol = nc.reltol;
    let abstol = nc.abstol;
    let rhs_old = &nc.rhs_old;
    let mut diode_terminals = Vec::with_capacity(nc.diodes.len());
    let mut bjt_terminals = Vec::with_capacity(nc.bjts.len());
    let mut jfet_terminals = Vec::with_capacity(nc.jfets.len());
    let mut expression_terminals = Vec::with_capacity(nc.expressions.len());
    for d in &nc.diodes {
        let mut dc = d.clone();
        let mut a = lu::Dense::zeros(nc.n);
        let mut b = vec![0.0; nc.n];
        let mut noncon = 0u32;
        load_diode(&mut dc, phase, rhs_old, gmin, &mut a, &mut b, &mut noncon);
        let t = restamped_terminals(&a, &b, x, &[d.pos, d.neg]);
        diode_terminals.push([t[0], t[1]]);
    }
    for q in &nc.bjts {
        let mut qc = q.clone();
        let mut a = lu::Dense::zeros(nc.n);
        let mut b = vec![0.0; nc.n];
        let mut noncon = 0u32;
        load_bjt(&mut qc, phase, rhs_old, gmin, &mut a, &mut b, &mut noncon);
        let t = restamped_terminals(&a, &b, x, &[q.base, q.col, q.emit, q.subst]);
        bjt_terminals.push([t[0], t[1], t[2], t[3]]);
    }
    for q in &nc.jfets {
        let mut qc = q.clone();
        let mut a = lu::Dense::zeros(nc.n);
        let mut b = vec![0.0; nc.n];
        let mut noncon = 0u32;
        load_jfet(
            &mut qc,
            phase,
            rhs_old,
            gmin,
            reltol,
            abstol,
            &mut a,
            &mut b,
            &mut noncon,
        );
        let t = restamped_terminals(&a, &b, x, &[q.drain, q.gate, q.source]);
        jfet_terminals.push([t[0], t[1], t[2]]);
    }
    for state in &nc.expressions {
        let t = if state.is_v {
            // E source: the branch current flows into n+ and out of n−.
            let i = state.branch.map(|j| x[j]).unwrap_or(0.0);
            [i, -i]
        } else {
            // G source: the stamped linearized output of the last load —
            // `i0 + Σ J_k(rhs_old)·x[k]` (the Jacobian stays frozen at
            // rhs_old, exactly as `load_expressions` stamps it). A grounded
            // terminal has no row to read; it gets the KCL complement, and
            // with both terminals grounded the device stamps nothing (see
            // `netlist-subset.md`).
            if state.pos.is_none() && state.neg.is_none() {
                [0.0, 0.0]
            } else {
                let mut s = state.i0;
                for (k, d) in &state.jacs {
                    s += eval_expression(d, rhs_old, &nc.node_names).unwrap_or(0.0) * x[*k];
                }
                [s, -s]
            }
        };
        expression_terminals.push(t);
    }
    (
        diode_terminals,
        bjt_terminals,
        jfet_terminals,
        expression_terminals,
    )
}

/// The solved nonlinear `.op` point.
pub(crate) struct NonlinearSolution {
    /// External node names (first appearance).
    pub(crate) node_names: Vec<String>,
    /// Solution in full-system coordinates (node voltages, prime voltages,
    /// branch currents last).
    pub(crate) x: Vec<f64>,
    /// Diode currents `cd` in netlist order.
    pub(crate) diode_currents: Vec<f64>,
    /// BJT collector currents `m·cc` in netlist order.
    pub(crate) bjt_currents: Vec<f64>,
    /// JFET drain currents `m·cdrain` in netlist order (divergence from
    /// C: not C's OP `id = cd`).
    pub(crate) jfet_currents: Vec<f64>,
    /// Switch currents `g·(v(n+) − v(n−))` in netlist order.
    pub(crate) switch_currents: Vec<f64>,
    /// Expression-source currents in netlist order: the branch current
    /// for an `E` source (positive n+ → n−), the expression value for a
    /// `G` source.
    pub(crate) expression_currents: Vec<f64>,
    /// Per-diode terminal currents `[I(pos), I(neg)]` (current into
    /// the device), in netlist order; empty when the circuit has no `X`
    /// instance (the report does not need them).
    pub(crate) diode_terminals: Vec<[f64; 2]>,
    /// Per-BJT terminal currents `[I(base), I(col), I(emit),
    /// I(subst)]`, in netlist order; empty without an `X` instance.
    pub(crate) bjt_terminals: Vec<[f64; 4]>,
    /// Per-JFET terminal currents `[I(drain), I(gate), I(source)]`,
    /// in netlist order; empty without an `X` instance.
    pub(crate) jfet_terminals: Vec<[f64; 3]>,
    /// Per-expression-source terminal currents `[I(pos), I(neg)]`
    /// (an `E` source: the branch current; a `G` source: the stamped
    /// linearized output), in netlist order; empty without an `X`
    /// instance.
    pub(crate) expression_terminals: Vec<[f64; 2]>,
    /// Solve-time warnings (the `fc > 0.95` depletion-cap clamp).
    pub(crate) warnings: Vec<String>,
    /// Bench timing breakdown (test builds only).
    #[cfg(test)]
    pub(crate) bench: BenchCounters,
}

/// Solve a circuit with nonlinear devices: the full `CKTop` chain (plain
/// Newton pass, then the gmin/source ladders).
pub(crate) fn solve(circuit: &Circuit) -> Result<NonlinearSolution> {
    let mut nc = NonlinearCircuit::new(circuit)?;
    let converged = nc.op_chain(nc.itl1);
    // An expression-evaluation error outranks the convergence check
    // (the error message is the useful report).
    if let Some(e) = nc.eval_error {
        return Err(e);
    }
    if !converged {
        return Err(Error::new("operating point did not converge"));
    }
    // Reported from the final solution and the final-load conductance
    // (the switch is a plain conductance: `i = g·(v(n+) − v(n−))`).
    let x = &nc.rhs;
    let switch_currents = nc
        .switches
        .iter()
        .map(|sw| {
            let vp = sw.pos.map(|i| x[i]).unwrap_or(0.0);
            let vn = sw.neg.map(|i| x[i]).unwrap_or(0.0);
            sw.g * (vp - vn)
        })
        .collect();
    // E sources report their branch current (positive n+ → n−); G
    // sources re-evaluate the expression at the final solution.
    let mut expression_currents = Vec::with_capacity(nc.expressions.len());
    for state in &nc.expressions {
        let i = if let Some(jr) = state.branch {
            x[jr]
        } else {
            match eval_expression(&state.expression, x, &nc.node_names) {
                Ok(v) => v,
                Err(e) => return Err(Error::at(e.msg, state.line)),
            }
        };
        expression_currents.push(i);
    }
    // The subcircuit pin-current report needs every nonlinear
    // device's terminal currents at the converged point. Re-stamp each
    // device into a fresh zero matrix with the final load's inputs
    // (phase/rhs_old/gmin/tolerances) and read its terminal row sums. At
    // convergence `noncon == 0`, so no limiter fired in the last load and
    // the clone's `state0` equals the recomputed junction voltages — the
    // re-stamp reproduces the last load's stamps bit-identically
    // (diode/BJT; the JFET limiter `dev_fetlim` is not counted in
    // `noncon` and only fires for iterate changes of ~1 V and more,
    // pathological — see `netlist-subset.md`). Gated on `X` instances:
    // decks without them keep the previous cost (bench).
    let mut diode_terminals: Vec<[f64; 2]> = Vec::with_capacity(nc.diodes.len());
    let mut bjt_terminals: Vec<[f64; 4]> = Vec::with_capacity(nc.bjts.len());
    let mut jfet_terminals: Vec<[f64; 3]> = Vec::with_capacity(nc.jfets.len());
    let mut expression_terminals: Vec<[f64; 2]> = Vec::with_capacity(nc.expressions.len());
    if !circuit.instances.is_empty() {
        let (dt, bt, jt, et) = restamp_all(&nc, x);
        diode_terminals = dt;
        bjt_terminals = bt;
        jfet_terminals = jt;
        expression_terminals = et;
    }
    // The `fc` clamp warning, computed once per model from the raw
    // model values (`fc` is inert in `.op` otherwise).
    let warnings = circuit
        .models
        .iter()
        .filter_map(|m| match &m.def {
            ModelDef::Jfet(jm) if jm.fc > 0.95 => Some(format!(
                "'{}': Depletion cap. coefficient too large, limited to .95",
                m.name
            )),
            _ => None,
        })
        .collect();
    Ok(NonlinearSolution {
        node_names: nc.node_names.clone(),
        x: nc.rhs,
        diode_currents: nc.diodes.iter().map(|d| d.cd).collect(),
        bjt_currents: nc.bjts.iter().map(|q| q.m * q.cc).collect(),
        jfet_currents: nc.jfets.iter().map(|q| q.m * q.cdrain).collect(),
        switch_currents,
        expression_currents,
        diode_terminals,
        bjt_terminals,
        jfet_terminals,
        expression_terminals,
        warnings,
        #[cfg(test)]
        bench: nc.bench,
    })
}
