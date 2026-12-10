//! Dense LU factorization.
//!
//! - `solve` (the linear path): full (max-in-column) pivoting; a pivot
//!   smaller than `pivtol` (the "Minimum acceptable pivot",
//!   `cktsopt.c:279`) is rejected.
//! - `factor`/`refactor`/`solve_factorized` (the nonlinear solver path):
//!   the exact-zero KLU zero-pivot rule (`klu_kernel.c:499`) — a step is
//!   singular iff its pivot is **exactly** 0.0. See
//!   `docs/netlist-subset.md`.

use crate::error::{Error, Result};

/// Message used whenever the assembled system is singular. `line` on the
/// returned `Error` is `None` (solve-time, not line-local).
pub const SINGULAR_MSG: &str = "singular matrix in .op — a node has no DC path to the reference, or ideal voltage sources form a loop without resistance";

/// Row-major dense `n × n` matrix (flat storage replaces
/// `Vec<Vec<f64>>` — one allocation, no per-row indirection in the LU
/// inner loops).
#[derive(Debug, Clone, PartialEq)]
pub struct Dense {
    v: Vec<f64>,
    n: usize,
}

impl Dense {
    /// The all-zero `n × n` matrix.
    pub fn zeros(n: usize) -> Self {
        Self {
            v: vec![0.0; n * n],
            n,
        }
    }

    /// Build from row slices (square, equal lengths); panics on a
    /// ragged or non-square input (test/assembly-internal use only).
    #[cfg(test)]
    pub fn from_rows(rows: &[Vec<f64>]) -> Self {
        let n = rows.len();
        let mut v = Vec::with_capacity(n * n);
        for row in rows {
            v.extend_from_slice(row);
        }
        Self { v, n }
    }

    /// The matrix dimension `n`.
    #[inline]
    pub fn n(&self) -> usize {
        self.n
    }

    /// The entry `(r, c)`.
    #[inline]
    pub fn get(&self, r: usize, c: usize) -> f64 {
        self.v[r * self.n + c]
    }

    /// `self[r][c] += val`.
    #[inline]
    pub fn add(&mut self, r: usize, c: usize, val: f64) {
        self.v[r * self.n + c] += val;
    }

    /// Add `val` to the diagonal entry `(i, i)`.
    #[inline]
    pub fn add_diag(&mut self, i: usize, val: f64) {
        self.v[i * self.n + i] += val;
    }

    /// Set the entry `(r, c)` to `val` (overwrites). The `.ic` pinning
    /// (`cktload.c` `ZeroNoncurRow`) zeroes the non-current entries of a
    /// pinned node's row this way.
    #[inline]
    pub fn set(&mut self, r: usize, c: usize, val: f64) {
        self.v[r * self.n + c] = val;
    }

    /// Swap rows `i` and `j`.
    #[inline]
    pub fn swap_rows(&mut self, i: usize, j: usize) {
        for c in 0..self.n {
            self.v.swap(i * self.n + c, j * self.n + c);
        }
    }

    /// Row `r` as a slice.
    #[inline]
    pub(crate) fn row(&self, r: usize) -> &[f64] {
        &self.v[r * self.n..(r + 1) * self.n]
    }
}

