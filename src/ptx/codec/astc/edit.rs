//! Block-local editing of a raw ASTC atlas. Edge texels are replicated
//! exactly as in a full encode, without allocating a decoded atlas.

use super::{
    AstcQuality,
    decoder_core::{Footprint, astc_decode_block},
    encode::{Encoder, for_rows},
    grid::MAX_PIXELS,
};
use crate::ptx::{PtxError, PtxFormat, PtxPayload, PtxResult, Rgba8Surface};

pub(crate) fn replace_region(
    payload: &PtxPayload<'_>,
    x: u32,
    y: u32,
    patch: Rgba8Surface<'_>,
    quality: AstcQuality,
) -> PtxResult<Vec<u8>> {
    payload.validate_region(x, y, patch.width(), patch.height())?;
    let desc = payload.descriptor();
    let PtxFormat::Astc {
        block_width: bw,
        block_height: bh,
    } = desc.format
    else {
        return Err(PtxError::UnsupportedFormat(desc.format));
    };
    let encoder = Encoder::new(bw, bh, quality);
    let footprint = Footprint::new(bw, bh);
    let columns = desc.width.div_ceil(bw) as usize;
    let mut output = payload.data().to_vec();
    let blocks = output.as_chunks_mut::<16>().0;
    let (right, bottom) = (x + patch.width(), y + patch.height());
    let rows = y / bh..bottom.div_ceil(bh);
    let cols = (x / bw) as usize..right.div_ceil(bw) as usize;
    let tiles = &mut blocks[rows.start as usize * columns..rows.end as usize * columns];
    for_rows(tiles, columns, cols.len(), |dy, row| {
        let by = rows.start + dy;
        for (bx, block) in cols.clone().zip(&mut row[cols.clone()]) {
            let bx = bx as u32;
            let (left, top) = (bx * bw, by * bh);
            let end_x = left.saturating_add(bw).min(desc.width);
            let end_y = top.saturating_add(bh).min(desc.height);
            let mut pixels = [[0; 4]; MAX_PIXELS];
            let valid = astc_decode_block(block, footprint, |dx, dy, p| {
                pixels[(dy * bw + dx) as usize] = p;
            });
            // A complete replacement can also repair an invalid block.
            if !valid && (x > left || y > top || right < end_x || bottom < end_y) {
                return Err(PtxError::Codec(format!(
                    "illegal ASTC block at ({bx}, {by})"
                )));
            }
            let mut changed = !valid;
            for py in y.max(top)..bottom.min(end_y) {
                for px in x.max(left)..right.min(end_x) {
                    let old = &mut pixels[((py - top) * bw + (px - left)) as usize];
                    let new = patch.pixel(px - x, py - y);
                    changed |= *old != new;
                    *old = new;
                }
            }
            if changed {
                *block = encoder.encode(end_x - left, end_y - top, |dx, dy| {
                    pixels[(dy * bw + dx) as usize]
                });
            }
        }
        Ok(())
    })?;
    Ok(output)
}
