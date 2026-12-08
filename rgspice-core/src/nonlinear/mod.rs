//! Stage S2 nonlinear `.op` solver: the faithful C `CKTop` chain
//! (`cktop.c`), `NIiter` protocol (`niiter.c`), convergence test
//! (`niconv.c`), the gmin/source ladders and the diode (level 1), BJT,
//! JFET and switch loads (`dioload.c`, `diotemp.c`, `bjtload.c`,
//! `bjttemp.c`, `jfetload.c`, `jfettemp.c`, `swload.c`) plus the shared
//! junction limiters (`devsup.c`). Normative contract:
//! `docs/netlist-subset.md`, sections "S2 — solver", "Diode", "BJT",
//! "Switch" and "Ladders".

mod bjt;
mod circuit;
mod diode;
mod jfet;
mod limits;
mod solver;
mod switch;
#[cfg(test)]
mod tests;

pub(crate) use solver::solve;

use crate::expression;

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

/// One R3 behavioral `VALUE={expr}` E/G source (docs "R3"): the parsed
/// expression (parameters folded at parse time) and its MNA coordinates.
pub(super) struct ExpressionState {
    /// Output positive node (external index); `None` when grounded.
    pub(super) pos: Option<usize>,
    /// Output negative node (external index); `None` when grounded.
    pub(super) neg: Option<usize>,
    /// `true` for an `E` line (branch row present), `false` for `G`.
    pub(super) is_v: bool,
    /// Branch row of an `E` source (full index); `None` for `G` lines.
    pub(super) branch: Option<usize>,
    /// The parsed expression.
    pub(super) expression: expression::Node,
    /// Netlist line (error reporting).
    pub(super) line: u32,
    /// R18: precomputed Jacobian ASTs — `(external node index, ∂expr/∂v(n))`
    /// for every node the expression references and that exists in the
    /// circuit. `differentiate` is structural (iteration-independent), so
    /// the ASTs are built once here instead of per Newton iteration.
    /// Nodes outside this list contribute a ±0.0 Jacobian entry, whose
    /// stamps and `jsum` terms are bit-identical no-ops (matrix entries
    /// start at +0.0 and only ever receive `+=`, so they are never −0.0).
    pub(super) jacs: Vec<(usize, expression::Node)>,
    /// R17: the constant part `f(rhs_old) − Σ J_k·rhs_old[k]` of the last
    /// load's linearization; the stamped `G` output current at the final
    /// solution is `i0 + Σ J_k(rhs_old)·x[k]` (docs "R17 — Terminal
    /// currents per device").
    pub(super) i0: f64,
}

/// Evaluate a parsed expression against a solution vector (R3): the
/// parameter map is empty (the parser folds parameters to constants at
/// parse time); node voltages come from `sol` by name (`0`/`gnd` → 0.0,
/// an unknown name is an error).
pub(super) fn eval_expression(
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
