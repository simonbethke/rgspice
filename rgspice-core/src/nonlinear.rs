//! Stage S2 nonlinear `.op` solver: the faithful C `CKTop` chain
//! (`cktop.c`), `NIiter` protocol (`niiter.c`), convergence test
//! (`niconv.c`), the gmin/source ladders and the diode (level 1), BJT and
//! switch loads (`dioload.c`, `diotemp.c`, `bjtload.c`, `bjttemp.c`,
//! `swload.c`). Normative contract: `docs/netlist-subset.md`, sections
//! "S2 — solver", "Diode", "BJT", "Switch" and "Ladders".

use crate::error::{Error, Result};
use crate::expression;
use crate::lu::{self, Factor};
use crate::mna;
use crate::netlist::{
    Bjt, BjtModel, Circuit, Device, Diode, DiodeModel, Jfet, JfetModel, ModelDef, SwitchModel,
};
use crate::options::Options;

/// `KoverQ` (Boltzmann / elementary charge, `ngspice.h`), volts at 1 K.
const KOVERQ: f64 = 1.38064852e-23 / 1.6021766208e-19;
/// `CONST_E` (`ngspice.h`).
const CONST_E: f64 = std::f64::consts::E;
/// `CKTepsmin` (`cktinit.c:97`): floor for the saturation current.
const EPSMIN: f64 = 1e-28;
/// `SQRT2` (`ngspice.h`).
const SQRT_2: f64 = std::f64::consts::SQRT_2;
/// `MAX_EXP_ARG` (`defines.h`): clamp for the substrate `exp` argument.
const MAX_EXP_ARG: f64 = 709.0;
/// `VCRIT_DISABLED` (`bjtdefs.h`): `vcrit` of the substrate junction
/// limiting when `iss` is not given.
const VCRIT_DISABLED: f64 = 50.0;

/// The iteration phase (C `CKTmode` INITJCT/INITFIX/INITFLOAT bits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Junction initialization: diode `vd` starts at `tVcrit`.
    Jct,
    /// Fixed point: diode `vd` from `rhsOld`, limited.
    Fix,
    /// Full: diode `vd` from `rhsOld`, limited; the phase that converges.
    Float,
}

/// Outcome of one `NIiter` call (`niiter.c` error codes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NiResult {
    /// Converged (C: return 0).
    Converged,
    /// `maxIter` exhausted (C: `E_ITERLIM`).
    IterLim,
    /// Singular matrix (C: `E_SINGULAR`).
    Singular,
}

/// The per-iteration state of one diode instance (level 1).
#[derive(Debug, Clone)]
pub(crate) struct DiodeState {
    /// Anode (pos) external index; `None` when grounded.
    pos: Option<usize>,
    /// Cathode (neg) external index; `None` when grounded.
    neg: Option<usize>,
    /// Prime node (full index); equals `pos` when the model has no series
    /// resistance; `None` only when grounded and `rs == 0`.
    pos_prime: Option<usize>,
    /// `n·vt`.
    vte: f64,
    /// `nbv·vt`.
    vtebrk: f64,
    /// `totalSatCur` (`diotemp.c`), includes `area·m`.
    csat: f64,
    /// `vte·ln(vte/(√2·csat))`.
    t_vcrit: f64,
    /// Breakdown voltage `tBrkdwnV`; `Some` iff the model has `bv`.
    t_brkdwn: Option<f64>,
    /// Forward knee current `ikf·area·m`; `Some` iff given (parser
    /// guarantees ≥ `1e-28`).
    ikf: Option<f64>,
    /// Reverse knee current `ikr·area·m`; `Some` iff given.
    ikr: Option<f64>,
    /// Series conductance `(1/rs)·area·m` iff the model `rs ≠ 0`, else 0.
    gspr: f64,
    /// Instance `off` flag.
    off: bool,
    /// Current-iteration diode voltage (guess → solved).
    vd: f64,
    /// Current-iteration diode current (reported as `i(Dn)`).
    cd: f64,
    /// Current-iteration small-signal conductance.
    gd: f64,
    /// Previous-iteration `vd` (C `CKTstate0[DIOvoltage]`).
    state0_vd: f64,
}

impl DiodeState {
    /// The diode current and conductance for a trial voltage (`dioload.c`
    /// current model, knee correction and gmin terms).
    fn currents(&self, vd: f64, gmin: f64) -> (f64, f64) {
        let mut cdb: f64;
        let mut gdb: f64;
        if vd >= -3.0 * self.vte {
            let evd = (vd / self.vte).exp();
            cdb = self.csat * (evd - 1.0);
            gdb = self.csat * evd / self.vte;
        } else if self.t_brkdwn.is_none() || vd >= -self.t_brkdwn.unwrap_or(0.0) {
            let arg = (3.0 * self.vte / (vd * CONST_E)).powi(3);
            cdb = -self.csat * (1.0 + arg);
            gdb = self.csat * 3.0 * arg / vd;
        } else {
            let evrev = (-(self.t_brkdwn.unwrap_or(0.0) + vd) / self.vtebrk).exp();
            cdb = -self.csat * evrev;
            gdb = self.csat * evrev / self.vtebrk;
        }
        if let Some(ikf) = self.ikf {
            if vd >= -3.0 * self.vte && cdb > 1e-18 {
                let s = (cdb / ikf).sqrt();
                gdb = ((1.0 + s) * gdb - cdb * gdb / (2.0 * s * ikf)) / (1.0 + 2.0 * s + cdb / ikf);
                cdb /= 1.0 + s;
            }
        }
        if let Some(ikr) = self.ikr {
            if vd < -3.0 * self.vte && cdb < -1e-18 {
                let s = (cdb / -ikr).sqrt();
                gdb = ((1.0 + s) * gdb + cdb * gdb / (2.0 * s * ikr)) / (1.0 + 2.0 * s - cdb / ikr);
                cdb /= 1.0 + s;
            }
        }
        (cdb + gmin * vd, gdb + gmin)
    }

