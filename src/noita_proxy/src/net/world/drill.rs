//! Apply a drill stroke to an RLE snapshot. Expand only the clipped rectangle,
//! then splice each edited row into the unchanged spans in storage order.
use super::world_model::{RunReader, chunk::CompactPixel, encoding::PixelRunner};
use super::{CHUNK_SIZE, Chunk, ChunkCoord, ChunkData, Pixel, PixelFlags, WorldManager};
use rand::Rng;
use std::ops::Range;

const AREA: usize = CHUNK_SIZE * CHUNK_SIZE;

pub(super) fn rolls(chance: u8, mut random: impl Rng) -> impl FnMut() -> bool {
    move || chance == 100 || random.random_bool((chance as f64 / 100.0).clamp(0.0, 1.0))
}

impl WorldManager {
    pub(super) fn drill_chunk(
        &self,
        coord: ChunkCoord,
        xs: Range<i32>,
        ys: Range<i32>,
        paint: Pixel,
        mut roll: impl FnMut() -> bool,
        hit: impl Fn(i32, i32) -> bool,
    ) -> Option<(ChunkCoord, ChunkData, bool)> {
        let width = xs.len();
        if width == 0 || ys.is_empty() {
            return None;
        }
        // A previous cut already supersedes both live models. Otherwise the
        // local model wins, then inbound terrain, then stored terrain.
        let recent = self.is_storage_recent.contains(&coord);
        let live = if recent {
            None
        } else {
            self.outbound_model
                .chunk(coord)
                .or_else(|| self.inbound_model.chunk(coord))
                .map(Chunk::to_chunk_data)
        };
        let source = live.as_ref().or_else(|| self.chunk_storage.get(&coord));
        if source.is_none() && !recent && (paint.material != 0 || !self.nice_terraforming) {
            return None;
        }
        let start = |y: i32| y as usize * CHUNK_SIZE + xs.start as usize;
        let mut pixels = vec![CompactPixel::default(); width * ys.len()];
        let mut read = RunReader::new(source);
        for (row, y) in pixels.chunks_exact_mut(width).zip(ys.clone()) {
            read.until(start(y), |_, _| {});
            let mut col = 0;
            read.until(start(y) + width, |value, n| {
                row[col..col + n].fill(value);
                col += n;
            });
        }

        // Preserve the original x-major draw order and the short circuit
        // for protected materials. Even painting the same value is an event.
        let mut changed = false;
        let fill = paint.to_compact();
        for (col, x) in xs.clone().enumerate() {
            for (row, y) in ys.clone().enumerate() {
                if !hit(x, y) {
                    continue;
                }
                let dst = &mut pixels[row * width + col];
                let p = Pixel::from_compact(*dst);
                if (p.flags == PixelFlags::Unknown
                    || self
                        .materials
                        .get(&p.material)
                        .is_none_or(|(_, _, cell, _)| cell.can_remove(true, false)))
                    && roll()
                {
                    *dst = fill;
                    changed = true;
                }
            }
        }
        if !changed {
            return None;
        }

        let mut read = RunReader::new(source);
        let mut out = PixelRunner::new();
        for (row, y) in pixels.chunks_exact(width).zip(ys) {
            read.until(start(y), |value, n| out.put_span(value, n));
            read.until(start(y) + width, |_, _| {});
            for &p in row {
                out.put_pixel(p);
            }
        }
        read.until(AREA, |value, n| out.put_span(value, n));
        Some((coord, ChunkData { runs: out.build() }, live.is_some()))
    }
}
