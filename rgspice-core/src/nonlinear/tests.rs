use super::bjt::BjtState;
use super::diode::DiodeState;
use super::limits::dev_pnjlim;
use super::switch::{load_switch, SwitchState};
use super::{Phase, CONST_E, KOVERQ, SQRT_2};
use crate::lu;
use crate::netlist::{Bjt, BjtModel, NodeRef};
use crate::options::Options;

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
