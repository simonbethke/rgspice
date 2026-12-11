//! `rgspice-core` — netlist parsing, MNA assembly, dense LU solve, and the
//! `.op` analysis driver (the linear direct path plus the
//! nonlinear Newton/gmin-ladder solver for D/Q/J/S devices).
//!
//! The normative contract is `docs/netlist-subset.md`.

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
pub use crate::op::{
    simulate, simulate_collect, simulate_with_progress, SimulationResult, TranProgress, Waveform,
};
