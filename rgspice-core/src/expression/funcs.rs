use super::ast::CmpOp;
use super::{ExpressionError, NEG_INF, PT_FUDGE};

/// EXP clamp bound (`ptfuncs.c:269-278`).
const EXPARGMAX: f64 = 227.9559242;

/// PTdivide (`ptfuncs.c:54-66`): fudge the denominator by sign; 0 denominator
/// → HUGE (the caller turns it into an error via the HUGE check).
pub(crate) fn pt_divide(a: f64, b: f64) -> f64 {
    let b = if b >= 0.0 { b + PT_FUDGE } else { b - PT_FUDGE };
    if b == 0.0 {
        return f64::INFINITY; // HUGE sentinel; caught by the caller
    }
    a / b
}

/// PTpower (`ptfuncs.c:68-88`): 0^x → 0; negative base with quasi-integer
/// exponent rounds the exponent; otherwise 0 (LTspice `**` spec).
pub(crate) fn pt_power(a: f64, b: f64) -> f64 {
    if a == 0.0 {
        return 0.0;
    }
    if a > 0.0 {
        return a.powf(b);
    }
    // negative base: quasi-integer exponent check (AlmostEqualUlps, 10 ulps)
    let rounded = b.round();
    if almost_equal_ulps(rounded, b, 10) {
        a.powf(rounded)
    } else {
        0.0
    }
}

/// PTpowerH (`ptfuncs.c:90-121`, non-compat branch): `a ≥ 0` → plain
/// `pow(a,b)` (so `0^0 = 1`, unlike PTpower); `a < 0` → quasi-integer
/// exponent rounds, else 0. The `.hs`/`.lt` compat branch is not
/// implemented (rgspice is non-compat, contract).
pub(crate) fn pt_power_h(a: f64, b: f64) -> f64 {
    if a >= 0.0 {
        return a.powf(b);
    }
    let rounded = b.round();
    if almost_equal_ulps(rounded, b, 10) {
        a.powf(rounded)
    } else {
        0.0
    }
}

/// PTpwr (`ptfuncs.c:124-135`): signed power `sgn(a)·|a|^b`. The C
/// `.ps`-compat fudge for `a == 0 && b < 0` is dropped (contract: no
/// compat mode); `pow(0, b<0)` = ∞ is caught as an out-of-range error.
pub(crate) fn pt_pwr(a: f64, b: f64) -> f64 {
    if a < 0.0 {
        -((-a).powf(b))
    } else {
        a.powf(b)
    }
}

/// AlmostEqualUlps (`ngspice-ngspice/src/maths/misc/equality.c:22`):
/// compare the two's-complement integer representations; `maxUlps` apart.
pub(crate) fn almost_equal_ulps(a: f64, b: f64, max_ulps: i64) -> bool {
    if a == b {
        return true;
    }
    // The C code flips negatives via INT64_MIN − bits so the ordering is
    // numeric; reproduce with the same trick.
    let ia = f64_to_ordered_int(a);
    let ib = f64_to_ordered_int(b);
    (ia - ib).abs() <= max_ulps
}

fn f64_to_ordered_int(x: f64) -> i64 {
    let bits = x.to_bits() as i64;
    if bits < 0 {
        i64::MIN - bits
    } else {
        bits
    }
}

/// PTlog (`ptfuncs.c:283-291`): x < 0 → HUGE; x == 0 → −1e99.
pub(crate) fn pt_log(x: f64) -> f64 {
    if x < 0.0 {
        return f64::INFINITY;
    }
    if x == 0.0 {
        return NEG_INF;
    }
    x.ln()
}

/// PTlog10 (`ptfuncs.c:293-301`): same guards, log10.
pub(crate) fn pt_log10(x: f64) -> f64 {
    if x < 0.0 {
        return f64::INFINITY;
    }
    if x == 0.0 {
        return NEG_INF;
    }
    x.log10()
}

/// PTsqrt (`ptfuncs.c:315-321`): x < 0 → HUGE.
pub(crate) fn pt_sqrt(x: f64) -> f64 {
    if x < 0.0 {
        return f64::INFINITY;
    }
    x.sqrt()
}

/// PTexp (`ptfuncs.c:269-278`): x > 227.9559242 → 1e99 clamp.
pub(crate) fn pt_exp(x: f64) -> f64 {
    if x > EXPARGMAX {
        return 1e99;
    }
    x.exp()
}

/// PTsgn (`ptfuncs.c:360-368`).
pub(crate) fn pt_sgn(x: f64) -> f64 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// PTatan (`ptfuncs.c:381-387`).
pub(crate) fn pt_atan(x: f64) -> f64 {
    x.atan()
}

/// PTabs (`ptfuncs.c:371-377`).
pub(crate) fn pt_abs(x: f64) -> f64 {
    x.abs()
}

/// PTtanh (`ptfuncs.c:336-342`).
pub(crate) fn pt_tanh(x: f64) -> f64 {
    x.tanh()
}

/// PTuramp (`ptfuncs.c:437-443`): ramp = x ≥ 0 ? x : 0.
pub(crate) fn pt_uramp(x: f64) -> f64 {
    if x < 0.0 {
        0.0
    } else {
        x
    }
}

/// USTEP: step 0 → 0.5 (`ptfuncs.c:446-452`, contract).
pub(crate) fn ustep(x: f64) -> f64 {
    if x < 0.0 {
        0.0
    } else if x == 0.0 {
        0.5
    } else {
        1.0
    }
}

/// Compare against zero per the C `eq0/gt0/lt0/ge0/le0/ne0` idiom
/// (`ptfuncs.c:209-252`): exact 0 for eq/ne, strict for the rest.
pub(crate) fn cmp0(op: CmpOp, d: f64) -> f64 {
    let r = match op {
        CmpOp::Eq => d == 0.0,
        CmpOp::Ne => d != 0.0,
        CmpOp::Lt => d < 0.0,
        CmpOp::Gt => d > 0.0,
        CmpOp::Le => d <= 0.0,
        CmpOp::Ge => d >= 0.0,
    };
    if r {
        1.0
    } else {
        0.0
    }
}

/// Out-of-range check at a function/operator call site (contract,
/// `ifeval.c:96-175`): a HUGE (∞) or NaN result is an error. `<value>` is
/// the Rust display of the offending result (docs are normative; C reports
/// the operands, rgspice the result).
pub(crate) fn check_range(v: f64, func: &str) -> Result<f64, ExpressionError> {
    if v == f64::INFINITY || v.is_nan() {
        return Err(ExpressionError {
            msg: format!("{} out of range for '{}'", v, func),
        });
    }
    Ok(v)
}
