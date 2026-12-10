//! The linear device lines: `R`/`C`/`L`/`V`/`I` elements (including
//! the `Rser` inductor parameter) and the `K` mutual
//! inductance lines.

use crate::error::{Error, Result};
use crate::netlist::{Circuit, Device, Element, ElementKind, Mutual, NodeRef};
use crate::parser::sources::{extract_source_func, spec_source};
use crate::parser::{is_multiplier, node, rejoin, ParamContext, Statement};

/// Handle one `K` mutual inductance line: the LTspice
/// variable-length form `K<name> <ind1> <ind2> [<ind3> …] <k>` — the last
/// token is the coupling coefficient at a value position (param substitution
/// applies), all tokens before it are coupled inductor **names** (2 or
/// more). The reference check is the `resolve_mutual` post-pass (forward
/// references are valid, like the `H`/`F` control refs). The −1..1 range is
/// a user decision diverging from C's warn-only check; the `k` parse runs
/// before the inductor-count check, so `K1 L1 L2` reports
/// `invalid value 'L2'`.
pub(super) fn device_mutual(
    circuit: &mut Circuit,
    name: &str,
    param_ctx: &ParamContext,
    stmt: &Statement,
) -> Result<()> {
    let invalid_line = || {
        Error::at(
            format!("not a valid device line: '{}'", rejoin(name, &stmt.rest)),
            stmt.line,
        )
    };
    if stmt.rest.len() < 2 {
        return Err(invalid_line());
    }
    let n = stmt.rest.len() - 1;
    let k = param_ctx.value(&stmt.rest[n], stmt.line)?;
    if !(-1.0..=1.0).contains(&k) {
        return Err(Error::at(
            format!(
                "{name}: coupling coefficient '{}' out of range (-1..1)",
                stmt.rest[n]
            ),
            stmt.line,
        ));
    }
    if n < 2 {
        // Fewer than two inductor names before a valid `k` (e.g. `K1 L1 0.99`).
        return Err(invalid_line());
    }
    // Duplicate check (decision 2026-12-06), after the range check so
    // `K1 L1 L1 1.5` still reports the range error first.
    for (i, ind) in stmt.rest[..n].iter().enumerate() {
        if stmt.rest[..i].contains(ind) {
            return Err(Error::at(
                format!("{name}: duplicate inductor reference '{ind}'"),
                stmt.line,
            ));
        }
    }
    circuit.devices.push(Device::Mutual(Mutual {
        name: name.to_string(),
        inds: stmt.rest[..n].to_vec(),
        k,
    }));
    Ok(())
}

