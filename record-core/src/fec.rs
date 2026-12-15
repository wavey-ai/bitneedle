// Copyright © Wavey Inc
// Licensed under the Wavey Artist Source Licence.
// Patent pending. All patent rights are reserved except as expressly granted by the licence.
// Commercial licensing: label@yl.vin

//! Finite-field `GF(256)` Forward Error Correction for Bitneedle 1.0 picture records:
//!
//! 1. **Interleaved systematic Reed-Solomon (`RS`) with Berlekamp-Massey, Chien
//!    search, and Forney error evaluation**: self-heals *unknown* byte/pixel
//!    corruptions and contiguous tangential/radial scratches in `WVR1` rim
//!    descriptors and `WVS1` groove-carrier sidecars without requiring an
//!    erasure mask.
//! 2. **Systematic Cauchy `GF(256)` matrix erasure coding**: recovers up to
//!    `100%` of parity capacity across *known* `FrameHeaderV2` packet erasures
//!    detected by IEEE CRC-32 using `WVG1` inter-track gap repair rings.

use anyhow::{bail, ensure, Result};

/// Primitive polynomial `x^8 + x^4 + x^3 + x^2 + 1` (`0x11D`), standard for
/// Reed-Solomon and Cauchy `GF(256)` codes.
const GF_POLY: u16 = 0x11D;

struct GfTables {
    exp: [u8; 512],
    log: [u8; 256],
}

const fn build_gf_tables() -> GfTables {
    let mut exp = [0u8; 512];
    let mut log = [0u8; 256];
    let mut x = 1u16;
    let mut i = 0usize;
    while i < 255 {
        exp[i] = x as u8;
        exp[i + 255] = x as u8;
        log[x as usize] = i as u8;
        x <<= 1;
        if (x & 0x100) != 0 {
            x ^= GF_POLY;
        }
        i += 1;
    }
    exp[510] = 1;
    exp[511] = 2;
    GfTables { exp, log }
}

static GF: GfTables = build_gf_tables();

#[inline]
pub fn gf_mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        0
    } else {
        let idx = usize::from(GF.log[usize::from(a)]) + usize::from(GF.log[usize::from(b)]);
        GF.exp[idx]
    }
}

#[inline]
pub fn gf_div(a: u8, b: u8) -> u8 {
    assert!(b != 0, "division by zero in GF(256)");
    if a == 0 {
        0
    } else {
        let idx = 255 + usize::from(GF.log[usize::from(a)]) - usize::from(GF.log[usize::from(b)]);
        GF.exp[idx]
    }
}

#[inline]
pub fn gf_inv(a: u8) -> u8 {
    assert!(a != 0, "inverse of zero in GF(256)");
    GF.exp[255 - usize::from(GF.log[usize::from(a)])]
}

#[inline]
fn gf_pow(x: i32) -> u8 {
    GF.exp[(x.rem_euclid(255)) as usize]
}

fn poly_scale(p: &[u8], x: u8) -> Vec<u8> {
    p.iter().map(|&c| gf_mul(c, x)).collect()
}

fn poly_add(p: &[u8], q: &[u8]) -> Vec<u8> {
    let len = p.len().max(q.len());
    let mut out = vec![0u8; len];
    for (i, &c) in p.iter().enumerate() {
        out[i + len - p.len()] ^= c;
    }
    for (i, &c) in q.iter().enumerate() {
        out[i + len - q.len()] ^= c;
    }
    out
}

fn poly_mul(p: &[u8], q: &[u8]) -> Vec<u8> {
    if p.is_empty() || q.is_empty() {
        return Vec::new();
    }
    let mut out = vec![0u8; p.len() + q.len() - 1];
    for (j, &qj) in q.iter().enumerate() {
        if qj != 0 {
            for (i, &pi) in p.iter().enumerate() {
                out[i + j] ^= gf_mul(pi, qj);
            }
        }
    }
    out
}

fn poly_eval(p: &[u8], x: u8) -> u8 {
    let mut y = 0u8;
    for &c in p {
        y = gf_mul(y, x) ^ c;
    }
    y
}

