//! Subcircuit handling (T1b): the structural `.subckt` collection pass
//! (`collect.rs`), the `X`-instance expander (`expand.rs`) and the T1b
//! token/node renaming (`rename.rs`); the shared flattening types and the
//! value-lookup context live here. Normative contract:
//! `docs/netlist-subset.md`, section "T1b — subcircuits".

use std::collections::{HashMap, HashSet};

use crate::netlist::Instance;

use super::{empty_set, ParamContext, Statement};

mod collect;
mod expand;
mod rename;

pub(crate) use collect::collect_subckts;
pub(crate) use expand::Expander;
// Only the unit tests (`parser/tests.rs`, glob import) use these three;
// the library code reaches them through `rename::` directly.
#[cfg(test)]
pub(crate) use rename::{inst_rename, is_inst_token, rename_node};

/// The resolved parameter context of one flattened statement (T1b): the
/// global `.param` table with the instance's formal values on top.
pub(crate) struct FormalContext {
    /// The subcircuit the context was created for.
    pub(super) subckt: String,
    /// The instance refdes, as written on the `X` line.
    pub(super) refdes: String,
    /// The 1-based line of the `X` instance (reported for a valueless
    /// formal used in the body).
    pub(super) x_line: u32,
    /// The global table plus the resolved formal values.
    pub(super) params: HashMap<String, f64>,
    /// Formal names with no instance value, no default, and no global
    /// `.param` definition (an error when used in the body).
    pub(super) unvalued: HashSet<String>,
}

/// One statement of the flattened deck (T1b) with the formal context of
/// its `X` instance (None = top level).
#[derive(Clone)]
pub(crate) struct FlatStatement {
    pub(crate) stmt: Statement,
    pub(crate) ctx: Option<usize>,
}

/// The flattened deck (T1b): the top-level statements in order with every
/// `X` instance replaced by a renamed copy of its subcircuit body.
pub(crate) struct FlatDeck {
    pub(crate) stmts: Vec<FlatStatement>,
    pub(crate) ctxs: Vec<FormalContext>,
    /// The expanded `X` instances in expansion order (R17 pin currents).
    pub(crate) instances: Vec<Instance>,
}

/// The formal parameters of a subcircuit: `(name, default)` pairs, where
/// a default is `(raw value token, declaration line)` and `None` means
/// the formal has no default.
pub(super) type Formals = Vec<(String, Option<(String, u32)>)>;

/// A `.subckt` definition collected in the structural pass (T1b).
pub(crate) struct SubcktDefinition {
    /// The subcircuit name (case-sensitive, letter-start).
    pub(super) name: String,
    /// The formal port names, in order.
    pub(super) ports: Vec<String>,
    /// The formal parameters `(name, default)`, in order of first
    /// appearance: the `.subckt`-line formals first, then the body
    /// `.param` pairs; last definition wins per name. A default is the
    /// raw value token and its declaration line.
    pub(super) formals: Formals,
    /// The names of the `.model` lines in the body (the model-reference
    /// rename applies to body models only).
    pub(super) models: Vec<String>,
    /// The body statements (device lines, `.model` lines, other dot
    /// lines); the body `.param` lines and the nested `.subckt` blocks
    /// are excluded (the latter are their own definitions).
    pub(super) body: Vec<Statement>,
}

/// The value-lookup context of a flattened statement (T1b): the instance
/// context when present, the global `.param` table otherwise.
pub(crate) fn param_ctx_for<'a>(
    ctx: Option<usize>,
    ctxs: &'a [FormalContext],
    params: &'a HashMap<String, f64>,
) -> ParamContext<'a> {
    match ctx {
        Some(i) => {
            let c = &ctxs[i];
            ParamContext {
                params: &c.params,
                unvalued: &c.unvalued,
                error: Some((c.subckt.as_str(), c.refdes.as_str(), c.x_line)),
            }
        }
        None => ParamContext {
            params,
            unvalued: empty_set(),
            error: None,
        },
    }
}
