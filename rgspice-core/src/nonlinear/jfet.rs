//! JFET per-iteration state and `.op` load (`jfetload.c`, `jfettemp.c`,
//! `jfetset.c`).

use super::{
    limits::{dev_fetlim, dev_pnjlim},
    Phase, CONST_E, KOVERQ, SQRT_2,
};
use crate::lu;
use crate::netlist::{Jfet, JfetModel};
use crate::options::Options;

/// The per-iteration state of one JFET instance (`jfetload.c`).
#[derive(Debug, Clone)]
pub(crate) struct JfetState {
    /// Drain node (full index); `None` when grounded.
    pub(super) drain: Option<usize>,
    /// Gate node (full index); `None` when grounded.
    pub(super) gate: Option<usize>,
    /// Source node (full index); `None` when grounded.
    pub(super) source: Option<usize>,
    /// Drain prime node (full index); aliases `drain` when `rd == 0`
    /// (C pointer-aliasing semantics, `jfetset.c:152-173`).
    pub(super) drain_prime: Option<usize>,
    /// Source prime node (full index); aliases `source` when `rs == 0`
    /// (`jfetset.c:130-151`).
    pub(super) source_prime: Option<usize>,
    /// `type_` (+1 njf / −1 pjf) as f64 (multiplies the branch voltages
    /// and the equivalent-source terms).
    pub(super) type_: f64,
    /// Instance multiplier `m` (stamping only).
    pub(super) m: f64,
    /// `off` flag.
    pub(super) off: bool,
    /// `vt = T·KOVERQ` (thermal voltage of the instance temperature).
    pub(super) t_vt: f64,
    /// `vtn = vt·n` (gate-diode emission scale).
    pub(super) vtn: f64,
    /// `tThreshold` (temperature-scaled pinch-off reference).
    pub(super) t_threshold: f64,
    /// `csat = tSatCur·area` (gate-diode saturation current).
    pub(super) csat: f64,
    /// `vcrit = vt·ln(vt/(√2·tSatCur))` (junction-limit scale, unscaled
    /// `tSatCur`, `jfettemp.c:114`).
    pub(super) v_crit: f64,
    /// `bFac = (1 − b)/(pb − vt0)` from the raw model values
    /// (`jfettemp.c:75-76`).
    pub(super) b_fac: f64,
    /// `lambda` (channel-length modulation, C `JFETlModulation`).
    pub(super) lambda: f64,
    /// `b` (Sydney-equation parameter, C `JFETb`).
    pub(super) b: f64,
    /// `beta = tBeta·area` (`jfetload.c:92-95` per-device scaling).
    pub(super) beta: f64,
    /// `gdpr = drainConduct·area` (`jfettemp.c:54-58`, `jfetload.c:93`).
    pub(super) gdpr: f64,
    /// `gspr = sourceConduct·area` (`jfettemp.c:59-63`, `jfetload.c:95`).
    pub(super) gspr: f64,
    /// `cdrain` of the last load (the reported current is `m·cdrain`).
    pub(super) cdrain: f64,
    /// `state0` (9 DC slots: vgs, vgd, cg, cd, cgd, gm, gds, ggs, ggd;
    /// C order minus the charge slots, a recorded divergence).
    pub(super) state0: [f64; 9],
}

impl JfetState {
    /// Preprocess one JFET instance: temperature resolution (instance
    /// `temp=` (°C) wins over `CKTtemp +
    /// dtemp`; the parser has folded the model defaults in), then the
    /// C `JFETinitTemp` / `JFETinitModel` quantities at the instance
    /// temperature (`jfettemp.c:79-126`).
    // The node indices are passed individually to mirror the C instance
    // fields (and to keep the prime-node aliasing rules local).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn setup(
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

/// One JFET's `.op` load (`jfetload.c:99-221` init with `DEVpnjlim`/
/// `DEVfetlim`, `:227-250` gate diodes, `:252-326` the Sydney-University
/// channel equations, `:402` `cd = cdrain − cgd`, `:479-531` noncon,
/// state0 and stamps): updates the 9 DC slots and `state0` on `q`, stamps
/// `a`/`b` (blindly, C pointer-aliasing semantics), counts `noncon`. The
/// charge-storage block (`:403-475`) and the bypass block (`:175-205`)
/// are inert in `.op` and not ported (recorded divergences). Off devices
/// zero `vgs`/`vgd` in Jct/Fix only and the noncon guard skips Fix+off
/// (the diode/BJT pattern; C's guard diverges — see `docs/netlist-subset.md`
/// "R8 — divergences from C").
// Mirrors `load_bjt`/`load_diode`: the device state, phase, tolerances
// and the matrix/rhs are passed individually, as in C.
#[allow(clippy::too_many_arguments)]
pub(super) fn load_jfet(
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
    if phase == Phase::Jct {
        // `jfetload.c:112-119`: Jct, off == 0 → −1; Jct+off (like
        // Fix+off) → 0.
        if q.off {
            vgs = 0.0;
            vgd = 0.0;
        } else {
            vgs = -1.0;
            vgd = -1.0;
        }
    } else if q.off && phase == Phase::Fix {
        // `jfetload.c:116-119`: Fix+off → vgs = vgd = 0 without a limits
        // call, so `icheck` stays 1; the guard below excludes Fix+off.
        vgs = 0.0;
        vgd = 0.0;
    } else {
        // Fix (off == 0) and Float (off or not): rhsOld form
        // (`jfetload.c:148-158`); C has no FLOAT+off special case.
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
    // report only in C (`id = cd`); rgspice reports `m·cdrain` (a
    // recorded divergence).
    let cd = cdrain - cgd;
    q.cdrain = cdrain;

    // Convergence check (`jfetload.c:479-489`): note the `>=`/`>`
    // asymmetry. The guard skips Fix+off only (diode/BJT pattern); C's
    // guard checks `MODEUIC` instead of `JFEToff`, so C counts noncon in
    // Fix+off forever (recorded divergence, `docs/netlist-subset.md`
    // "R8 — divergences from C").
    if (phase != Phase::Fix || !q.off)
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