    /// Per-instance temperature setup (`diotemp.c:55-279`, level 1) and the
    /// breakdown fixed point; `nbv` default = model `n`, `satCur` floored at
    /// `EPSMIN`, no sidewall terms in S2.
    fn setup(
        dio: &Diode,
        pos: Option<usize>,
        neg: Option<usize>,
        pos_prime: Option<usize>,
        opts: &Options,
        model: &DiodeModel,
    ) -> Self {
        let t = opts.temp;
        let m = dio.m;
        let area = dio.area;
        let off = dio.off;
        let vt = KOVERQ * t;
        let vte = model.n * vt;
        let nbv = model.nbv.unwrap_or(model.n);
        let vtebrk = nbv * vt;
        let sat_cur = model.is.max(EPSMIN);
        let ln_ratio = (t / model.tnom).ln();
        let arg1 = (t / model.tnom - 1.0) * model.eg / vte;
        let arg2 = model.xti / model.n * ln_ratio;
        let csat = sat_cur * area * m * (arg1 + arg2).exp();
        let t_vcrit = vte * (vte / (SQRT_2 * csat)).ln();

        let t_brkdwn = match model.bv {
            Some(t_bv) => {
                let cbv = model.ibv * area * m;
                if cbv < csat * t_bv / vt {
                    Some(t_bv)
                } else {
                    let tol = opts.reltol * cbv;
                    let mut xbv = t_bv - nbv * vt * (1.0 + cbv / csat).ln();
                    for _ in 0..25 {
                        xbv = t_bv - nbv * vt * (cbv / csat + 1.0 - xbv / vt).ln();
                        let xcbv = csat * ((t_bv - xbv) / (nbv * vt)).exp() - csat + xbv / vt;
                        if (xcbv - cbv).abs() <= tol {
                            break;
                        }
                    }
                    Some(xbv)
                }
            }
            None => None,
        };

        Self {
            pos,
            neg,
            pos_prime,
            vte,
            vtebrk,
            csat,
            t_vcrit,
            t_brkdwn,
            ikf: model.ikf.map(|v| v * area * m),
            ikr: model.ikr.map(|v| v * area * m),
            gspr: if model.rs != 0.0 {
                (1.0 / model.rs) * area * m
            } else {
                0.0
            },
            off,
            vd: 0.0,
            cd: 0.0,
            gd: 0.0,
            state0_vd: 0.0,
        }
    }
}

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
    base: Option<usize>,
    /// Collector node (full index).
    col: Option<usize>,
    /// Emitter node (full index).
    emit: Option<usize>,
    /// Substrate node (full index); `None` when grounded.
    subst: Option<usize>,
    /// `basePrime`: prime row iff `rb ≠ 0`, else the base node; `None`
    /// only when `rb == 0` and the base is grounded.
    base_prime: Option<usize>,
    /// `emitPrime`: prime row iff `re ≠ 0`, else the emitter node.
    emit_prime: Option<usize>,
    /// `collCX` (= `colPrime`): prime row iff `rc ≠ 0`, else the
    /// collector node.
    coll_cx: Option<usize>,
    /// `substCon`: `basePrime` (LATERAL) / `collCX` (VERTICAL).
    subst_con: Option<usize>,
    /// `type` (+1 NPN / −1 PNP) and `ttype` (= `subs`).
    type_: f64,
    ttype: f64,
    /// Instance multiplier `m`.
    m: f64,
    /// Instance `off` flag.
    off: bool,
    /// `vt = KoverQ·T`.
    vt: f64,
    /// BE / BC / substrate saturation currents (0 when `iss` not given).
    be_sat: f64,
    bc_sat: f64,
    sub_sat: f64,
    /// `iss` given on the model line (selects the substrate branch).
    iss_given: bool,
    /// `tBEleakCur` / `tBCleakCur`.
    be_leak: f64,
    bc_leak: f64,
    /// `tBetaF` / `tBetaR`.
    beta_f: f64,
    beta_r: f64,
    /// `tVcrit`; `tSubVcrit` iff `iss` given.
    t_vcrit: f64,
    t_sub_vcrit: Option<f64>,
    /// `nf·vt` (BE junction), `nr·vt` (BC junction), `ne·vt` (BE leakage),
    /// `nc·vt` (BC leakage), `ns·vt` (substrate).
    vtn: f64,
    vtnc: f64,
    vtc: f64,
    vte: f64,
    vts: f64,
    /// `tinvEarlyVoltF/R`, `tinvRollOffF/R`.
    inv_early_f: f64,
    inv_early_r: f64,
    inv_roll_off_f: f64,
    inv_roll_off_r: f64,
    /// `nkf`; `None` when unset (the C `nkfGiven == 0` branch).
    nkf: Option<f64>,
    /// `tcollCond` / `temitCond` / `rbpi` (`tbaseResist`, since
    /// `tminBaseResist = 0` in S2).
    tcoll: f64,
    temit: f64,
    rbpi: f64,
    /// Current-iteration junction voltages (guess → solved).
    vbe: f64,
    vbc: f64,
    vsub: f64,
    /// Collector current `cc` of the last load.
    cc: f64,
    /// Previous-iteration voltages (C `CKTstate0`).
    state0_vbe: f64,
    state0_vbc: f64,
    state0_vsub: f64,
}

