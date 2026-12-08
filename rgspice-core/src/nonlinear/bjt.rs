//! BJT per-iteration state and `.op` load (`bjtload.c`, `bjttemp.c`,
//! `bjtsetup.c`).

use super::{limits::dev_pnjlim, Phase, CONST_E, KOVERQ, MAX_EXP_ARG, SQRT_2, VCRIT_DISABLED};
use crate::lu;
use crate::netlist::{Bjt, BjtModel};
use crate::options::Options;

/// The `.op` branch solution of one BJT at trial junction voltages
/// (`bjtload.c:433-648`): the substrate junction terms and the `.op`
/// currents and conductances (the BE/BC junction and leakage terms are
/// intermediate and stay local).
#[derive(Debug, Clone, Copy)]
pub(crate) struct BjtOpPoint {
    /// Substrate junction current / conductance (incl. the `gmin` terms).
    pub(crate) cdsub: f64,
    pub(crate) gdsub: f64,
    /// Collector / base current (`.op`).
    pub(crate) cc: f64,
    pub(crate) cb: f64,
    /// Small-signal conductances (`cex = cbe`, `gex = gbe` in `.op`).
    pub(crate) gpi: f64,
    pub(crate) gmu: f64,
    pub(crate) gm: f64,
    pub(crate) go: f64,
    pub(crate) gx: f64,
}

/// The per-iteration state of one BJT instance.
#[derive(Debug, Clone)]
pub(crate) struct BjtState {
    /// Base node (full index); `None` when grounded.
    pub(super) base: Option<usize>,
    /// Collector node (full index).
    pub(super) col: Option<usize>,
    /// Emitter node (full index).
    pub(super) emit: Option<usize>,
    /// Substrate node (full index); `None` when grounded.
    pub(super) subst: Option<usize>,
    /// `basePrime`: prime row iff `rb ≠ 0`, else the base node; `None`
    /// only when `rb == 0` and the base is grounded.
    pub(super) base_prime: Option<usize>,
    /// `emitPrime`: prime row iff `re ≠ 0`, else the emitter node.
    pub(super) emit_prime: Option<usize>,
    /// `collCX` (= `colPrime`): prime row iff `rc ≠ 0`, else the
    /// collector node.
    pub(super) coll_cx: Option<usize>,
    /// `substCon`: `basePrime` (LATERAL) / `collCX` (VERTICAL).
    pub(super) subst_con: Option<usize>,
    /// `type` (+1 NPN / −1 PNP) and `ttype` (= `subs`).
    pub(super) type_: f64,
    pub(super) ttype: f64,
    /// Instance multiplier `m`.
    pub(super) m: f64,
    /// Instance `off` flag.
    pub(super) off: bool,
    /// `vt = KoverQ·T`.
    pub(super) vt: f64,
    /// BE / BC / substrate saturation currents (0 when `iss` not given).
    pub(super) be_sat: f64,
    pub(super) bc_sat: f64,
    pub(super) sub_sat: f64,
    /// `iss` given on the model line (selects the substrate branch).
    pub(super) iss_given: bool,
    /// `tBEleakCur` / `tBCleakCur`.
    pub(super) be_leak: f64,
    pub(super) bc_leak: f64,
    /// `tBetaF` / `tBetaR`.
    pub(super) beta_f: f64,
    pub(super) beta_r: f64,
    /// `tVcrit`; `tSubVcrit` iff `iss` given.
    pub(super) t_vcrit: f64,
    pub(super) t_sub_vcrit: Option<f64>,
    /// `nf·vt` (BE junction), `nr·vt` (BC junction), `ne·vt` (BE leakage),
    /// `nc·vt` (BC leakage), `ns·vt` (substrate).
    pub(super) vtn: f64,
    pub(super) vtnc: f64,
    pub(super) vtc: f64,
    pub(super) vte: f64,
    pub(super) vts: f64,
    /// `tinvEarlyVoltF/R`, `tinvRollOffF/R`.
    pub(super) inv_early_f: f64,
    pub(super) inv_early_r: f64,
    pub(super) inv_roll_off_f: f64,
    pub(super) inv_roll_off_r: f64,
    /// `nkf`; `None` when unset (the C `nkfGiven == 0` branch).
    pub(super) nkf: Option<f64>,
    /// `tcollCond` / `temitCond` / `rbpi` (`tbaseResist`, since
    /// `tminBaseResist = 0` in rgspice).
    pub(super) tcoll: f64,
    pub(super) temit: f64,
    pub(super) rbpi: f64,
    /// Current-iteration junction voltages (guess → solved).
    pub(super) vbe: f64,
    pub(super) vbc: f64,
    pub(super) vsub: f64,
    /// Collector current `cc` of the last load.
    pub(super) cc: f64,
    /// Previous-iteration voltages (C `CKTstate0`).
    pub(super) state0_vbe: f64,
    pub(super) state0_vbc: f64,
    pub(super) state0_vsub: f64,
}

