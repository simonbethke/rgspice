//! Switch per-iteration state and `.op` load (`swload.c`).

use super::Phase;
use crate::lu;

/// The per-iteration state of one switch instance (`swload.c`).
#[derive(Debug, Clone)]
pub(crate) struct SwitchState {
    /// Switch positive node (full index); `None` when grounded.
    pub(super) pos: Option<usize>,
    /// Switch negative node (full index); `None` when grounded.
    pub(super) neg: Option<usize>,
    /// Control positive node (full index); `None` when grounded.
    pub(super) ctrl_pos: Option<usize>,
    /// Control negative node (full index); `None` when grounded.
    pub(super) ctrl_neg: Option<usize>,
    /// `vThreshold` / `vHysteresis`.
    pub(super) vt: f64,
    pub(super) vh: f64,
    /// `onConduct`: `1/ron`, else 1.0 S (`SW_ON_CONDUCTANCE`).
    pub(super) gon: f64,
    /// `offConduct`: `1/roff`, else the setup-time `CKTgmin` snapshot
    /// (model-level, unchanged by the gmin ladders).
    pub(super) goff: f64,
    /// Instance `on`/`off` flag (C `SWzero_stateGiven`); the parser has
    /// already folded the model `def_state` into `initial_state`.
    pub(super) state_on: bool,
    /// `state0[SWswitchstate]`: REALLY_OFF = 0, REALLY_ON = 1,
    /// HYST_OFF = 2, HYST_ON = 3.
    pub(super) state: f64,
    /// `state0[SWctrlvalue]` (written every load, never read).
    pub(super) ctrl_value: f64,
    /// Conductance of the last load (`SWcond`).
    pub(super) g: f64,
}

/// One switch's `.op` load (`swload.c:31-146`): the state machine (JCT/FIX
/// from the `on`/`off` flag, FLOAT from the hysteresis bands), the
/// `noncon` count (FLOAT state change only) and the plain conductance
/// stamp (no rhs, no gmin, the control nodes are never stamped).
pub(super) fn load_switch(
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