impl BjtState {
    /// Per-instance temperature setup (`bjttemp.c`) and node aliasing
    /// (`bjtsetup.c`); `.op`-only fields (no capacitances, no
    /// `irb`/`quasimod`).
    // The eight node indices are passed individually to mirror the C
    // instance fields (and to keep the aliasing rules local).
    #[allow(clippy::too_many_arguments)]
    fn setup(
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
    fn op_point(&self, vbe: f64, vbc: f64, vsub: f64, gmin: f64) -> BjtOpPoint {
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
        // tminBaseResist = 0 in S2 (no `irb` half-resistance branch).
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

/// `DEVpnjlim` (`devsup.c:49-84`): limit the per-iteration change of a PN
/// junction voltage; `check` is set to 1 iff the returned value differs
/// from the input (limiting fired).
fn dev_pnjlim(vnew: f64, vold: f64, vt: f64, vcrit: f64, check: &mut i32) -> f64 {
    let mut vnew = vnew;
    if vnew > vcrit && (vnew - vold).abs() > (vt + vt) {
        if vold > 0.0 {
            let arg = (vnew - vold) / vt;
            if arg > 0.0 {
                vnew = vold + vt * (2.0 + (arg - 2.0).ln());
            } else {
                vnew = vold - vt * (2.0 + (2.0 - arg).ln());
            }
        } else {
            vnew = vt * (vnew / vt).ln();
        }
        *check = 1;
    } else if vnew < 0.0 {
        let arg = if vold > 0.0 {
            -vold - 1.0
        } else {
            2.0 * vold - 1.0
        };
        if vnew < arg {
            vnew = arg;
            *check = 1;
        } else {
            *check = 0;
        }
    } else {
        *check = 0;
    }
    vnew
}

/// `DEVfetlim` (`devsup.c:92-151`): limit the per-iteration change of a
/// FET terminal voltage (`vto` = the pinch-off/threshold reference).
fn dev_fetlim(vnew: f64, vold: f64, vto: f64) -> f64 {
    let mut vnew = vnew;
    let vtsthi = (2.0 * (vold - vto)).abs() + 2.0;
    let vtstlo = (vold - vto).abs() + 1.0;
    let vtox = vto + 3.5;
    let delv = vnew - vold;

    if vold >= vto {
        if vold >= vtox {
            if delv <= 0.0 {
                // going off
                if vnew >= vtox {
                    if -delv > vtstlo {
                        vnew = vold - vtstlo;
                    }
                } else {
                    vnew = vnew.max(vto + 2.0);
                }
            } else {
                // staying on
                if delv >= vtsthi {
                    vnew = vold + vtsthi;
                }
            }
        } else {
            // middle region
            if delv <= 0.0 {
                vnew = vnew.max(vto - 0.5);
            } else {
                vnew = vnew.min(vto + 4.0);
            }
        }
    } else {
        // off
        if -delv > vtsthi {
            vnew = vold - vtsthi;
        } else {
            let vtemp = vto + 0.5;
            if vnew <= vtemp {
                if delv > vtstlo {
                    vnew = vold + vtstlo;
                }
            } else {
                vnew = vtemp;
            }
        }
    }
    vnew
}

/// The per-iteration state of one JFET instance (`jfetload.c`, R8).
#[derive(Debug, Clone)]
pub(crate) struct JfetState {
    /// Drain node (full index); `None` when grounded.
    drain: Option<usize>,
    /// Gate node (full index); `None` when grounded.
    gate: Option<usize>,
    /// Source node (full index); `None` when grounded.
    source: Option<usize>,
    /// Drain prime node (full index); aliases `drain` when `rd == 0`
    /// (C pointer-aliasing semantics, `jfetset.c:152-173`).
    drain_prime: Option<usize>,
    /// Source prime node (full index); aliases `source` when `rs == 0`
    /// (`jfetset.c:130-151`).
    source_prime: Option<usize>,
    /// `type_` (+1 njf / −1 pjf) as f64 (multiplies the branch voltages
    /// and the equivalent-source terms).
    type_: f64,
    /// Instance multiplier `m` (stamping only).
    m: f64,
    /// `off` flag.
    off: bool,
    /// `vt = T·KOVERQ` (thermal voltage of the instance temperature).
    t_vt: f64,
    /// `vtn = vt·n` (gate-diode emission scale).
    vtn: f64,
    /// `tThreshold` (temperature-scaled pinch-off reference).
    t_threshold: f64,
    /// `csat = tSatCur·area` (gate-diode saturation current).
    csat: f64,
    /// `vcrit = vt·ln(vt/(√2·tSatCur))` (junction-limit scale, unscaled
    /// `tSatCur`, `jfettemp.c:114`).
    v_crit: f64,
    /// `bFac = (1 − b)/(pb − vt0)` from the raw model values
    /// (`jfettemp.c:75-76`).
    b_fac: f64,
    /// `lambda` (channel-length modulation, C `JFETlModulation`).
    lambda: f64,
    /// `b` (Sydney-equation parameter, C `JFETb`).
    b: f64,
    /// `beta = tBeta·area` (`jfetload.c:92-95` per-device scaling).
    beta: f64,
    /// `gdpr = drainConduct·area` (`jfettemp.c:54-58`, `jfetload.c:93`).
    gdpr: f64,
    /// `gspr = sourceConduct·area` (`jfettemp.c:59-63`, `jfetload.c:95`).
    gspr: f64,
    /// `cdrain` of the last load (the reported current is `m·cdrain`).
    cdrain: f64,
    /// `state0` (9 DC slots: vgs, vgd, cg, cd, cgd, gm, gds, ggs, ggd;
    /// C order minus the charge slots, docs "R8 — divergences").
    state0: [f64; 9],
}

impl JfetState {
    /// Preprocess one JFET instance: temperature resolution (docs "R8 —
    /// `.op` semantics": instance `temp=` (°C) wins over `CKTtemp +
    /// dtemp`; the parser has folded the model defaults in), then the
    /// C `JFETinitTemp` / `JFETinitModel` quantities at the instance
    /// temperature (`jfettemp.c:79-126`).
    // The node indices are passed individually to mirror the C instance
    // fields (and to keep the prime-node aliasing rules local).
    #[allow(clippy::too_many_arguments)]
    fn setup(
        j: &Jfet,
        m: &JfetModel,
        opts: &Options,
        drain: Option<usize>,
        gate: Option<usize>,
        source: Option<usize>,
        drain_prime: Option<usize>,
        source_prime: Option<usize>,
    ) -> Self {
        // Instance temperature: `temp=` is °C (the parser stores °C);
        // otherwise `CKTtemp` (K) plus the plain-ΔT `dtemp`.
        const C_TO_K: f64 = 273.15;
        let t = match j.temp {
            Some(temp_c) => temp_c + C_TO_K,
            None => opts.temp + j.dtemp.unwrap_or(0.0),
        };
        let vt = t * KOVERQ;
        let vtn = vt * m.n;
        // `tSatCur = is·exp((T/tnom − 1)·eg/vtn)`, ×(T/tnom)^xti only
        // when `xti` was given (C `jfettemp.c:93-97`; the C default
        // `xti=3` is not applied — C behavior).
        let ratio1 = t / m.tnom - 1.0;
        let t_sat_cur = if let Some(xti) = m.xti {
            m.is * (ratio1 * m.eg / vtn).exp() * (ratio1 + 1.0).powf(xti)
        } else {
            m.is * (ratio1 * m.eg / vtn).exp()
        };
        let csat = t_sat_cur * j.area;
        let v_crit = vt * (vt / (SQRT_2 * t_sat_cur)).ln();
        let t_threshold = match m.vtotc {
            Some(vtotc) => m.vt0 + vtotc * (t - m.tnom),
            None => m.vt0 - m.tcv * (t - m.tnom),
        };
        let t_beta = match m.betatce {
            Some(betatce) => m.beta * 1.01f64.powf(betatce * (t - m.tnom)),
            None => m.beta * (t / m.tnom).powf(m.bex),
        };
        Self {
            drain,
            gate,
            source,
            drain_prime,
            source_prime,
            type_: m.type_ as f64,
            m: j.m,
            off: j.off,
            t_vt: vt,
            vtn,
            t_threshold,
            csat,
            v_crit,
            b_fac: (1.0 - m.b) / (m.pb - m.vt0),
            lambda: m.lambda,
            b: m.b,
            beta: t_beta * j.area,
            gdpr: if m.rd != 0.0 { j.area / m.rd } else { 0.0 },
            gspr: if m.rs != 0.0 { j.area / m.rs } else { 0.0 },
            cdrain: 0.0,
            state0: [0.0; 9],
        }
    }
}

/// The per-iteration state of one switch instance (`swload.c`).
#[derive(Debug, Clone)]
pub(crate) struct SwitchState {
    /// Switch positive node (full index); `None` when grounded.
    pos: Option<usize>,
    /// Switch negative node (full index); `None` when grounded.
    neg: Option<usize>,
    /// Control positive node (full index); `None` when grounded.
    ctrl_pos: Option<usize>,
    /// Control negative node (full index); `None` when grounded.
    ctrl_neg: Option<usize>,
    /// `vThreshold` / `vHysteresis`.
    vt: f64,
    vh: f64,
    /// `onConduct`: `1/ron`, else 1.0 S (`SW_ON_CONDUCTANCE`).
    gon: f64,
    /// `offConduct`: `1/roff`, else the setup-time `CKTgmin` snapshot
    /// (model-level, unchanged by the gmin ladders).
    goff: f64,
    /// Instance `on`/`off` flag (C `SWzero_stateGiven`); the parser has
    /// already folded the model `def_state` into `initial_state`.
    state_on: bool,
    /// `state0[SWswitchstate]`: REALLY_OFF = 0, REALLY_ON = 1,
    /// HYST_OFF = 2, HYST_ON = 3.
    state: f64,
    /// `state0[SWctrlvalue]` (written every load, never read).
    ctrl_value: f64,
    /// Conductance of the last load (`SWcond`).
    g: f64,
}

/// One R3 behavioral `VALUE={expr}` E/G source (docs "R3"): the parsed
/// expression (parameters folded at parse time) and its MNA coordinates.
struct ExpressionState {
    /// Output positive node (external index); `None` when grounded.
    pos: Option<usize>,
    /// Output negative node (external index); `None` when grounded.
    neg: Option<usize>,
    /// `true` for an `E` line (branch row present), `false` for `G`.
    is_v: bool,
    /// Branch row of an `E` source (full index); `None` for `G` lines.
    branch: Option<usize>,
    /// The parsed expression.
    expression: expression::Node,
    /// Netlist line (error reporting).
    line: u32,
    /// R18: precomputed Jacobian ASTs — `(external node index, ∂expr/∂v(n))`
    /// for every node the expression references and that exists in the
    /// circuit. `differentiate` is structural (iteration-independent), so
    /// the ASTs are built once here instead of per Newton iteration.
    /// Nodes outside this list contribute a ±0.0 Jacobian entry, whose
    /// stamps and `jsum` terms are bit-identical no-ops (matrix entries
    /// start at +0.0 and only ever receive `+=`, so they are never −0.0).
    jacs: Vec<(usize, expression::Node)>,
    /// R17: the constant part `f(rhs_old) − Σ J_k·rhs_old[k]` of the last
    /// load's linearization; the stamped `G` output current at the final
    /// solution is `i0 + Σ J_k(rhs_old)·x[k]` (docs "R17 — Terminal
    /// currents per device").
    i0: f64,
}

/// Evaluate a parsed expression against a solution vector (R3): the
/// parameter map is empty (the parser folds parameters to constants at
/// parse time); node voltages come from `sol` by name (`0`/`gnd` → 0.0,
/// an unknown name is an error).
fn eval_expression(
    x_expr: &expression::Node,
    sol: &[f64],
    node_names: &[String],
) -> std::result::Result<f64, expression::ExpressionError> {
    let params: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    let voltages = |name: &str| -> std::result::Result<f64, expression::ExpressionError> {
        if name == "0" || name == "gnd" {
            return Ok(0.0);
        }
        match node_names.iter().position(|n| n == name) {
            Some(i) => Ok(sol[i]),
            None => Err(expression::ExpressionError {
                msg: format!("unknown node '{name}' in expression"),
            }),
        }
    };
    let env = expression::Env {
        params: &params,
        voltages: &voltages,
    };
    expression::eval(x_expr, &env)
}

/// Per-solve timing breakdown for the R18 bench harness (test-only; the
/// counters are compiled out of production builds).
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct BenchCounters {
    /// Time in `load` excluding the `load_expressions` part.
    pub load_ns: u128,
    /// Time in `load_expressions` (expression evaluation + differentiation).
    pub expression_ns: u128,
    /// Time in `factorize_and_solve` (LU factor/refactor + back-substitution).
    pub factor_ns: u128,
    /// Number of linear solves (`factorize_and_solve` calls).
    pub solves: u64,
}

/// The full nonlinear circuit: the base (linear) MNA system extended with
/// prime nodes, the diode, BJT and switch states and the `NIiter`
/// bookkeeping.
pub(crate) struct NonlinearCircuit {
    /// Base matrix in full-system coordinates (no `diagGmin`).
    base_full_a: lu::Dense,
    /// Base right-hand side (source-induced) in full-system coordinates.
    base_full_b: Vec<f64>,
    /// Number of external (non-ground) nodes.
    n_ext: usize,
    /// Number of prime nodes.
    n_prime: usize,
    /// Total unknowns (external + prime + branch rows).
    n: usize,
    /// External node names (first appearance); the reported nodes.
    node_names: Vec<String>,
    /// Diode states in netlist order.
    diodes: Vec<DiodeState>,
    /// BJT states in netlist order.
    bjts: Vec<BjtState>,
    /// JFET states in netlist order.
    jfets: Vec<JfetState>,
    /// Switch states in netlist order.
    switches: Vec<SwitchState>,
    /// R3 behavioral expression sources in netlist order.
    expressions: Vec<ExpressionState>,
    /// First expression-evaluation error (R3): set by `load_expressions` on an
    /// `f`-evaluation failure; aborts the iteration (`niiter`) and is
    /// reported by `solve` before the convergence check.
    eval_error: Option<Error>,
    /// Current-iteration solution (written by `factorize_and_solve`).
    rhs: Vec<f64>,
    /// Previous-iteration solution.
    rhs_old: Vec<f64>,
    /// Loaded matrix of the current iteration (base + diode stamps, no
    /// `diagGmin`; added at each factorization attempt).
    a: lu::Dense,
    /// Loaded right-hand side (source-scaled base + diode `cdeq`).
    b: Vec<f64>,
    /// Iteration phase.
    phase: Phase,
    /// Full factorization required (C `SHOULDREORDER`).
    should_reorder: bool,
    /// Stored row order of the last successful full factorization.
    factor: Option<Factor>,
    /// Gmin shunt added to every diagonal entry.
    diag_gmin: f64,
    /// `CKTgmin` (stepped by `new_gmin`).
    gmin: f64,
    /// `CKTgshunt`.
    gshunt: f64,
    /// Source-stepping factor applied to the whole base rhs.
    src_fact: f64,
    /// Non-convergence count of the last `CKTload`.
    noncon: u32,
    /// Convergence tolerances.
    reltol: f64,
    abstol: f64,
    vntol: f64,
    /// `gminFactor` (ladder step factor).
    gmin_factor: f64,
    /// `NIiter` `maxIter` of the plain and final passes.
    itl1: i32,
    /// `NIiter` `maxIter` of the ladder passes (`dcTrcvMaxIter`).
    itl2: i32,
    /// `numGminSteps`.
    gmin_steps: i32,
    /// `numSrcSteps`.
    src_steps: i32,
    /// `noOpIter` (skip the plain Newton pass).
    noopiter: bool,
    /// `iterno` of the last `niiter` call.
    iters: i64,
    /// R18 bench timing breakdown (test builds only).
    #[cfg(test)]
    bench: BenchCounters,
}

impl NonlinearCircuit {
    /// Build the full-system base and the diode/BJT states. The parser
    /// guarantees every nonlinear device references a declared model of
    /// the right type; the lookup errors are kept for safety.
    fn new(circuit: &Circuit) -> Result<Self> {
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
                    // R3: the branch row of an E source shifts by the
                    // prime count (full-system coordinates).
                    // R18: cache the Jacobian ASTs for the referenced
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
            #[cfg(test)]
            bench: BenchCounters::default(),
        })
    }

    /// The loaded matrix (base + diode stamps, from the last `load`) with
    /// `diagGmin` added to every diagonal entry.
    fn loaded_a_with_diag(&self) -> lu::Dense {
        let mut a = self.a.clone();
        for i in 0..a.n() {
            a.add_diag(i, self.diag_gmin);
        }
        a
    }

    /// One `CKTload`: rebuild the loaded matrix and rhs (base + diode,
    /// BJT and switch stamps), updating the device states and `noncon`.
    fn load(&mut self) {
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
        #[cfg(test)]
        {
            let t2 = t0.elapsed().as_nanos();
            self.bench.load_ns += t1;
            self.bench.expression_ns += t2 - t1;
        }
        self.a = a;
        self.b = b;
    }

    /// Stamp the R3 expression sources (docs "R3 — Newton"): per source,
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
    ///   linear `f = gain·(v(cp) − v(cn))` reproduces the T1a Vccs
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
            // The Jacobian row at the previous iterate. R18: only the
            // referenced nodes (cached in `x.jacs`, in `node_names` order)
            // contribute; all others give a ±0.0 entry that is a bit no-op
            // (see the `ExpressionState::jacs` doc comment).
            let mut jsum = 0.0; // Σ J_k·v_k_old
            for (k, d) in x.jacs.iter() {
                let j = eval_expression(d, rhs_old, &self.node_names).unwrap_or(0.0);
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
            // R17: keep the constant part of the last load's linearization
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
    fn device_state0(&self) -> Vec<f64> {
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

    fn zero_device_state0(&mut self) {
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

    fn restore_device_state0(&mut self, s: &[f64]) {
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
        let mut a = self.loaded_a_with_diag();
        let mut b = self.b.clone();
        let mut keep_reorder = false;
        let factor = match (self.factor.as_ref(), self.should_reorder) {
            (Some(f), false) => match lu::refactor(&mut a, &mut b, f) {
                Ok(()) => f.clone(),
                Err(_) => {
                    keep_reorder = true;
                    self.should_reorder = true;
                    let mut a2 = self.loaded_a_with_diag();
                    let mut b2 = self.b.clone();
                    match lu::factor(&mut a2, &mut b2) {
                        Ok(f2) => {
                            a = a2;
                            b = b2;
                            f2
                        }
                        Err(_) => return Err(()),
                    }
                }
            },
            _ => match lu::factor(&mut a, &mut b) {
                Ok(f) => f,
                Err(_) => return Err(()),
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
            Err(_) => Err(()),
        }
    }

    /// One `NIiter` call (`niiter.c`): load → solve → convergence/phase
    /// protocol; at most `max_iter + 1` solves (the limit is checked after
    /// the solve).
    fn niiter(&mut self, max_iter: i32) -> NiResult {
        // R3: an expression-evaluation error from an earlier pass aborts
        // every further pass (the ladders too).
        if self.eval_error.is_some() {
            return NiResult::Singular;
        }
        let mut iterno: i64 = 0;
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
                return NiResult::Singular;
            }
            if iterno > i64::from(max_iter) {
                self.iters = iterno;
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
}

/// One diode's `.op` load (`dioload.c:140-263`, current model, stamps):
/// updates `vd`/`cd`/`gd`/`state0_vd` on `d`, stamps `a`/`b`, counts
/// `noncon` (guard: `!(FIX && off)`). Instance `off` zeroes `vd` in the
/// Jct/Fix init phases only; C's FLOAT branch has no off special case, so
/// an off diode stamps like a normal diode in FLOAT (R9).
fn load_diode(
    d: &mut DiodeState,
    phase: Phase,
    rhs_old: &[f64],
    gmin: f64,
    a: &mut lu::Dense,
    b: &mut [f64],
    noncon: &mut u32,
) {
    let mut check: i32 = 1;
    let vd = match phase {
        Phase::Jct => {
            if d.off {
                0.0
            } else {
                d.t_vcrit
            }
        }
        _ => {
            // C's FLOAT branch (`dioload.c:173-230`) has no off case: only
            // Fix forces `vd = 0` (`dioload.c:169-172`).
            if d.off && phase == Phase::Fix {
                0.0
            } else {
                let v_pos = d.pos_prime.map(|i| rhs_old[i]).unwrap_or(0.0);
                let v_neg = d.neg.map(|i| rhs_old[i]).unwrap_or(0.0);
                let mut v = v_pos - v_neg;
                if let Some(t_brk) = d.t_brkdwn {
                    if v < 0.0f64.min(-t_brk + 10.0 * d.vtebrk) {
                        let limited = dev_pnjlim(
                            -(v + t_brk),
                            -(d.state0_vd + t_brk),
                            d.vtebrk,
                            d.t_vcrit,
                            &mut check,
                        );
                        v = -(limited + t_brk);
                    } else {
                        v = dev_pnjlim(v, d.state0_vd, d.vte, d.t_vcrit, &mut check);
                    }
                } else {
                    v = dev_pnjlim(v, d.state0_vd, d.vte, d.t_vcrit, &mut check);
                }
                v
            }
        }
    };

    let (cd, gd) = d.currents(vd, gmin);

    if (phase != Phase::Fix || !d.off) && check == 1 {
        *noncon += 1;
    }

    d.vd = vd;
    d.cd = cd;
    d.gd = gd;
    d.state0_vd = vd;

    let cdeq = cd - gd * vd;
    if let Some(neg) = d.neg {
        b[neg] += cdeq;
    }
    if let Some(pp) = d.pos_prime {
        b[pp] -= cdeq;
    }
    if let Some(pos) = d.pos {
        a.add(pos, pos, d.gspr);
    }
    if let Some(neg) = d.neg {
        a.add(neg, neg, gd);
    }
    if let Some(pp) = d.pos_prime {
        a.add(pp, pp, gd + d.gspr);
    }
    if let (Some(pos), Some(pp)) = (d.pos, d.pos_prime) {
        a.add(pos, pp, -d.gspr);
        a.add(pp, pos, -d.gspr);
    }
    if let (Some(neg), Some(pp)) = (d.neg, d.pos_prime) {
        a.add(neg, pp, -gd);
        a.add(pp, neg, -gd);
    }
}

/// One BJT's `.op` load (`bjtload.c:241-329` init/`DEVpnjlim`, `:433-648`
/// currents, `:916-961` stamps): updates `vbe`/`vbc`/`vsub`/`cc`/`state0`
/// on `q`, stamps `a`/`b` (blindly, C pointer-aliasing semantics), counts
/// `noncon` (guard: `!(FIX && off)`).
fn load_bjt(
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

/// One JFET's `.op` load (`jfetload.c:99-221` init with `DEVpnjlim`/
/// `DEVfetlim`, `:227-250` gate diodes, `:252-326` the Sydney-University
/// channel equations, `:402` `cd = cdrain − cgd`, `:479-531` noncon,
/// state0 and stamps): updates the 9 DC slots and `state0` on `q`, stamps
/// `a`/`b` (blindly, C pointer-aliasing semantics), counts `noncon`. The
/// charge-storage block (`:403-475`) and the bypass block (`:175-205`)
/// are inert in `.op` and not ported (docs "R8 — divergences"); off
/// devices force `vgs = vgd = 0` in every phase and suppress their
/// noncon increments (recorded divergence).
// Mirrors `load_bjt`/`load_diode`: the device state, phase, tolerances
// and the matrix/rhs are passed individually, as in C.
#[allow(clippy::too_many_arguments)]
fn load_jfet(
    q: &mut JfetState,
    phase: Phase,
    rhs_old: &[f64],
    gmin: f64,
    reltol: f64,
    abstol: f64,
    a: &mut lu::Dense,
    b: &mut [f64],
    noncon: &mut u32,
) {
    let mut icheck: i32 = 1;
    let mut vgs: f64;
    let mut vgd: f64;
    let mut cghat = 0.0;
    let mut cdhat = 0.0;
    if q.off {
        // Divergence (docs "R8 — divergences"): off forces vgs = vgd = 0
        // in every phase (C zeroes them in JCT and Fix only).
        vgs = 0.0;
        vgd = 0.0;
    } else if phase == Phase::Jct {
        // `jfetload.c:112-115`: JCT, off == 0.
        vgs = -1.0;
        vgd = -1.0;
    } else {
        // Fix (off == 0) and Float: rhsOld form (`jfetload.c:148-158`).
        vgs = q.type_
            * (q.gate.map(|i| rhs_old[i]).unwrap_or(0.0)
                - q.source_prime.map(|i| rhs_old[i]).unwrap_or(0.0));
        vgd = q.type_
            * (q.gate.map(|i| rhs_old[i]).unwrap_or(0.0)
                - q.drain_prime.map(|i| rhs_old[i]).unwrap_or(0.0));
        // Predict the gate charge and drain current at the new voltages
        // (before the limits rewrite `state0`, `jfetload.c:162-171`).
        let delvgs = vgs - q.state0[0];
        let delvgd = vgd - q.state0[1];
        let delvds = delvgs - delvgd;
        cghat = q.state0[2] + q.state0[8] * delvgd + q.state0[7] * delvgs;
        cdhat = q.state0[3] + q.state0[5] * delvgs + q.state0[6] * delvds - q.state0[8] * delvgd;
        // Limit the branch voltages (`jfetload.c:206-220`); the vgs call
        // writes `icheck`, the vgd call `ichk1` (init 1), then the
        // `ichk1 == 1` merge.
        let mut ichk1: i32 = 1;
        vgs = dev_pnjlim(vgs, q.state0[0], q.t_vt, q.v_crit, &mut icheck);
        vgd = dev_pnjlim(vgd, q.state0[1], q.t_vt, q.v_crit, &mut ichk1);
        if ichk1 == 1 {
            icheck = 1;
        }
        vgs = dev_fetlim(vgs, q.state0[0], q.t_threshold);
        vgd = dev_fetlim(vgd, q.state0[1], q.t_threshold);
    }
    let vds = vgs - vgd;

    // Gate diodes (`jfetload.c:227-250`; `vt_temp = vtn` in `.op`, the
    // C `n`-scaled thermal voltage); reverse: `arg = (3·vt_temp/(v·e))³`.
    let vt_temp = q.vtn;
    let (cg0, ggs) = if vgs < -3.0 * vt_temp {
        let mut arg = 3.0 * vt_temp / (vgs * CONST_E);
        arg = arg * arg * arg;
        (
            -q.csat * (1.0 + arg) + gmin * vgs,
            q.csat * 3.0 * arg / vgs + gmin,
        )
    } else {
        let evgs = (vgs / vt_temp).exp();
        (
            q.csat * (evgs - 1.0) + gmin * vgs,
            q.csat * evgs / vt_temp + gmin,
        )
    };
    let (cgd, ggd) = if vgd < -3.0 * vt_temp {
        let mut arg = 3.0 * vt_temp / (vgd * CONST_E);
        arg = arg * arg * arg;
        (
            -q.csat * (1.0 + arg) + gmin * vgd,
            q.csat * 3.0 * arg / vgd + gmin,
        )
    } else {
        let evgd = (vgd / vt_temp).exp();
        (
            q.csat * (evgd - 1.0) + gmin * vgd,
            q.csat * evgd / vt_temp + gmin,
        )
    };
    let cg = cg0 + cgd;

    // Channel equations, Sydney-University variant (`jfetload.c:252-326`;
    // the textbook variant is `#ifdef notdef` in C and not ported).
    let vto = q.t_threshold;
    let cdrain;
    let gm;
    let gds;
    if vds >= 0.0 {
        let vgst = vgs - vto;
        if vgst <= 0.0 {
            // normal mode, cutoff region
            cdrain = 0.0;
            gm = 0.0;
            gds = 0.0;
        } else {
            let betap = q.beta * (1.0 + q.lambda * vds);
            let mut b_fac = q.b_fac;
            if vgst >= vds {
                // normal mode, linear region
                let apart = 2.0 * q.b + 3.0 * b_fac * (vgst - vds);
                let cpart = vds * (vds * (b_fac * vds - q.b) + vgst * apart);
                cdrain = betap * cpart;
                gm = betap * vds * (apart + 3.0 * b_fac * vgst);
                gds = betap * (vgst - vds) * apart + q.beta * q.lambda * cpart;
            } else {
                // normal mode, saturation region
                b_fac *= vgst;
                gm = betap * vgst * (2.0 * q.b + 3.0 * b_fac);
                let cpart = vgst * vgst * (q.b + b_fac);
                cdrain = betap * cpart;
                gds = q.lambda * q.beta * cpart;
            }
        }
    } else {
        let vgdt = vgd - vto;
        if vgdt <= 0.0 {
            // inverse mode, cutoff region
            cdrain = 0.0;
            gm = 0.0;
            gds = 0.0;
        } else {
            let betap = q.beta * (1.0 - q.lambda * vds);
            let mut b_fac = q.b_fac;
            if vgdt + vds >= 0.0 {
                // inverse mode, linear region
                let apart = 2.0 * q.b + 3.0 * b_fac * (vgdt + vds);
                let cpart = vds * (-vds * (-b_fac * vds - q.b) + vgdt * apart);
                cdrain = betap * cpart;
                gm = betap * vds * (apart + 3.0 * b_fac * vgdt);
                gds = betap * (vgdt + vds) * apart - q.beta * q.lambda * cpart - gm;
            } else {
                // inverse mode, saturation region
                b_fac *= vgdt;
                gm = -betap * vgdt * (2.0 * q.b + 3.0 * b_fac);
                let cpart = vgdt * vgdt * (q.b + b_fac);
                cdrain = -betap * cpart;
                gds = q.lambda * q.beta * cpart - gm;
            }
        }
    }

    // Equivalent drain current (`jfetload.c:402`); `cd` feeds the OP
    // report only in C (`id = cd`); rgspice reports `m·cdrain` (docs
    // "R8 — divergences").
    let cd = cdrain - cgd;
    q.cdrain = cdrain;

    // Convergence check (`jfetload.c:479-489`): the C guard is always
    // true in `.op` (`MODEUIC` unset); note the `>=`/`>` asymmetry.
    // Off devices suppress all noncon (recorded divergence).
    if !q.off
        && (icheck == 1
            || (cghat - cg).abs() >= reltol * cghat.abs().max(cg.abs()) + abstol
            || (cdhat - cd).abs() > reltol * cdhat.abs().max(cd.abs()) + abstol)
    {
        *noncon += 1;
    }

    // state0 (C order minus the charge slots).
    q.state0 = [vgs, vgd, cg, cd, cgd, gm, gds, ggs, ggd];

    // Current vector and Y matrix (`jfetload.c:504-531`), blind `+=`
    // (prime-node aliasing when `rd`/`rs` = 0 matches C pointer
    // semantics; `load` rebuilds `a`/`b` fresh each pass).
    let m = q.m;
    let ceqgd = q.type_ * (cgd - ggd * vgd);
    let ceqgs = q.type_ * ((cg - cgd) - ggs * vgs);
    let cdreq = q.type_ * ((cd + cgd) - gds * vds - gm * vgs);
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
    stb!(q.gate, m * (-ceqgs - ceqgd));
    stb!(q.drain_prime, m * (-cdreq + ceqgd));
    stb!(q.source_prime, m * (cdreq + ceqgs));

    st!(q.drain, q.drain_prime, m * (-q.gdpr));
    st!(q.gate, q.drain_prime, m * (-ggd));
    st!(q.gate, q.source_prime, m * (-ggs));
    st!(q.source, q.source_prime, m * (-q.gspr));
    st!(q.drain_prime, q.drain, m * (-q.gdpr));
    st!(q.drain_prime, q.gate, m * (gm - ggd));
    st!(q.drain_prime, q.source_prime, m * (-gds - gm));
    st!(q.source_prime, q.gate, m * (-ggs - gm));
    st!(q.source_prime, q.source, m * (-q.gspr));
    st!(q.source_prime, q.drain_prime, m * (-gds));
    st!(q.drain, q.drain, m * q.gdpr);
    st!(q.gate, q.gate, m * (ggd + ggs));
    st!(q.source, q.source, m * q.gspr);
    st!(q.drain_prime, q.drain_prime, m * (q.gdpr + gds + ggd));
    st!(
        q.source_prime,
        q.source_prime,
        m * (q.gspr + gds + gm + ggs)
    );
}

/// One switch's `.op` load (`swload.c:31-146`): the state machine (JCT/FIX
/// from the `on`/`off` flag, FLOAT from the hysteresis bands), the
/// `noncon` count (FLOAT state change only) and the plain conductance
/// stamp (no rhs, no gmin, the control nodes are never stamped).
fn load_switch(
    s: &mut SwitchState,
    phase: Phase,
    rhs_old: &[f64],
    a: &mut lu::Dense,
    noncon: &mut u32,
) {
    // C state values.
    const REALLY_OFF: f64 = 0.0;
    const REALLY_ON: f64 = 1.0;
    const HYST_OFF: f64 = 2.0;
    const HYST_ON: f64 = 3.0;

    let old_current_state = s.state;
    let v_ctrl = s.ctrl_pos.map(|i| rhs_old[i]).unwrap_or(0.0)
        - s.ctrl_neg.map(|i| rhs_old[i]).unwrap_or(0.0);

    let current: f64;
    match phase {
        Phase::Jct | Phase::Fix => {
            // `SWzero_stateGiven` resolution (swload.c:45-60).
            if s.state_on {
                let on = if s.vh >= 0.0 {
                    v_ctrl > s.vt + s.vh
                } else {
                    v_ctrl > s.vt - s.vh
                };
                current = if on { REALLY_ON } else { HYST_ON };
            } else {
                let off = if s.vh >= 0.0 {
                    v_ctrl < s.vt - s.vh
                } else {
                    v_ctrl < s.vt + s.vh
                };
                current = if off { REALLY_OFF } else { HYST_OFF };
            }
        }
        Phase::Float => {
            if s.vh > 0.0 {
                if v_ctrl > s.vt + s.vh {
                    current = REALLY_ON;
                } else if v_ctrl < s.vt - s.vh {
                    current = REALLY_OFF;
                } else {
                    current = old_current_state;
                }
            } else {
                if v_ctrl > s.vt - s.vh {
                    current = REALLY_ON;
                } else if v_ctrl < s.vt + s.vh {
                    current = REALLY_OFF;
                } else {
                    // Hysteresis band: C resolves from
                    // `previous_state = state1` (swload.c:81-91). In
                    // `.op` `state1` is never written → 0.0 = REALLY_OFF
                    // → HYST_ON (documented artifact; the other table
                    // rows are unreachable here).
                    current = HYST_ON;
                }
            }
            // A FLOAT state change forces one more iteration
            // (swload.c:94-97); JCT/FIX changes never count.
            if current != old_current_state {
                *noncon += 1;
            }
        }
    }

    s.state = current;
    s.ctrl_value = v_ctrl;
    s.g = if current == REALLY_ON || current == HYST_ON {
        s.gon
    } else {
        s.goff
    };

    macro_rules! st {
        ($row:expr, $col:expr, $val:expr) => {
            if let (Some(r), Some(c)) = ($row, $col) {
                a.add(r, c, $val);
            }
        };
    }
    st!(s.pos, s.pos, s.g);
    st!(s.pos, s.neg, -s.g);
    st!(s.neg, s.pos, -s.g);
    st!(s.neg, s.neg, s.g);
}

/// R17: the terminal currents of one re-stamped device: for every terminal
/// with a row (external node), the row sum `(a·x)[r] − b[r]` — the current
/// flowing from that node **into** the device. A grounded terminal (`None`)
/// has no row; it receives the KCL complement (the negative sum of the
/// known terminal currents), split evenly between all grounded terminals
/// (docs "R17 — Subcircuit pin currents"; the split never affects a pin
/// current, as all grounded terminals sit on the same net).
fn restamped_terminals(a: &lu::Dense, b: &[f64], x: &[f64], rows: &[Option<usize>]) -> Vec<f64> {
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
    /// JFET drain currents `m·cdrain` in netlist order (docs "R8 —
    /// divergences": not C's OP `id = cd`).
    pub(crate) jfet_currents: Vec<f64>,
    /// Switch currents `g·(v(n+) − v(n−))` in netlist order.
    pub(crate) switch_currents: Vec<f64>,
    /// R3 expression-source currents in netlist order: the branch current
    /// for an `E` source (positive n+ → n−), the expression value for a
    /// `G` source.
    pub(crate) expression_currents: Vec<f64>,
    /// R17: per-diode terminal currents `[I(pos), I(neg)]` (current into
    /// the device), in netlist order; empty when the circuit has no `X`
    /// instance (the report does not need them).
    pub(crate) diode_terminals: Vec<[f64; 2]>,
    /// R17: per-BJT terminal currents `[I(base), I(col), I(emit),
    /// I(subst)]`, in netlist order; empty without an `X` instance.
    pub(crate) bjt_terminals: Vec<[f64; 4]>,
    /// R17: per-JFET terminal currents `[I(drain), I(gate), I(source)]`,
    /// in netlist order; empty without an `X` instance.
    pub(crate) jfet_terminals: Vec<[f64; 3]>,
    /// R17: per-expression-source terminal currents `[I(pos), I(neg)]`
    /// (an `E` source: the branch current; a `G` source: the stamped
    /// linearized output), in netlist order; empty without an `X`
    /// instance.
    pub(crate) expression_terminals: Vec<[f64; 2]>,
    /// Solve-time warnings (R8: the `fc > 0.95` depletion-cap clamp).
    pub(crate) warnings: Vec<String>,
    /// R18 bench timing breakdown (test builds only).
    #[cfg(test)]
    pub(crate) bench: BenchCounters,
}

/// Solve a circuit with nonlinear devices: the full `CKTop` chain (plain
/// Newton pass, then the gmin/source ladders).
pub(crate) fn solve(circuit: &Circuit) -> Result<NonlinearSolution> {
    let mut nc = NonlinearCircuit::new(circuit)?;
    let converged = if nc.noopiter {
        nc.ladders()
    } else {
        match nc.niiter(nc.itl1) {
            NiResult::Converged => true,
            _ => nc.ladders(),
        }
    };
    // R3: an expression-evaluation error outranks the convergence check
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
    // R3: E sources report their branch current (positive n+ → n−); G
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
    // R17: the subcircuit pin-current report needs every nonlinear
    // device's terminal currents at the converged point. Re-stamp each
    // device into a fresh zero matrix with the final load's inputs
    // (phase/rhs_old/gmin/tolerances) and read its terminal row sums. At
    // convergence `noncon == 0`, so no limiter fired in the last load and
    // the clone's `state0` equals the recomputed junction voltages — the
    // re-stamp reproduces the last load's stamps bit-identically
    // (diode/BJT; the JFET limiter `dev_fetlim` is not counted in
    // `noncon` and only fires for iterate changes of ~1 V and more,
    // pathological — docs R17). Gated on `X` instances: decks without
    // them keep the previous cost (R18 bench).
    let mut diode_terminals = Vec::with_capacity(nc.diodes.len());
    let mut bjt_terminals = Vec::with_capacity(nc.bjts.len());
    let mut jfet_terminals = Vec::with_capacity(nc.jfets.len());
    let mut expression_terminals = Vec::with_capacity(nc.expressions.len());
    if !circuit.instances.is_empty() {
        let phase = nc.phase;
        let gmin = nc.gmin;
        let reltol = nc.reltol;
        let abstol = nc.abstol;
        let rhs_old = &nc.rhs_old;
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
                // G source: the stamped linearized output of the last
                // load — `i0 + Σ J_k(rhs_old)·x[k]` (the Jacobian stays
                // frozen at rhs_old, exactly as `load_expressions` stamps it).
                // A grounded terminal has no row to read; it gets the KCL
                // complement, and with both terminals grounded the device
                // stamps nothing (docs R17).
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
    }
    // R8: the `fc` clamp warning, computed once per model from the raw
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netlist::NodeRef;

    #[test]
    fn pnjlim_limits_large_forward_jump() {
        let mut check = 0;
        // |2.0 − 0.025| > 2·vt → limited to the logarithmic step.
        let v = dev_pnjlim(2.0, 0.025, 0.025, 0.001, &mut check);
        let arg: f64 = (2.0 - 0.025) / 0.025;
        assert!((v - (0.025 + 0.025 * (2.0 + (arg - 2.0).ln()))).abs() < 1e-12);
        assert_eq!(check, 1);

        // Small change, no limit.
        let v = dev_pnjlim(0.03, 0.025, 0.025, 0.001, &mut check);
        assert_eq!(v, 0.03);
        assert_eq!(check, 0);
    }

    #[test]
    fn pnjlim_clamps_deep_negative() {
        let mut check = 0;
        // vold < 0 → arg = 2·vold − 1 = −1.1; −1.5 < −1.1 → clamp.
        let v = dev_pnjlim(-1.5, -0.05, 0.025, 0.001, &mut check);
        assert_eq!(v, -1.1);
        assert_eq!(check, 1);
        // −1.0 ≥ −1.1 → untouched, check cleared.
        let v = dev_pnjlim(-1.0, -0.05, 0.025, 0.001, &mut check);
        assert_eq!(v, -1.0);
        assert_eq!(check, 0);
    }

    #[test]
    fn diode_currents_forward_and_reverse() {
        let mut d = DiodeState {
            pos: Some(0),
            neg: Some(1),
            pos_prime: Some(0),
            vte: 0.025865,
            vtebrk: 0.025865,
            csat: 1e-14,
            t_vcrit: 0.001,
            t_brkdwn: None,
            ikf: None,
            ikr: None,
            gspr: 0.0,
            off: false,
            vd: 0.0,
            cd: 0.0,
            gd: 0.0,
            state0_vd: 0.0,
        };
        // Forward: I ≈ is·e^{vd/vte} − is + gmin·vd.
        let (cd, gd) = d.currents(0.7, 1e-12);
        let expected = 1e-14 * (0.7f64 / 0.025865).exp() - 1e-14;
        assert!((cd - expected).abs() < 1e-15 + expected * 1e-9);
        assert!(gd > 0.0);

        // Reverse (no bv): cdb < 0 with |cdb| < is, gdb > 0.
        let (cd, gd) = d.currents(-0.3, 0.0);
        assert!(cd < 0.0);
        assert!(cd.abs() < 1e-14);
        assert!(gd > 0.0);

        // Breakdown branch.
        d.t_brkdwn = Some(5.0);
        let (cd, gd) = d.currents(-6.0, 0.0);
        let expected = -1e-14 * (-(5.0f64 + -6.0) / 0.025865).exp();
        assert!((cd - expected).abs() < 1e-26);
        assert!(gd > 0.0);
    }

    /// A BJT state from the parsed pieces (`bjttemp.c` formulas, T = tnom).
    fn bjt_state(is: f64, tnom: f64, temp: f64) -> BjtState {
        let m = Bjt {
            name: "Q1".to_string(),
            node_base: NodeRef::Named("b".to_string()),
            node_col: NodeRef::Named("c".to_string()),
            node_emit: NodeRef::Ground,
            node_subst: NodeRef::Ground,
            model: "QM".to_string(),
            area: 1.0,
            areab: 1.0,
            areac: 1.0,
            m: 1.0,
            off: false,
            ic: None,
            icvbe: None,
            icvce: None,
        };
        let mut bm = BjtModel::s2_defaults(1, tnom);
        bm.is = is;
        let opts = Options {
            temp,
            tnom,
            ..Options::default()
        };
        BjtState::setup(
            &m,
            &bm,
            &opts,
            Some(0),
            Some(1),
            None,
            None,
            None,
            None,
            None,
            None,
        )
    }

    #[test]
    fn bjt_op_point_forward() {
        // Hand-computed (T = tnom = 300.15 K, factlog = 0):
        // vt = 0.025865, tSatCur = 1e-16, vtn = vtnc = vt, betaF = 100.
        let q = bjt_state(1e-16, 300.15, 300.15);
        let op = q.op_point(0.7, 0.0, 0.0, 1e-12);
        let vt = KOVERQ * 300.15;
        let evbe = (0.7 / vt).exp();
        let cbe = 1e-16 * (evbe - 1.0);
        let gbe = 1e-16 * evbe / vt;
        // vbc = 0: cbc = 0, gbc = bc_sat/vtnc; no Early/roll-off: qb = 1.
        let gbc = 1e-16 / vt;
        let cben = 1e-12 * 0.7;
        let cb = cbe / 100.0 + cben;
        let cc = cbe;
        assert!((op.cb - cb).abs() < 1e-9 * cb.max(1e-12));
        assert!((op.cc - cc).abs() < 1e-9 * cc);
        let go = gbc; // (gbc + 0·dqbdvc)/qb
        let gm = gbe - go;
        assert!((op.go - go).abs() < 1e-9 * go.max(1e-15));
        assert!((op.gm - gm).abs() < 1e-9 * gm.max(1e-15));
        // No base resistance: gx = 0 (the 1/gx branch is skipped).
        assert_eq!(op.gx, 0.0);
        let gpi = gbe / 100.0 + 1e-12;
        let gmu = gbc + 1e-12;
        assert!((op.gpi - gpi).abs() < 1e-9 * gpi.max(1e-15));
        assert!((op.gmu - gmu).abs() < 1e-9 * gmu.max(1e-15));
        // No `iss`: cdsub = gmin·vsub = 0, gdsub = gmin.
        assert_eq!(op.cdsub, 0.0);
        assert_eq!(op.gdsub, 1e-12);
    }

    #[test]
    fn bjt_op_point_reverse() {
        // vbe = −1 V and vbc = −2 V: the reverse branches apply
        // (arg = (3·vtn/(v·e))³, cubed), gmin = 0, qb = 1, βF = 100,
        // βR = 1.
        let q = bjt_state(1e-16, 300.15, 300.15);
        let op = q.op_point(-1.0, -2.0, 0.0, 0.0);
        let vt = KOVERQ * 300.15;
        let mut arg = 3.0 * vt / -CONST_E;
        arg = arg * arg * arg;
        let cbe = -1e-16 * (1.0 + arg);
        let mut argc = 3.0 * vt / (-2.0 * CONST_E);
        argc = argc * argc * argc;
        let cbc = -1e-16 * (1.0 + argc);
        let cc = cbe - cbc - cbc;
        let cb = cbe / 100.0 + cbc;
        assert!((op.cc - cc).abs() < 1e-9 * cc.abs().max(1e-16));
        assert!((op.cb - cb).abs() < 1e-9 * cb.abs().max(1e-16));
        // Both junctions reverse: cbe and cbc are negative.
        assert!(cbe < 0.0);
        assert!(cbc < 0.0);
    }

    #[test]
    fn bjt_setup_temperature_scaling() {
        // T = 2·tnom: bfactor = (xtb·ln2)^... = 1 (xtb = 0),
        // factlog = ln2·eg/vt + xti·ln2 with vt at T.
        let q = bjt_state(1e-16, 300.15, 600.30);
        let t = 600.30;
        let vt = KOVERQ * t;
        let ln2 = 2.0f64.ln();
        let factlog = (t / 300.15 - 1.0) * 1.11 / vt + 3.0 * ln2;
        let t_sat = 1.0 * 1e-16 * factlog.exp();
        assert!((q.vt - vt).abs() < 1e-12 * vt);
        assert!((q.be_sat - t_sat).abs() < 1e-9 * t_sat);
        assert!((q.bc_sat - t_sat).abs() < 1e-9 * t_sat);
        assert!((q.vtn - vt).abs() < 1e-12 * vt);
        assert!((q.vtnc - vt).abs() < 1e-12 * vt);
        assert!((q.beta_f - 100.0).abs() < 1e-9);
        // tVcrit = vt·ln(vt/(√2·tSatCur)).
        let t_vcrit = vt * (vt / (SQRT_2 * t_sat)).ln();
        assert!((q.t_vcrit - t_vcrit).abs() < 1e-9 * t_vcrit);
        // No `iss` → no substrate saturation current.
        assert_eq!(q.sub_sat, 0.0);
        assert!(!q.iss_given);
        assert_eq!(q.t_sub_vcrit, None);
    }

    fn switch_state(state_on: bool, vt: f64, vh: f64, neg: Option<usize>) -> SwitchState {
        SwitchState {
            pos: Some(0),
            neg,
            ctrl_pos: Some(1),
            ctrl_neg: None,
            vt,
            vh,
            gon: 2.0,
            goff: 0.5,
            state_on,
            state: 0.0,
            ctrl_value: 0.0,
            g: 0.0,
        }
    }

    #[test]
    fn switch_state_machine() {
        // C states: REALLY_OFF = 0, REALLY_ON = 1, HYST_OFF = 2,
        // HYST_ON = 3.
        //
        // No `on` flag, vt = vh = 0, v_ctrl = 0: JCT → HYST_OFF (0 < 0
        // is false), g = goff; a JCT/FIX state change is never counted.
        let mut s = switch_state(false, 0.0, 0.0, None);
        let mut a = lu::Dense::zeros(2);
        let mut noncon = 0u32;
        load_switch(&mut s, Phase::Jct, &[0.0, 0.0], &mut a, &mut noncon);
        assert_eq!(s.state, 2.0);
        assert_eq!(s.g, 0.5);
        assert_eq!(noncon, 0);
        assert_eq!(a.get(0, 0), 0.5);

        // The same switch in FLOAT with v_ctrl = 0: inside the degenerate
        // band; state1 = 0 (REALLY_OFF, the documented `.op` artifact) →
        // HYST_ON, g = gon, and the state change forces one more
        // iteration (the documented flip).
        load_switch(&mut s, Phase::Float, &[0.0, 0.0], &mut a, &mut noncon);
        assert_eq!(s.state, 3.0);
        assert_eq!(s.g, 2.0);
        assert_eq!(noncon, 1);
        assert_eq!(s.ctrl_value, 0.0);
        assert_eq!(a.get(0, 0), 2.5);

        // An `on` switch, vt = vh = 0, v_ctrl = 0: JCT → HYST_ON,
        // g = gon; the two-node stamp (neg = 1) hits all four entries.
        let mut s = switch_state(true, 0.0, 0.0, Some(1));
        let mut a = lu::Dense::zeros(2);
        let mut noncon = 0u32;
        load_switch(&mut s, Phase::Jct, &[0.0, 0.0], &mut a, &mut noncon);
        assert_eq!(s.state, 3.0);
        assert_eq!(s.g, 2.0);
        assert_eq!(noncon, 0);
        assert_eq!(a.get(0, 0), 2.0);
        assert_eq!(a.get(0, 1), -2.0);
        assert_eq!(a.get(1, 0), -2.0);
        assert_eq!(a.get(1, 1), 2.0);

        // off, vt = 1, v_ctrl = 0: FLOAT → REALLY_OFF (0 < 1 − 0), no
        // state change → no noncon.
        let mut s = switch_state(false, 1.0, 0.0, None);
        let mut a = lu::Dense::zeros(2);
        let mut noncon = 0u32;
        load_switch(&mut s, Phase::Float, &[0.0, 0.0], &mut a, &mut noncon);
        assert_eq!(s.state, 0.0);
        assert_eq!(s.g, 0.5);
        assert_eq!(noncon, 0);

        // FLOAT with positive hysteresis (vh = 1): v_ctrl = 5 is inside
        // the band [4, 6] → the old state (HYST_ON) is kept, no noncon.
        let mut s = switch_state(false, 5.0, 1.0, None);
        s.state = 3.0;
        let mut a = lu::Dense::zeros(2);
        let mut noncon = 0u32;
        load_switch(&mut s, Phase::Float, &[0.0, 5.0], &mut a, &mut noncon);
        assert_eq!(s.state, 3.0);
        assert_eq!(s.g, 2.0);
        assert_eq!(noncon, 0);
        assert_eq!(s.ctrl_value, 5.0);
    }
}