impl BjtState {
    /// Per-instance temperature setup (`bjttemp.c`) and node aliasing
    /// (`bjtsetup.c`); `.op`-only fields (no capacitances, no
    /// `irb`/`quasimod`).
    // The eight node indices are passed individually to mirror the C
    // instance fields (and to keep the aliasing rules local).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn setup(
        b: &Bjt,
        m: &BjtModel,
        opts: &Options,
        base: Option<usize>,
        col: Option<usize>,
        emit: Option<usize>,
        subst: Option<usize>,
        base_prime: Option<usize>,
        emit_prime: Option<usize>,
        coll_cx: Option<usize>,
        subst_con: Option<usize>,
    ) -> Self {
        let t = opts.temp;
        let vt = KOVERQ * t;
        let area = b.area;
        let areab = b.areab;
        let areac = b.areac;
        let vertical = m.subs > 0;
        let ln_ratio = (t / m.tnom).ln();
        let factlog = (t / m.tnom - 1.0) * m.eg / vt + m.xti * ln_ratio;
        let bfactor = (ln_ratio * m.xtb).exp();
        let t_sat = area * m.is * factlog.exp();
        let explicit = m.ibe.is_some() && m.ibc.is_some();
        let be_sat = if explicit {
            area * m.ibe.unwrap_or(0.0) * (factlog / m.nf).exp()
        } else {
            t_sat
        };
        // BC Csat: no area in the explicit form.
        let bc_sat = {
            let cur = if explicit {
                m.ibc.unwrap_or(0.0) * (factlog / m.nc).exp()
            } else {
                t_sat / area
            };
            if vertical {
                cur * areab
            } else {
                cur * areac
            }
        };
        let (sub_sat, iss_given) = match m.iss {
            Some(iss) => {
                let cur = iss * (factlog / m.ns).exp();
                let scaled = if explicit {
                    if vertical {
                        cur * areac
                    } else {
                        cur * areab
                    }
                } else {
                    cur * area
                };
                (scaled, true)
            }
            None => (0.0, false),
        };
        // SPICE2 leakage compat: `× is` when `> 1e-4`.
        let spice2 = |v: Option<f64>| match v {
            Some(x) if x > 1e-4 => x * m.is,
            Some(x) => x,
            None => 0.0,
        };
        let be_leak = area * spice2(m.ise) * (factlog / m.ne).exp() / bfactor;
        let bc_leak = {
            let cur = spice2(m.isc) * (factlog / m.nc).exp() / bfactor;
            if vertical {
                cur * areab
            } else {
                cur * areac
            }
        };
        let t_vcrit = vt * (vt / (SQRT_2 * t_sat)).ln();
        let t_sub_vcrit = iss_given.then(|| vt * (vt / (SQRT_2 * sub_sat)).ln());

        Self {
            base,
            col,
            emit,
            subst,
            base_prime,
            emit_prime,
            coll_cx,
            subst_con,
            type_: f64::from(m.type_),
            ttype: f64::from(m.subs),
            m: b.m,
            off: b.off,
            vt,
            be_sat,
            bc_sat,
            sub_sat,
            iss_given,
            be_leak,
            bc_leak,
            beta_f: m.bf * bfactor,
            beta_r: m.br * bfactor,
            t_vcrit,
            t_sub_vcrit,
            vtn: m.nf * vt,
            vtnc: m.nr * vt,
            vtc: m.nc * vt,
            vte: m.ne * vt,
            vts: m.ns * vt,
            inv_early_f: match m.vaf {
                Some(v) if v != 0.0 => 1.0 / v,
                _ => 0.0,
            },
            inv_early_r: match m.var {
                Some(v) if v != 0.0 => 1.0 / v,
                _ => 0.0,
            },
            inv_roll_off_f: match m.ikf {
                Some(v) if v != 0.0 => 1.0 / (v * area),
                _ => 0.0,
            },
            inv_roll_off_r: match m.ikr {
                Some(v) if v != 0.0 => 1.0 / (v * area),
                _ => 0.0,
            },
            nkf: m.nkf,
            tcoll: if m.rc != 0.0 { area / m.rc } else { 0.0 },
            temit: if m.re != 0.0 { area / m.re } else { 0.0 },
            rbpi: m.rb / area,
            vbe: 0.0,
            vbc: 0.0,
            vsub: 0.0,
            cc: 0.0,
            state0_vbe: 0.0,
            state0_vbc: 0.0,
            state0_vsub: 0.0,
        }
    }

    /// The `.op` junction currents, base charge and currents/conductances
    /// for trial junction voltages (`bjtload.c:433-648`); `gmin` is the
    /// `CKTgmin` of the current pass.
    pub(super) fn op_point(&self, vbe: f64, vbc: f64, vsub: f64, gmin: f64) -> BjtOpPoint {
        // BE junction (vtn = nf·vt).
        let (cbe, gbe) = if vbe >= -3.0 * self.vtn {
            let evbe = (vbe / self.vtn).exp();
            (self.be_sat * (evbe - 1.0), self.be_sat * evbe / self.vtn)
        } else {
            let mut arg = 3.0 * self.vtn / (vbe * CONST_E);
            arg = arg * arg * arg;
            (-self.be_sat * (1.0 + arg), self.be_sat * 3.0 * arg / vbe)
        };
        // BE leakage (vte = ne·vt), with the always-added gmin terms.
        let (mut cben, mut gben) = if self.be_leak == 0.0 {
            (0.0, 0.0)
        } else if vbe >= -3.0 * self.vte {
            let evben = (vbe / self.vte).exp();
            (
                self.be_leak * (evben - 1.0),
                self.be_leak * evben / self.vte,
            )
        } else {
            let mut arg = 3.0 * self.vte / (vbe * CONST_E);
            arg = arg * arg * arg;
            (-self.be_leak * (1.0 + arg), self.be_leak * 3.0 * arg / vbe)
        };
        gben += gmin;
        cben += gmin * vbe;
        // BC junction (vtnc = nr·vt) and leakage (vtc = nc·vt).
        let (cbc, gbc) = if vbc >= -3.0 * self.vtnc {
            let evbc = (vbc / self.vtnc).exp();
            (self.bc_sat * (evbc - 1.0), self.bc_sat * evbc / self.vtnc)
        } else {
            let mut arg = 3.0 * self.vtnc / (vbc * CONST_E);
            arg = arg * arg * arg;
            (-self.bc_sat * (1.0 + arg), self.bc_sat * 3.0 * arg / vbc)
        };
        let (mut cbcn, mut gbcn) = if self.bc_leak == 0.0 {
            (0.0, 0.0)
        } else if vbc >= -3.0 * self.vtc {
            let evbcn = (vbc / self.vtc).exp();
            (
                self.bc_leak * (evbcn - 1.0),
                self.bc_leak * evbcn / self.vtc,
            )
        } else {
            let mut arg = 3.0 * self.vtc / (vbc * CONST_E);
            arg = arg * arg * arg;
            (-self.bc_leak * (1.0 + arg), self.bc_leak * 3.0 * arg / vbc)
        };
        gbcn += gmin;
        cbcn += gmin * vbc;
        // Substrate junction (vts = ns·vt).
        let (cdsub, gdsub) = if self.iss_given {
            if vsub <= -3.0 * self.vts {
                let mut arg = 3.0 * self.vts / (vsub * CONST_E);
                arg = arg * arg * arg;
                (
                    -self.sub_sat * (1.0 + arg) + gmin * vsub,
                    self.sub_sat * 3.0 * arg / vsub + gmin,
                )
            } else {
                let evsub = MAX_EXP_ARG.min(vsub / self.vts).exp();
                (
                    self.sub_sat * (evsub - 1.0) + gmin * vsub,
                    self.sub_sat * evsub / self.vts + gmin,
                )
            }
        } else {
            (gmin * vsub, gmin)
        };
        // Base charge (Early / roll-off / nkf branches).
        let q1 = 1.0 / (1.0 - self.inv_early_f * vbc - self.inv_early_r * vbe);
        let (qb, dqbdve, dqbdvc) = if self.inv_roll_off_f == 0.0 && self.inv_roll_off_r == 0.0 {
            (q1, q1 * q1 * self.inv_early_r, q1 * q1 * self.inv_early_f)
        } else {
            let q2 = self.inv_roll_off_f * cbe + self.inv_roll_off_r * cbc;
            let arg = 0.0f64.max(1.0 + 4.0 * q2);
            let mut sqarg = 1.0;
            if arg != 0.0 {
                sqarg = match self.nkf {
                    None => arg.sqrt(),
                    Some(nkf) => arg.powf(nkf),
                };
            }
            let qb = q1 * (1.0 + sqarg) / 2.0;
            let (dv, dc) = match self.nkf {
                None => (
                    q1 * (qb * self.inv_early_r + self.inv_roll_off_f * gbe / sqarg),
                    q1 * (qb * self.inv_early_f + self.inv_roll_off_r * gbc / sqarg),
                ),
                Some(nkf) => (
                    q1 * (qb * self.inv_early_r
                        + self.inv_roll_off_f * gbe * 2.0 * sqarg * nkf / arg),
                    q1 * (qb * self.inv_early_f
                        + self.inv_roll_off_r * gbc * 2.0 * sqarg * nkf / arg),
                ),
            };
            (qb, dv, dc)
        };
        // `.op` currents and conductances (cex = cbe, gex = gbe).
        let cc = (cbe - cbc) / qb - cbc / self.beta_r - cbcn;
        let cb = cbe / self.beta_f + cben + cbc / self.beta_r + cbcn;
        // tminBaseResist = 0 in rgspice (no `irb` half-resistance branch).
        let mut gx = self.rbpi / qb;
        if gx != 0.0 {
            gx = 1.0 / gx;
        }
        let gpi = gbe / self.beta_f + gben;
        let gmu = gbc / self.beta_r + gbcn;
        let go = (gbc + (cbe - cbc) * dqbdvc / qb) / qb;
        let gm = (gbe - (cbe - cbc) * dqbdve / qb) / qb - go;
        BjtOpPoint {
            cdsub,
            gdsub,
            cc,
            cb,
            gpi,
            gmu,
            gm,
            go,
            gx,
        }
    }
}