fn rs_generator_poly(nsym: usize) -> Vec<u8> {
    let mut g = vec![1u8];
    for i in 0..nsym {
        g = poly_mul(&g, &[1u8, gf_pow(i as i32)]);
    }
    g
}

fn rs_encode_block_parity(msg: &[u8], nsym: usize) -> Result<Vec<u8>> {
    ensure!(nsym > 0, "RS parity symbol count must be non-zero");
    ensure!(
        msg.len() + nsym <= 255,
        "RS codeword length {} exceeds 255",
        msg.len() + nsym
    );
    let gen = rs_generator_poly(nsym);
    let mut parity = vec![0u8; nsym];
    for &byte in msg {
        let feedback = byte ^ parity[0];
        parity.copy_within(1..nsym, 0);
        parity[nsym - 1] = 0;
        if feedback != 0 {
            for j in 0..nsym {
                parity[j] ^= gf_mul(gen[j + 1], feedback);
            }
        }
    }
    Ok(parity)
}

fn rs_calc_syndromes(codeword: &[u8], nsym: usize) -> Vec<u8> {
    let mut synd = vec![0u8; nsym];
    for (i, slot) in synd.iter_mut().enumerate() {
        *slot = poly_eval(codeword, gf_pow(i as i32));
    }
    synd
}

/// Repairs one systematic `RS(msg.len() + parity.len(), msg.len())` codeword in
/// place, correcting up to `parity.len() / 2` unknown symbol errors anywhere in
/// `msg` or `parity`. Returns the number of repaired symbols (`0` if clean).
fn rs_repair_block(msg: &mut [u8], parity: &mut [u8]) -> Result<usize> {
    let nsym = parity.len();
    if nsym == 0 || msg.is_empty() {
        return Ok(0);
    }
    let n = msg.len() + nsym;
    ensure!(n <= 255, "RS block length {n} exceeds GF(256) limit 255");

    let mut cw = Vec::with_capacity(n);
    cw.extend_from_slice(msg);
    cw.extend_from_slice(parity);

    let synd = rs_calc_syndromes(&cw, nsym);
    if synd.iter().all(|&s| s == 0) {
        return Ok(0);
    }

    // Berlekamp-Massey error-locator polynomial (lowest-degree-first `err_loc`,
    // where err_loc[0] == 1).
    let mut err_loc = vec![1u8];
    let mut old_loc = vec![1u8];
    for i in 0..nsym {
        let mut delta = synd[i];
        for j in 1..err_loc.len() {
            delta ^= gf_mul(err_loc[err_loc.len() - 1 - j], synd[i - j]);
        }
        old_loc.push(0);
        if delta != 0 {
            if old_loc.len() > err_loc.len() {
                let new_loc = poly_scale(&old_loc, delta);
                old_loc = poly_scale(&err_loc, gf_inv(delta));
                err_loc = new_loc;
            }
            err_loc = poly_add(&err_loc, &poly_scale(&old_loc, delta));
        }
    }

    while err_loc.len() > 1 && err_loc[0] == 0 {
        err_loc.remove(0);
    }
    let errs = err_loc.len() - 1;
    if errs == 0 || errs * 2 > nsym {
        bail!("RS block has too many errors ({errs}) for {nsym} parity bytes");
    }

    // Chien search: for codeword index `pos`, X = alpha^(n - 1 - pos), so root of
    // Lambda(x) = prod(1 + X_k * x) is x = X^(-1) = alpha^(-(n - 1 - pos)).
    let mut err_pos = Vec::with_capacity(errs);
    for pos in 0..n {
        let power = (n - 1 - pos) as i32;
        if poly_eval(&err_loc, gf_pow(-power)) == 0 {
            err_pos.push(pos);
        }
    }
    if err_pos.len() != errs {
        bail!(
            "RS Chien search found {} roots for {errs}-degree locator",
            err_pos.len()
        );
    }

    // Forney algorithm: compute error evaluator Omega(x) = (S(x) * Lambda(x)) mod x^nsym.
    // Represent S(x) highest-degree-first: [S_{nsym-1}, ..., S_0].
    let mut synd_rev = synd.clone();
    synd_rev.reverse();
    let prod = poly_mul(&synd_rev, &err_loc);
    let omega = &prod[prod.len().saturating_sub(nsym)..];

    for &pos in &err_pos {
        let power = (n - 1 - pos) as i32;
        let x = gf_pow(power);
        let x_inv = gf_pow(-power);

        // Formal derivative Lambda'(x_inv) in characteristic 2 (odd powers only):
        // err_loc is highest-degree-first [c_errs, ..., c_1, c_0].
        let mut deriv = 0u8;
        let deg = err_loc.len() - 1;
        for (idx, &coeff) in err_loc.iter().enumerate() {
            let k = deg - idx;
            if (k & 1) == 1 && coeff != 0 {
                // k * coeff * x_inv^(k - 1)
                let term = gf_mul(coeff, gf_pow(-power * ((k - 1) as i32)));
                deriv ^= term;
            }
        }
        ensure!(deriv != 0, "RS Forney formal derivative vanished");

        let y = gf_mul(x, gf_div(poly_eval(omega, x_inv), deriv));
        cw[pos] ^= y;
    }

    let check = rs_calc_syndromes(&cw, nsym);
    ensure!(
        check.iter().all(|&s| s == 0),
        "RS block repair failed residual syndrome check"
    );

    msg.copy_from_slice(&cw[..msg.len()]);
    parity.copy_from_slice(&cw[msg.len()..]);
    Ok(errs)
}

