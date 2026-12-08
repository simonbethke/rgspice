//! Diode (level 1) per-iteration state and `.op` load (`dioload.c`,
//! `diotemp.c`).

use super::{limits::dev_pnjlim, Phase, CONST_E, EPSMIN, KOVERQ, SQRT_2};
use crate::lu;
use crate::netlist::{Diode, DiodeModel};
use crate::options::Options;

/// The per-iteration state of one diode instance (level 1).
#[derive(Debug, Clone)]
pub(crate) struct DiodeState {
    /// Anode (pos) external index; `None` when grounded.
    pub(super) pos: Option<usize>,
    /// Cathode (neg) external index; `None` when grounded.
    pub(super) neg: Option<usize>,
    /// Prime node (full index); equals `pos` when the model has no series
    /// resistance; `None` only when grounded and `rs == 0`.
    pub(super) pos_prime: Option<usize>,
    /// `n·vt`.
    pub(super) vte: f64,
    /// `nbv·vt`.
    pub(super) vtebrk: f64,
    /// `totalSatCur` (`diotemp.c`), includes `area·m`.
    pub(super) csat: f64,
    /// `vte·ln(vte/(√2·csat))`.
    pub(super) t_vcrit: f64,
    /// Breakdown voltage `tBrkdwnV`; `Some` iff the model has `bv`.
    pub(super) t_brkdwn: Option<f64>,
    /// Forward knee current `ikf·area·m`; `Some` iff given (parser
    /// guarantees ≥ `1e-28`).
    pub(super) ikf: Option<f64>,
    /// Reverse knee current `ikr·area·m`; `Some` iff given.
    pub(super) ikr: Option<f64>,
    /// Series conductance `(1/rs)·area·m` iff the model `rs ≠ 0`, else 0.
    pub(super) gspr: f64,
    /// Instance `off` flag.
    pub(super) off: bool,
    /// Current-iteration diode voltage (guess → solved).
    pub(super) vd: f64,
    /// Current-iteration diode current (reported as `i(Dn)`).
    pub(super) cd: f64,
    /// Current-iteration small-signal conductance.
    pub(super) gd: f64,
    /// Previous-iteration `vd` (C `CKTstate0[DIOvoltage]`).
    pub(super) state0_vd: f64,
}

impl DiodeState {
    /// The diode current and conductance for a trial voltage (`dioload.c`
    /// current model, knee correction and gmin terms).
    pub(super) fn currents(&self, vd: f64, gmin: f64) -> (f64, f64) {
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
    pub(super) fn setup(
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

/// One diode's `.op` load (`dioload.c:140-263`, current model, stamps):
/// updates `vd`/`cd`/`gd`/`state0_vd` on `d`, stamps `a`/`b`, counts
/// `noncon` (guard: `!(FIX && off)`). Instance `off` zeroes `vd` in the
/// Jct/Fix init phases only; C's FLOAT branch has no off special case, so
/// an off diode stamps like a normal diode in FLOAT (R9).
pub(super) fn load_diode(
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
