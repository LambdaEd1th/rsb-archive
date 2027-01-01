use super::{
    format::{AstcQuality, astc_data_size},
    grid::MAX_PIXELS,
    pack::solid,
    search::Search,
};
use crate::error::Result;
use crate::ptx::Rgba8Surface;

/// Encode canonical RGBA8 pixels as raw 2D ASTC LDR blocks.
pub fn encode_astc_rgba8(
    surface: Rgba8Surface<'_>,
    block_width: u32,
    block_height: u32,
    quality: AstcQuality,
) -> Result<Vec<u8>> {
    let size = astc_data_size(surface.width(), surface.height(), block_width, block_height)?;
    let mut output = vec![0; size];
    if size == 0 {
        return Ok(output);
    }
    let encoder = Encoder::new(block_width, block_height, quality);
    let columns = surface.width().div_ceil(block_width) as usize;
    for_rows(
        output.as_chunks_mut::<16>().0,
        columns,
        columns,
        |y, row| -> Result<()> {
            for (x, block) in row.iter_mut().enumerate() {
                let left = x as u32 * block_width;
                let top = y * block_height;
                *block =
                    encoder.encode(surface.width() - left, surface.height() - top, |dx, dy| {
                        surface.pixel(left + dx, top + dy)
                    });
            }
            Ok(())
        },
    )?;
    Ok(output)
}

/// Native atlases often have large solid areas next to expensive detail.
/// Hand out independent rows on demand so a blank half does not leave
/// workers idle. Small edits and Web Workers stay on the calling thread.
pub(super) fn for_rows<E: Send>(
    blocks: &mut [[u8; 16]],
    stride: usize,
    active_columns: usize,
    visit: impl Fn(u32, &mut [[u8; 16]]) -> std::result::Result<(), E> + Sync,
) -> std::result::Result<(), E> {
    let rows = blocks.chunks_exact_mut(stride).enumerate();
    #[cfg(not(target_arch = "wasm32"))]
    if rows.len() > 1 && rows.len() * active_columns >= 1024 {
        let threads = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(8)
            .min(rows.len());
        if threads > 1 {
            let queue = std::sync::Mutex::new(rows);
            let run = || {
                loop {
                    let next = queue.lock().expect("row iterator lock").next();
                    let Some((i, row)) = next else {
                        return Ok(());
                    };
                    visit(i as u32, row)?;
                }
            };
            return std::thread::scope(|scope| {
                let mut jobs = Vec::with_capacity(threads - 1);
                for _ in 1..threads {
                    // If the system cannot start another thread, finish the
                    // remaining rows on the threads already available.
                    let Ok(job) = std::thread::Builder::new().spawn_scoped(scope, run) else {
                        break;
                    };
                    jobs.push(job);
                }
                run()?;
                for job in jobs {
                    job.join().expect("ASTC row encoder")?;
                }
                Ok(())
            });
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = active_columns;
    for (i, row) in rows {
        visit(i as u32, row)?;
    }
    Ok(())
}

pub(super) struct Encoder {
    width: u32,
    height: u32,
    search: Search,
}

impl Encoder {
    pub fn new(width: u32, height: u32, quality: AstcQuality) -> Self {
        Self {
            width,
            height,
            search: Search::new(width, height, quality),
        }
    }

    pub fn encode(
        &self,
        remaining_width: u32,
        remaining_height: u32,
        mut pixel: impl FnMut(u32, u32) -> [u8; 4],
    ) -> [u8; 16] {
        let w = remaining_width.min(self.width);
        let h = remaining_height.min(self.height);
        let mut block = [[0; 4]; MAX_PIXELS];
        let mut n = 0;
        for y in 0..self.height {
            for x in 0..self.width {
                block[n] = pixel(x.min(w - 1), y.min(h - 1));
                n += 1;
            }
        }
        if block[1..n].iter().all(|&p| p == block[0]) {
            return solid(block[0]);
        }
        self.search.encode(&block[..n], w as usize, h as usize)
    }
}
