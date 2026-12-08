use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

use super::Collector;

/// Splice every `.include` / `.inc` / `.lib` line into the deck text
/// (R4, docs "Includes"). Text-level pre-pass ahead of `logical_lines`, so
/// an include error precedes any parse/device/model/subcircuit error. The
/// include line stays in the combined deck as a one-line placeholder (a
/// comment line, so it does not interrupt a `+` continuation chain) and the
/// file content is inserted immediately after it; all error line numbers
/// refer to the combined (post-splice) deck.
pub(crate) fn splice_includes(input: &str, collector: &mut Collector) -> Result<String> {
    let mut out: Vec<String> = Vec::new();
    splice_into(input, None, &mut Vec::new(), &mut out, collector)?;
    Ok(out.join("\n"))
}

/// Recursive half of `splice_includes`: `base` is the resolved directory of
/// the including file (None at the top level), `stack` the resolved paths of
/// the active includes (cycle detection), `out` the combined deck lines so
/// far, `collector` the active error collector. Non-include lines pass through
/// verbatim. Fail-fast: the first problem aborts the whole splice. Collect:
/// every problem is recorded and the offending line becomes a `*` comment
/// placeholder so later line numbers stay deck-based.
fn splice_into(
    text: &str,
    base: Option<&Path>,
    stack: &mut Vec<String>,
    out: &mut Vec<String>,
    collector: &mut Collector,
) -> Result<()> {
    for raw in text.lines() {
        let t = raw.trim();
        let first = t
            .split_ascii_whitespace()
            .next()
            .map(str::to_ascii_lowercase);
        if !matches!(
            first.as_deref(),
            Some(".include") | Some(".inc") | Some(".lib")
        ) {
            out.push(raw.to_string());
            continue;
        }

        // The physical line of this include line in the combined deck.
        let line = (out.len() + 1) as u32;

        // Filename: a double-quoted string (no escape processing — an
        // unterminated quote yields no filename, like C's get_quoted_token
        // returning NULL, `inpcom.c:7773`) or one non-whitespace token;
        // tokens after it are ignored (docs "Includes — Grammar").
        let rest = t
            .split_once(char::is_whitespace)
            .map_or("", |(_, r)| r)
            .trim_start();
        let name = if let Some(q) = rest.strip_prefix('"') {
            q.find('"').map(|i| q[..i].to_string())
        } else {
            rest.split_ascii_whitespace().next().map(str::to_string)
        };
        let Some(name) = name else {
            // Missing filename: fail-fast aborts; collect records and keeps
            // a bare `*` placeholder so the line numbers stay deck-based.
            match collector.handle(Error::at("include filename missing", line)) {
                Some(e) => return Err(e),
                None => {
                    out.push("*".to_string());
                    continue;
                }
            }
        };

        // Resolution (docs "Path resolution"): absolute as-is; otherwise the
        // including file's directory first, then the cwd. A directory or an
        // unreadable/invalid-UTF-8 file counts as not found.
        let mut resolved: Option<PathBuf> = None;
        let p = Path::new(&name);
        if p.is_absolute() {
            if p.is_file() {
                resolved = Some(p.to_path_buf());
            }
        } else {
            if let Some(base) = base {
                let cand = base.join(p);
                if cand.is_file() {
                    resolved = Some(cand);
                }
            }
            if resolved.is_none() {
                let cand = PathBuf::from(&name);
                if cand.is_file() {
                    resolved = Some(cand);
                }
            }
        }
        let Some(resolved) = resolved else {
            // Not found: fail-fast aborts; collect records and keeps a
            // placeholder line, then continues with the rest of the deck.
            match collector.handle(Error::at(format!("include file not found '{name}'"), line)) {
                Some(e) => return Err(e),
                None => {
                    out.push(format!("* included: {name}"));
                    continue;
                }
            }
        };

        // Cycle: the resolved path is already on the active include stack
        // (rgspice detects the cycle; C recurses, docs "Includes —
        // divergences"). Compared on the joined resolved-path strings.
        let key = resolved.to_string_lossy().to_string();
        if stack.contains(&key) {
            // Circular: fail-fast aborts; collect records and keeps a
            // placeholder (no recursion into the cycle), then continues.
            match collector.handle(Error::at(format!("circular include: '{key}'"), line)) {
                Some(e) => return Err(e),
                None => {
                    out.push(format!("* included: {name}"));
                    continue;
                }
            }
        }

        // Keep model: the include line stays as a one-line placeholder and
        // the content follows immediately after it.
        out.push(format!("* included: {name}"));
        let content = match std::fs::read_to_string(&resolved) {
            Ok(c) => c,
            Err(_) => {
                // Read failure (is_file said yes, reading failed — e.g. an
                // invalid-UTF-8 file): fail-fast aborts; collect records the
                // same not-found error and continues (the placeholder above
                // is already in the combined deck).
                match collector.handle(Error::at(format!("include file not found '{name}'"), line))
                {
                    Some(e) => return Err(e),
                    None => continue,
                }
            }
        };
        stack.push(key);
        splice_into(&content, resolved.parent(), stack, out, collector)?;
        stack.pop();
    }
    Ok(())
}