/// Handle one linear device line.
pub(super) fn device_lin(
    circuit: &mut Circuit,
    kind: ElementKind,
    name: &str,
    param_ctx: &ParamContext,
    stmt: &Statement,
) -> Result<()> {
    if stmt.rest.iter().any(|t| is_multiplier(t)) {
        return Err(Error::at(
            "multiplier 'm=' is not yet implemented",
            stmt.line,
        ));
    }
    if stmt.rest.len() < 2 {
        return Err(Error::at(
            format!("not a valid device line: '{}'", rejoin(name, &stmt.rest)),
            stmt.line,
        ));
    }
    let node_a = node(&stmt.rest[0], stmt.line)?;
    let node_b = node(&stmt.rest[1], stmt.line)?;

    match kind {
        ElementKind::R | ElementKind::C => {
            if let Some(param) = stmt.rest.iter().find(|t| t.contains('=')) {
                return Err(Error::at(
                    format!("unsupported parameter '{param}' (not yet implemented)"),
                    stmt.line,
                ));
            }
            if stmt.rest.len() != 3 {
                return Err(Error::at(
                    format!("not a valid device line: '{}'", rejoin(name, &stmt.rest)),
                    stmt.line,
                ));
            }
            let v = param_ctx.value(&stmt.rest[2], stmt.line)?;
            if v.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) || !v.is_finite() {
                return Err(Error::at(
                    format!("{name}: {} value must be > 0", kind.noun()),
                    stmt.line,
                ));
            }
            circuit.devices.push(Device::Lin(Element {
                name: name.to_string(),
                kind,
                node_a,
                node_b,
                value: v,
                ac: None,
                rser: None,
                func: None,
            }));
            Ok(())
        }
        ElementKind::L => device_inductor(circuit, name, param_ctx, stmt, node_a, node_b),
        ElementKind::V | ElementKind::I => {
            let p = &stmt.rest[2..];
            if p.is_empty() {
                return Err(Error::at(
                    format!("not a valid device line: '{}'", rejoin(name, &stmt.rest)),
                    stmt.line,
                ));
            }
            let spec = spec_source(p, param_ctx, stmt.line)?;
            let func = extract_source_func(p, param_ctx, stmt.line)?;
            // PWL non-increasing time points (C `vsrcpar.c:116-122` for V,
            // `isrcpar.c:116-122` for I; the noun matches the device kind).
            if let Some(f) = &func {
                if f.pwl_nonincreasing() {
                    circuit.warnings.push(format!(
                        "{} source '{name}' has non-increasing PWL time points",
                        kind.noun()
                    ));
                }
            }
            circuit.devices.push(Device::Lin(Element {
                name: name.to_string(),
                kind,
                node_a,
                node_b,
                value: spec.value,
                ac: spec.ac,
                rser: None,
                func,
            }));
            Ok(())
        }
    }
}

/// Handle an inductor line `L a b <L> [Rser=<R>]`. `Rser` is the
/// optional 4th trailing token (key case-insensitive, exactly one `=`-token);
/// its value is at a value position (`.param` substitution applies) and must
/// be finite and >= 0. `Rser=0` is a no-op. Any other `=`-parameter keeps the
/// `unsupported parameter` error; two `=`-tokens or an `=`-token anywhere
/// other than the 4th slot is a malformed device line.
fn device_inductor(
    circuit: &mut Circuit,
    name: &str,
    param_ctx: &ParamContext,
    stmt: &Statement,
    node_a: NodeRef,
    node_b: NodeRef,
) -> Result<()> {
    let malformed = || {
        Error::at(
            format!("not a valid device line: '{}'", rejoin(name, &stmt.rest)),
            stmt.line,
        )
    };
    let eq_positions: Vec<usize> = stmt
        .rest
        .iter()
        .enumerate()
        .filter(|(_, t)| t.contains('='))
        .map(|(i, _)| i)
        .collect();
    let mut rser = None;
    if eq_positions.is_empty() {
        if stmt.rest.len() != 3 {
            return Err(malformed());
        }
    } else {
        if eq_positions.len() != 1 || eq_positions[0] != 3 || stmt.rest.len() != 4 {
            return Err(malformed());
        }
        let token = &stmt.rest[3];
        let Some((key, val)) = token.split_once('=') else {
            return Err(malformed());
        };
        if !key.eq_ignore_ascii_case("rser") {
            return Err(Error::at(
                format!("unsupported parameter '{token}' (not yet implemented)"),
                stmt.line,
            ));
        }
        let r = param_ctx.value(val, stmt.line)?;
        if !r.is_finite() || r < 0.0 {
            return Err(Error::at(
                format!("{name}: Rser value must be >= 0"),
                stmt.line,
            ));
        }
        rser = Some(r);
    }
    let v = param_ctx.value(&stmt.rest[2], stmt.line)?;
    if v.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) || !v.is_finite() {
        return Err(Error::at(
            format!("{name}: {} value must be > 0", ElementKind::L.noun()),
            stmt.line,
        ));
    }
    circuit.devices.push(Device::Lin(Element {
        name: name.to_string(),
        kind: ElementKind::L,
        node_a,
        node_b,
        value: v,
        ac: None,
        rser,
        func: None,
    }));
    Ok(())
}