/// Computes `parity_len` bytes of interleaved systematic `GF(256)` Reed-Solomon
/// parity over `data` (arbitrary length). Interleaving spreads contiguous pixel
/// or groove scratches across stripes so burst errors self-heal without erasure
/// masks.
pub fn encode_interleaved_rs_parity(data: &[u8], parity_len: usize) -> Result<Vec<u8>> {
    if parity_len == 0 || data.is_empty() {
        return Ok(vec![0u8; parity_len]);
    }
    let total = data
        .len()
        .checked_add(parity_len)
        .ok_or_else(|| anyhow::anyhow!("RS total length overflow"))?;
    let stripes = total.div_ceil(255).max(1);
    ensure!(
        parity_len >= stripes * 2,
        "parity_len ({parity_len}) must provide at least 2 parity bytes per stripe ({stripes} stripes)"
    );

    let mut parity_stripes: Vec<Vec<u8>> = Vec::with_capacity(stripes);
    for s in 0..stripes {
        let mut msg_s = Vec::with_capacity(data.len().div_ceil(stripes));
        let mut idx = s;
        while idx < data.len() {
            msg_s.push(data[idx]);
            idx += stripes;
        }
        // Distribute parity_len across stripes: first `parity_len % stripes` get +1.
        let nsym_s = (parity_len / stripes) + usize::from(s < (parity_len % stripes));
        if msg_s.is_empty() {
            parity_stripes.push(vec![0u8; nsym_s]);
        } else {
            parity_stripes.push(rs_encode_block_parity(&msg_s, nsym_s)?);
        }
    }

    // Interleave parity output across stripes as well so burst damage in the
    // parity tail also spreads evenly across stripes.
    let mut out = vec![0u8; parity_len];
    for (p_idx, slot) in out.iter_mut().enumerate() {
        let s = p_idx % stripes;
        let row = p_idx / stripes;
        *slot = parity_stripes[s][row];
    }
    Ok(out)
}

