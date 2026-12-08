//! `rgspice-core` — netlist parsing, MNA assembly, dense LU solve, and the
//! `.op` analysis driver (stages S1–S2: the linear direct path plus the
//! nonlinear Newton/gmin-ladder solver for D/Q/J/S devices).
//!
//! The normative contract is `docs/netlist-subset.md`; the plan,
//! divergences and stage status are in `docs/porting-plan.md`.

mod error;
mod expression;
mod lu;
mod mna;
mod netlist;
mod nonlinear;
mod op;
mod options;
mod parser;
mod value;

#[cfg(test)]
mod bench;
#[cfg(test)]
mod tests;

pub use crate::error::{Error, Result};
pub use crate::op::{simulate, simulate_collect, SimulationResult, Waveform};
