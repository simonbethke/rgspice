//! `VALUE={expr}` expression language for behavioral E/G sources.
//!
//! The grammar, operator precedence, and function semantics follow the C
//! reference B-source/numparam dialect:
//!
//! - Precedence per `ngspice-ngspice/src/spicelib/parser/
//!   inpptree-parser.y:57-68`: ternary (right-assoc, loosest), `== !=`,
//!   comparisons `< > <= >=`, `+ -`, `* /`, unary `+ -`, `^` (tightest,
//!   left-assoc). `**` lexes as `^`.
//! - Function semantics per `ptfuncs.c` (PTdivide fudge, PTpower, PTpwr,
//!   PTlog, PTsqrt, PTexp clamps, PTsgn, PTatan, PTabs, PTlog10 = LN alias).
//! - Analytic derivatives per `inpptree.c:PTdifferentiate` (`:259-760`).
//! - The comparison operators desugar to the C `eq0/gt0/lt0/ge0/le0/ne0`
//!   idiom on `(a − b)` with derivative 0 (contract, `netlist-subset.md`).
//!
//! Node references are plain names (`V(n)`, `V(n1,n2)`); binding against
//! the global node set happens at evaluation through the caller. Parameter
//! names resolve through a supplied map. Deliberate divergences (PWRS on
//! negative input, `IF` native) are documented in the contract section.

mod ast;
mod differentiate;
mod eval;
mod funcs;
mod parser;
#[cfg(test)]
mod tests;
mod tokenize;

pub use ast::Node;
pub use differentiate::{collect_node_refs, differentiate, DiffVar};
pub(crate) use eval::builtin_param;
pub use eval::{eval, Env};
pub(crate) use funcs::almost_equal_ulps;
pub use parser::parse;

/// PTfudge_factor (`ptfuncs.c:17`), used by PTdivide and PTpwr.
pub const PT_FUDGE: f64 = 1e-32;
/// PTlog(0) / PTlog10(0) return value (`ptfuncs.c:284-301`).
pub const NEG_INF: f64 = -1e99;

/// An error in the expression: message text per the contract.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpressionError {
    pub msg: String,
}

impl std::fmt::Display for ExpressionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg)
    }
}

impl std::error::Error for ExpressionError {}

pub(crate) fn error<T>(msg: String) -> Result<T, ExpressionError> {
    Err(ExpressionError { msg })
}