/// Repairs `data` (and `parity`) in place using interleaved systematic `GF(256)`
/// Reed-Solomon decoding. Returns the total number of repaired byte symbols.
pub fn repair_interleaved_rs_in_place(data: &mut [u8], parity: &mut [u8]) -> Result<usize> {
    let parity_len = parity.len();
    if parity_len == 0 || data.is_empty() {
        return Ok(0);
    }
    let total = data.len() + parity_len;
    let stripes = total.div_ceil(255).max(1);
    ensure!(
        parity_len >= stripes * 2,
        "parity_len ({parity_len}) is smaller than 2 bytes per stripe ({stripes} stripes)"
    );

    let mut total_repaired = 0usize;
    for s in 0..stripes {
        let mut msg_s = Vec::with_capacity(data.len().div_ceil(stripes));
        let mut idx = s;
        while idx < data.len() {
            msg_s.push(data[idx]);
            idx += stripes;
        }
        if msg_s.is_empty() {
            continue;
        }
        let nsym_s = (parity_len / stripes) + usize::from(s < (parity_len % stripes));
        let mut par_s = Vec::with_capacity(nsym_s);
        for row in 0..nsym_s {
            par_s.push(parity[row * stripes + s]);
        }

        let fixed = rs_repair_block(&mut msg_s, &mut par_s)?;
        if fixed > 0 {
            for (row, &byte) in msg_s.iter().enumerate() {
                data[row * stripes + s] = byte;
            }
            for (row, &byte) in par_s.iter().enumerate() {
                parity[row * stripes + s] = byte;
            }
            total_repaired += fixed;
        }
    }
    Ok(total_repaired)
}

// ---------------------------------------------------------------------------
// Systematic Cauchy GF(256) Matrix Erasure Coding (for WVG1 packet erasures)
// ---------------------------------------------------------------------------

#[inline]
fn cauchy_element(parity_row: usize, source_col: usize, k: usize) -> u8 {
    // Distinct x_i in [k..k+m) and y_j in [0..k), all inside 0..256.
    let x = (k + parity_row) as u8;
    let y = source_col as u8;
    gf_inv(x ^ y)
}

/// Encodes `m = parity_shards.len()` Cauchy `GF(256)` parity shards over
/// `k = source_shards.len()` equal-length source shards (`k + m <= 256`).
pub fn encode_cauchy_erasure_shards(
    source_shards: &[&[u8]],
    shard_len: usize,
    m: usize,
) -> Result<Vec<Vec<u8>>> {
    let k = source_shards.len();
    ensure!(k > 0, "Cauchy erasure coding requires at least one source shard");
    ensure!(k + m <= 256, "Cauchy GF(256) shard count {} exceeds 256", k + m);
    for (idx, s) in source_shards.iter().enumerate() {
        ensure!(
            s.len() == shard_len,
            "Cauchy source shard {idx} length {} != {shard_len}",
            s.len()
        );
    }

    let mut parity = vec![vec![0u8; shard_len]; m];
    for (r, p_row) in parity.iter_mut().enumerate() {
        for (c, src) in source_shards.iter().enumerate() {
            let coeff = cauchy_element(r, c, k);
            for (dst_b, &src_b) in p_row.iter_mut().zip(*src) {
                *dst_b ^= gf_mul(coeff, src_b);
            }
        }
    }
    Ok(parity)
}

