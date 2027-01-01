//! Immutable ASTC data shared by all compute dispatches of one footprint.
//! Only the GPU module owns WGPU resources. Derive bit layouts, partitions
//! and integer expansions from the same definitions as the CPU decoder.

use super::{
    decoder_core::{
        ENCODING_MAP, Footprint, IntegerEncodingType, hardware_compatible, quint_index,
        select_2d_partition, trit_index, weight_layout,
    },
    sequence::LEVELS,
};
use crate::{RsbError, ptx::PtxResult};

/// Validate before the driver sees any compressed data. Some non-canonical
/// blocks accepted by the CPU decoder require the portable path.
pub(crate) fn validate(data: &[u8], width: u32, bw: u32, bh: u32) -> PtxResult<bool> {
    let footprint = Footprint::new(bw, bh);
    let cols = width.div_ceil(bw) as usize;
    let mut hardware = true;
    for (i, block) in data.as_chunks::<16>().0.iter().enumerate() {
        hardware &= hardware_compatible(block, footprint).ok_or_else(|| {
            RsbError::Astc(format!(
                "illegal ASTC block at ({}, {})",
                i % cols,
                i / cols
            ))
        })?;
    }
    Ok(hardware)
}

/// Mirrors the fixed arrays of Tables in decode_astc.wgsl. Offsets into
/// the variable-length tail are measured in words relative to that tail.
const MODES: usize = 2048;
const COLORS: usize = 10 * 128;
const WEIGHTS: usize = 12;
const TRITS: usize = 256;
const QUINTS: usize = 128;
const HEADER: usize = MODES + COLORS + WEIGHTS + TRITS + QUINTS;

fn quantizer(table: &mut Vec<u32>, levels: usize, weight: bool) -> u32 {
    let encoding = ENCODING_MAP[levels - 1];
    let radix = match encoding.encoding {
        IntegerEncodingType::JustBits => 0,
        IntegerEncodingType::Trit => 1,
        IntegerEncodingType::Quint => 2,
    };
    let offset = (table.len() - HEADER) as u32;
    table.extend((0..levels as u32).map(|v| u32::from(encoding.unquantize(v, weight))));
    (offset << 8) | (radix << 4) | encoding.num_bits
}

/// One word holds either five two-bit trits or three three-bit quints.
fn digits(mut value: usize, radix: usize, bits: usize) -> u32 {
    let mut word = 0;
    let mut shift = 0;
    while value != 0 {
        word |= ((value % radix) as u32) << shift;
        value /= radix;
        shift += bits;
    }
    word
}

pub(crate) fn tables(w: u32, h: u32) -> (Vec<u32>, u32) {
    let mut data = vec![0u32; HEADER];
    for (id, mode) in data[..MODES].iter_mut().enumerate() {
        let Some((gx, gy, dual, levels)) = weight_layout(id as u16) else {
            continue;
        };
        if gx > w || gy > h {
            continue;
        }
        let qi = LEVELS[..WEIGHTS]
            .binary_search(&(levels as usize))
            .expect("valid weight levels");
        let bits =
            ENCODING_MAP[levels as usize - 1].get_bit_length(gx * gy * (1 + u32::from(dual)));
        *mode = gx | (gy << 4) | (u32::from(dual) << 8) | (bits << 9) | ((qi as u32) << 16);
    }
    // Later quantizers overwrite earlier ones only where they fit in the
    // available endpoint bits. Endpoint counts are always even.
    for &levels in &LEVELS[4..] {
        let q = quantizer(&mut data, levels, false);
        for (i, row) in data[MODES..MODES + COLORS]
            .as_chunks_mut::<128>()
            .0
            .iter_mut()
            .enumerate()
            .skip(1)
        {
            let needed = ENCODING_MAP[levels - 1].get_bit_length(2 * i as u32) as usize;
            if needed < row.len() {
                row[needed..].fill(q);
            }
        }
    }
    let offset = MODES + COLORS;
    for (i, &levels) in LEVELS[..WEIGHTS].iter().enumerate() {
        data[offset + i] = quantizer(&mut data, levels, true);
    }
    let offset = offset + WEIGHTS;
    for i in 0..TRITS {
        data[offset + i] = digits(trit_index(i as u8), 3, 2);
    }
    let offset = offset + TRITS;
    for i in 0..QUINTS {
        data[offset + i] = digits(quint_index(i as u8), 5, 3);
    }

    // Sixteen partition labels per word. Only the footprint affects these
    // masks, so the partition hash never runs in a per-image shader loop.
    let masks = (data.len() - HEADER) as u32;
    let pixels = w * h;
    let stride = pixels.div_ceil(16) as usize;
    let base = data.len();
    data.resize(base + 3 * 1024 * stride, 0);
    for (i, words) in data[base..].chunks_exact_mut(stride).enumerate() {
        let count = 2 + i / 1024;
        let seed = (i % 1024) as u32;
        for j in 0..pixels {
            let part = select_2d_partition(seed, j % w, j / w, count, pixels < 32);
            words[(j / 16) as usize] |= (part as u32) << (2 * (j % 16));
        }
    }
    (data, masks)
}

// Fixed arrays, all quantizer expansions, and at most nine words per
// partition mask (12x12). Checked for every footprint by the GPU tests.
pub(crate) const MAX_TABLE_BYTES: u64 = 128 * 1024;

#[cfg(test)]
#[test]
fn tables_fit_the_declared_storage_bound() {
    for (bw, bh) in crate::ptx::ASTC_BLOCK_SIZES {
        let (table, _) = tables(bw, bh);
        assert!((table.len() * 4) as u64 <= MAX_TABLE_BYTES);
    }
}

pub(crate) mod search;
