//! Shared junction limiters (`devsup.c`), used by the diode, BJT and
//! JFET loads.

/// `DEVpnjlim` (`devsup.c:49-84`): limit the per-iteration change of a PN
/// junction voltage; `check` is set to 1 iff the returned value differs
/// from the input (limiting fired).
pub(super) fn dev_pnjlim(vnew: f64, vold: f64, vt: f64, vcrit: f64, check: &mut i32) -> f64 {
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
pub(super) fn dev_fetlim(vnew: f64, vold: f64, vto: f64) -> f64 {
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