/// Solve `A x = b`. `A` may be consumed; `b` is overwritten with the
/// solution only on `Ok`. Each pivot must be at least `pivtol`; with
/// `pivtol = 0` that test is skipped and a zero pivot is caught in
/// back-substitution by the solution-finiteness check.
pub fn solve(mut a: Dense, mut b: Vec<f64>, pivtol: f64) -> Result<Vec<f64>> {
    let n = a.n;
    if n == 0 {
        return Ok(Vec::new());
    }

    for k in 0..n {
        // Full pivoting on column k: largest |A[i][k]| for i >= k.
        let mut pi = k;
        let mut pv = a.get(k, k).abs();
        for i in (k + 1)..n {
            let v = a.get(i, k).abs();
            if v > pv {
                pv = v;
                pi = i;
            }
        }
        if pv < pivtol || !pv.is_finite() {
            return Err(Error::new(SINGULAR_MSG));
        }
        if pi != k {
            a.swap_rows(k, pi);
            b.swap(k, pi);
        }

        let diag = a.get(k, k);
        // The pivot row's tail (columns k+1..n) is read-only while the
        // rows below are updated; the split keeps both borrows disjoint.
        let (_, post) = a.v.split_at_mut(k * a.n);
        let (top_row, rest) = post.split_at_mut(a.n);
        let top = &top_row[(k + 1)..];
        for (i, row) in rest.chunks_mut(a.n).enumerate() {
            let i = k + 1 + i;
            let f = row[k] / diag;
            row[k] = f;
            for (aikj, akj) in row[(k + 1)..].iter_mut().zip(top) {
                *aikj -= f * akj;
            }
            b[i] -= f * b[k];
        }
    }

    // Back substitution.
    let mut x = vec![0.0f64; n];
    for i in (0..n).rev() {
        let row = a.row(i);
        let mut s = b[i];
        for j in (i + 1)..n {
            s -= row[j] * x[j];
        }
        let d = row[i];
        let xi = s / d;
        if !xi.is_finite() {
            // Zero pivot with the pivot test disabled (user-set pivtol = 0).
            return Err(Error::new(SINGULAR_MSG));
        }
        x[i] = xi;
    }
    // Only row permutations were applied, so the unknowns keep their
    // identity: `x` is already in the original order — no unscrambling.
    Ok(x)
}

/// The row order of a full factorization: `order[k]` is the input row that
/// occupies position `k` after pivoting (the source mapping). Refactor
/// permutes a new matrix into this same order before eliminating.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Factor {
    /// The row order (see the struct docs).
    pub order: Vec<usize>,
}

/// One elimination step of column `k` (rows `k+1..n`), shared by `solve`,
/// `factor` and `refactor`. Stores the multipliers in the subdiagonal; the
/// upper triangle (with the diagonal) is the `U` factor consumed by
/// `solve_factorized`.
fn eliminate_step(a: &mut Dense, b: &mut [f64], k: usize) {
    let n = a.n;
    let diag = a.get(k, k);
    // Split the flat storage: row `k` (read-only) vs. rows `k+1..n`
    // (updated in place) — disjoint, so no row copy is needed.
    let (_, post) = a.v.split_at_mut(k * n);
    let (top_row, rest) = post.split_at_mut(n);
    let top = &top_row[(k + 1)..];
    for (i, row) in rest.chunks_mut(n).enumerate() {
        let i = k + 1 + i;
        let f = row[k] / diag;
        row[k] = f;
        for (aikj, akj) in row[(k + 1)..].iter_mut().zip(top) {
            *aikj -= f * akj;
        }
        b[i] -= f * b[k];
    }
}

/// Full factorization of `A x = b` with max-in-column pivoting (in place:
/// `a` becomes L/U, `b` the transformed right-hand side). Singular iff the
/// pivot (column max, absolute) is **exactly** 0.0 — the KLU zero-pivot
/// rule (an all-NaN column also yields pivot 0.0 and is singular). Returns
/// the row order for later `refactor`s.
pub fn factor(a: &mut Dense, b: &mut [f64]) -> Result<Factor> {
    let n = a.n;
    let mut order: Vec<usize> = (0..n).collect();
    for k in 0..n {
        let mut pi = k;
        let mut pv = 0.0f64;
        for i in k..n {
            let v = a.get(i, k).abs();
            if v > pv {
                pv = v;
                pi = i;
            }
        }
        if pv == 0.0 {
            return Err(Error::new(SINGULAR_MSG));
        }
        if pi != k {
            a.swap_rows(k, pi);
            b.swap(k, pi);
            order.swap(k, pi);
        }
        eliminate_step(a, b, k);
    }
    Ok(Factor { order })
}