/// One BJT's `.op` load (`bjtload.c:241-329` init/`DEVpnjlim`, `:433-648`
/// currents, `:916-961` stamps): updates `vbe`/`vbc`/`vsub`/`cc`/`state0`
/// on `q`, stamps `a`/`b` (blindly, C pointer-aliasing semantics), counts
/// `noncon` (guard: `!(FIX && off)`).
pub(super) fn load_bjt(
    q: &mut BjtState,
    phase: Phase,
    rhs_old: &[f64],
    gmin: f64,
    a: &mut lu::Dense,
    b: &mut [f64],
    noncon: &mut u32,
) {
    let mut vbe: f64;
    let mut vbc: f64;
    let mut vsub: f64;
    let mut icheck: i32 = 1;
    if phase == Phase::Jct && !q.off {
        vbe = q.t_vcrit;
        vbc = 0.0;
        vsub = 0.0;
    } else if (phase == Phase::Jct || phase == Phase::Fix) && q.off {
        vbe = 0.0;
        vbc = 0.0;
        vsub = 0.0;
    } else {
        // FIX (off == 0) and FLOAT: rhsOld form (`bjtload.c:310-428`).
        let vbp = q.base_prime.map(|i| rhs_old[i]).unwrap_or(0.0);
        let vep = q.emit_prime.map(|i| rhs_old[i]).unwrap_or(0.0);
        let vcp = q.coll_cx.map(|i| rhs_old[i]).unwrap_or(0.0);
        let vs = q.subst.map(|i| rhs_old[i]).unwrap_or(0.0);
        let vscon = q.subst_con.map(|i| rhs_old[i]).unwrap_or(0.0);
        vbe = q.type_ * (vbp - vep);
        vbc = q.type_ * (vbp - vcp);
        vsub = q.ttype * (vs - vscon);
        let mut ichk1 = 0;
        vbe = dev_pnjlim(vbe, q.state0_vbe, q.vt, q.t_vcrit, &mut icheck);
        vbc = dev_pnjlim(vbc, q.state0_vbc, q.vt, q.t_vcrit, &mut ichk1);
        if ichk1 == 1 {
            icheck = 1;
        }
        let vcrit = match q.t_sub_vcrit {
            Some(v) => v,
            None => VCRIT_DISABLED,
        };
        vsub = dev_pnjlim(vsub, q.state0_vsub, q.vt, vcrit, &mut ichk1);
        if ichk1 == 1 {
            icheck = 1;
        }
    }

    let op = q.op_point(vbe, vbc, vsub, gmin);

    // noncon guard (`bjtload.c:859-863`).
    if (phase != Phase::Fix || !q.off) && icheck == 1 {
        *noncon += 1;
    }

    q.vbe = vbe;
    q.vbc = vbc;
    q.vsub = vsub;
    q.cc = op.cc;
    q.state0_vbe = vbe;
    q.state0_vbc = vbc;
    q.state0_vsub = vsub;

    // `.op` internal currents (geqbx = geqcb = gcsub = 0).
    let ceqbe = q.type_ * (op.cc + op.cb - vbe * (op.gm + op.go + op.gpi) + vbc * op.go);
    let ceqbc = q.type_ * (-op.cc + vbe * (op.gm + op.go) - vbc * (op.gmu + op.go));
    let ceqsub = q.ttype * (op.cdsub - vsub * op.gdsub);

    // Blind stamps (`bjtload.c:925-959`): equal-index pairs accumulate, as
    // in the C pointer code; grounded (None) indices are skipped, matching
    // the diode load convention.
    let (m, tcoll, temit, gx, gpi, gmu, gm, go, gdsub) = (
        q.m, q.tcoll, q.temit, op.gx, op.gpi, op.gmu, op.gm, op.go, op.gdsub,
    );
    macro_rules! st {
        ($row:expr, $col:expr, $val:expr) => {
            if let (Some(r), Some(c)) = ($row, $col) {
                a.add(r, c, $val);
            }
        };
    }
    macro_rules! stb {
        ($row:expr, $val:expr) => {
            if let Some(r) = $row {
                b[r] += $val;
            }
        };
    }
    stb!(q.coll_cx, m * ceqbc);
    stb!(q.subst_con, m * ceqsub);
    stb!(q.base_prime, m * (-ceqbe - ceqbc));
    stb!(q.emit_prime, m * ceqbe);
    stb!(q.subst, m * (-ceqsub));

    st!(q.col, q.col, m * tcoll);
    st!(q.base, q.base, m * gx);
    st!(q.emit, q.emit, m * temit);
    st!(q.coll_cx, q.coll_cx, m * (gmu + go));
    st!(q.coll_cx, q.coll_cx, m * tcoll);
    st!(q.subst_con, q.subst_con, m * gdsub);
    st!(q.base_prime, q.base_prime, m * (gx + gpi + gmu));
    st!(q.emit_prime, q.emit_prime, m * (gpi + temit + gm + go));
    st!(q.col, q.coll_cx, m * (-tcoll));
    st!(q.base, q.base_prime, m * (-gx));
    st!(q.emit, q.emit_prime, m * (-temit));
    st!(q.coll_cx, q.col, m * (-tcoll));
    st!(q.coll_cx, q.base_prime, m * (gm - gmu));
    st!(q.coll_cx, q.emit_prime, m * (-gm - go));
    st!(q.base_prime, q.base, m * (-gx));
    st!(q.base_prime, q.coll_cx, m * (-gmu));
    st!(q.base_prime, q.emit_prime, m * (-gpi));
    st!(q.emit_prime, q.emit, m * (-temit));
    st!(q.emit_prime, q.coll_cx, m * (-go));
    st!(q.emit_prime, q.base_prime, m * (-gpi - gm));
    st!(q.subst, q.subst, m * gdsub);
    st!(q.subst, q.subst_con, m * (-gdsub));
    st!(q.subst_con, q.subst, m * (-gdsub));
}