/// Recovers any missing source shards (`None` entries in `shards[0..k]`) using
/// available source and Cauchy parity shards (`shards[k..k+m]`). Requires at
/// least `k` surviving shards of length `shard_len`.
pub fn recover_cauchy_erasure_shards(
    shards: &mut [Option<Vec<u8>>],
    k: usize,
    shard_len: usize,
) -> Result<usize> {
    let total = shards.len();
    ensure!(k > 0 && k <= total && total <= 256, "invalid Cauchy shard layout");

    let missing_sources: Vec<usize> = (0..k).filter(|&i| shards[i].is_none()).collect();
    if missing_sources.is_empty() {
        return Ok(0);
    }

    let mut surviving_indices = Vec::with_capacity(k);
    for (idx, shard) in shards.iter().enumerate() {
        if let Some(buf) = shard {
            ensure!(buf.len() == shard_len, "Cauchy shard {idx} length mismatch");
            surviving_indices.push(idx);
            if surviving_indices.len() == k {
                break;
            }
        }
    }
    ensure!(
        surviving_indices.len() == k,
        "insufficient surviving Cauchy shards ({} available, {k} required)",
        surviving_indices.len()
    );

    // Build the k x k encoding submatrix for the surviving rows and invert it
    // via Gauss-Jordan elimination over GF(256).
    let mut mat = vec![vec![0u8; k]; k];
    let mut inv = vec![vec![0u8; k]; k];
    for r in 0..k {
        inv[r][r] = 1;
        let row_id = surviving_indices[r];
        if row_id < k {
            mat[r][row_id] = 1;
        } else {
            let parity_row = row_id - k;
            for c in 0..k {
                mat[r][c] = cauchy_element(parity_row, c, k);
            }
        }
    }

    for col in 0..k {
        let pivot = (col..k)
            .find(|&r| mat[r][col] != 0)
            .ok_or_else(|| anyhow::anyhow!("Cauchy submatrix is singular"))?;
        if pivot != col {
            mat.swap(col, pivot);
            inv.swap(col, pivot);
        }
        let scale = gf_inv(mat[col][col]);
        for c in 0..k {
            mat[col][c] = gf_mul(mat[col][c], scale);
            inv[col][c] = gf_mul(inv[col][c], scale);
        }
        for r in 0..k {
            if r != col && mat[r][col] != 0 {
                let factor = mat[r][col];
                for c in 0..k {
                    mat[r][c] ^= gf_mul(factor, mat[col][c]);
                    inv[r][c] ^= gf_mul(factor, inv[col][c]);
                }
            }
        }
    }

    let surviving_refs: Vec<Vec<u8>> = surviving_indices
        .iter()
        .map(|&idx| shards[idx].as_ref().unwrap().clone())
        .collect();

    for &missing_idx in &missing_sources {
        let mut recovered = vec![0u8; shard_len];
        for (s_pos, surv_buf) in surviving_refs.iter().enumerate() {
            let coeff = inv[missing_idx][s_pos];
            if coeff != 0 {
                for (dst_b, &src_b) in recovered.iter_mut().zip(surv_buf) {
                    *dst_b ^= gf_mul(coeff, src_b);
                }
            }
        }
        shards[missing_idx] = Some(recovered);
    }

    Ok(missing_sources.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaved_rs_self_heals_unknown_burst_scratches_across_multi_stripe_payloads() {
        let original: Vec<u8> = (0..640).map(|i| ((i * 73 + 19) & 0xFF) as u8).collect();
        let parity_len = 160; // 640 + 160 = 800 B -> 4 stripes, ~40 parity B/stripe (20 errors/stripe = 80 contiguous burst bytes!)
        let mut parity = encode_interleaved_rs_parity(&original, parity_len).unwrap();

        let mut damaged = original.clone();
        // Scratch 60 consecutive bytes right through the middle of the descriptor/sidecar!
        for slot in &mut damaged[180..240] {
            *slot ^= 0xA5;
        }
        // Also corrupt 10 parity bytes!
        for slot in &mut parity[10..20] {
            *slot ^= 0x5A;
        }

        let fixed = repair_interleaved_rs_in_place(&mut damaged, &mut parity).unwrap();
        assert_eq!(fixed, 70);
        assert_eq!(damaged, original);
    }

    #[test]
    fn cauchy_matrix_recovers_full_erasure_capacity() {
        let k = 8usize;
        let m = 3usize;
        let shard_len = 512usize;
        let sources: Vec<Vec<u8>> = (0..k)
            .map(|s| {
                (0..shard_len)
                    .map(|b| (((s * 97 + b * 31 + 7) ^ (b >> 3)) & 0xFF) as u8)
                    .collect()
            })
            .collect();
        let source_refs: Vec<&[u8]> = sources.iter().map(Vec::as_slice).collect();
        let parity = encode_cauchy_erasure_shards(&source_refs, shard_len, m).unwrap();

        let mut shards: Vec<Option<Vec<u8>>> = sources.iter().cloned().map(Some).collect();
        shards.extend(parity.into_iter().map(Some));

        // Erase 3 full source shards (100% of parity count m = 3!)
        shards[1] = None;
        shards[4] = None;
        shards[7] = None;

        let recovered = recover_cauchy_erasure_shards(&mut shards, k, shard_len).unwrap();
        assert_eq!(recovered, 3);
        for i in 0..k {
            assert_eq!(shards[i].as_deref().unwrap(), sources[i].as_slice());
        }
    }
}