/// Refactorization of a new `A x = b` (same sparsity pattern, changed
/// values) using the row order of an earlier `factor` (in place). The
/// matrix is permuted into the stored order, then eliminated without
/// pivoting; singular iff a pivot is **exactly** 0.0 before its step.
pub fn refactor(a: &mut Dense, b: &mut [f64], f: &Factor) -> Result<()> {
    let n = a.n;
    // Invert the stored order: `inv[src] = k` for `order[k] = src`, so the
    // in-place cycle loop realizes `result[k] = input[order[k]]`.
    let mut inv = vec![0usize; n];
    for (k, &src) in f.order.iter().enumerate() {
        inv[src] = k;
    }
    for k in 0..n {
        while inv[k] != k {
            let j = inv[k];
            a.swap_rows(k, j);
            b.swap(k, j);
            inv.swap(k, j);
        }
    }
    for k in 0..n {
        if a.get(k, k) == 0.0 {
            return Err(Error::new(SINGULAR_MSG));
        }
        eliminate_step(a, b, k);
    }
    Ok(())
}

/// Back substitution on an in-place L/U factor: `a` (upper triangle plus
/// diagonal) and the transformed `b`. A non-finite entry in the solution
/// marks a numerically broken factorization and is reported as singular.
pub fn solve_factorized(a: &Dense, b: &[f64]) -> Result<Vec<f64>> {
    let n = a.n;
    let mut x = vec![0.0f64; n];
    for i in (0..n).rev() {
        let row = a.row(i);
        let mut s = b[i];
        for j in (i + 1)..n {
            s -= row[j] * x[j];
        }
        let xi = s / row[i];
        if !xi.is_finite() {
            return Err(Error::new(SINGULAR_MSG));
        }
        x[i] = xi;
    }
    Ok(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solves_small_system() {
        let a = Dense::from_rows(&[vec![0.0, 1.0], vec![1.0, 0.0]]);
        let b = vec![5.0, 2.0];
        let x = solve(a, b, 1e-13).unwrap();
        assert_eq!(x, vec![2.0, 5.0]);
    }

    #[test]
    fn detects_singular() {
        let a = Dense::from_rows(&[vec![1.0, 1.0], vec![1.0, 1.0]]);
        let b = vec![1.0, 1.0];
        let e = solve(a, b, 1e-13).unwrap_err();
        assert_eq!(e.message, SINGULAR_MSG);
        assert_eq!(e.line, None);
    }

    #[test]
    fn zero_pivot_caught_when_thresholds_zeroed() {
        // Dependent rows produce a zero pivot; with pivtol = 0 the
        // pivot test passes, and the finiteness check must catch the break.
        let a = Dense::from_rows(&[vec![1.0, 1.0], vec![1.0, 1.0]]);
        let b = vec![1.0, 1.0];
        let e = solve(a, b, 0.0).unwrap_err();
        assert_eq!(e.message, SINGULAR_MSG);
    }

    /// Solve `A x = b` by the one-shot linear path (reference for the
    /// tests below).
    fn ref_solve(a: Vec<Vec<f64>>, b: Vec<f64>) -> Vec<f64> {
        solve(Dense::from_rows(&a), b, 0.0).unwrap()
    }

    #[test]
    fn factor_then_solve_factorized_matches_direct() {
        let a0 = vec![
            vec![4.0, 1.0, 2.0],
            vec![3.0, 3.0, 3.0],
            vec![1.0, 2.0, 4.0],
        ];
        let b0 = vec![1.0, 2.0, 3.0];
        let expected = ref_solve(a0.clone(), b0.clone());

        let mut a = Dense::from_rows(&a0);
        let mut b = b0.clone();
        let f = factor(&mut a, &mut b).unwrap();
        let x = solve_factorized(&a, &b).unwrap();
        for (k, e) in x.iter().zip(&expected) {
            assert!((k - e).abs() <= 1e-12 * (1.0 + e.abs()));
        }
        // The pivot swapped rows (first column max is 4.0 at row 0, but the
        // scan must have recorded a permutation, here the identity is not
        // guaranteed — just check it is a valid permutation).
        let mut p = f.order.clone();
        p.sort_unstable();
        assert_eq!(p, vec![0, 1, 2]);
    }

    #[test]
    fn factor_singular_on_exact_zero_column() {
        // Second column is all zero → pivot 0.0 → singular (exact-zero rule).
        let mut a = Dense::from_rows(&[vec![1.0, 0.0], vec![2.0, 0.0]]);
        let mut b = vec![1.0, 2.0];
        let e = factor(&mut a, &mut b).unwrap_err();
        assert_eq!(e.message, SINGULAR_MSG);
    }

    #[test]
    fn factor_singular_on_all_nan_column() {
        // An all-NaN column leaves the pivot max at 0.0 → singular.
        let nan = f64::NAN;
        let mut a = Dense::from_rows(&[vec![1.0, nan], vec![0.0, nan]]);
        let mut b = vec![1.0, 0.0];
        let e = factor(&mut a, &mut b).unwrap_err();
        assert_eq!(e.message, SINGULAR_MSG);
    }

    #[test]
    fn refactor_matches_direct_on_changed_values() {
        // Factor one value set, then refactor a different value set with the
        // same pattern; the solution must match the direct solve.
        let a0 = vec![
            vec![4.0, 1.0, 0.0],
            vec![1.0, 5.0, 1.0],
            vec![0.0, 1.0, 6.0],
        ];
        let b0 = vec![1.0, 2.0, 3.0];
        let mut a = Dense::from_rows(&a0);
        let mut b = b0.clone();
        let f = factor(&mut a, &mut b).unwrap();

        // A different matrix, same sparsity pattern.
        let a1 = vec![
            vec![9.0, 2.0, 0.0],
            vec![2.0, 7.0, 3.0],
            vec![0.0, 1.0, 8.0],
        ];
        let b1 = vec![4.0, 5.0, 6.0];
        let expected = ref_solve(a1.clone(), b1.clone());

        let mut a = Dense::from_rows(&a1);
        let mut b = b1.clone();
        refactor(&mut a, &mut b, &f).unwrap();
        let x = solve_factorized(&a, &b).unwrap();
        for (k, e) in x.iter().zip(&expected) {
            assert!((k - e).abs() <= 1e-12 * (1.0 + e.abs().abs()));
        }
    }

    #[test]
    fn refactor_singular_on_exact_zero_pivot() {
        // The stored order is the identity; a zero on the diagonal at step 0
        // is singular even though the column max is not zero elsewhere.
        let mut a = Dense::from_rows(&[
            vec![4.0, 1.0, 0.0],
            vec![1.0, 5.0, 1.0],
            vec![0.0, 1.0, 6.0],
        ]);
        let mut b = vec![1.0, 2.0, 3.0];
        let f = factor(&mut a, &mut b).unwrap();

        // Force a zero pivot: make row 0's diagonal 0 in the new matrix while
        // keeping the pattern. With the stored order the step-0 pivot is the
        // (permuted) (0,0) entry; set it to 0.
        let mut a2 = Dense::from_rows(&[
            vec![0.0, 2.0, 0.0],
            vec![2.0, 7.0, 3.0],
            vec![0.0, 1.0, 8.0],
        ]);
        let mut b2 = vec![4.0, 5.0, 6.0];
        // Permute a2 by f.order first is done inside refactor; we instead just
        // craft a matrix whose permuted (0,0) is 0.0.
        let e = refactor(&mut a2, &mut b2, &f);
        assert!(e.is_err());
        // And the non-singular variant solves correctly.
        let a3 = vec![
            vec![9.0, 2.0, 0.0],
            vec![2.0, 7.0, 3.0],
            vec![0.0, 1.0, 8.0],
        ];
        let b3 = vec![4.0, 5.0, 6.0];
        let expected = ref_solve(a3.clone(), b3.clone());
        let mut a3 = Dense::from_rows(&a3);
        let mut b3 = b3;
        refactor(&mut a3, &mut b3, &f).unwrap();
        let x = solve_factorized(&a3, &b3).unwrap();
        for (k, e2) in x.iter().zip(&expected) {
            assert!((k - e2).abs() <= 1e-12 * (1.0 + e2.abs().abs()));
        }
    }
}
