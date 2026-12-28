//! Per-explosion, read-only view of terrain. Hundreds of rays can share a
//! decompression without leaking it to a later explosion or another world.
use super::{CHUNK_SIZE, Chunk, ChunkCoord, TAU, WorldManager, compute_atans, f32x8, get_ray};
use std::ops::Deref;
use std::sync::OnceLock;

pub(super) struct Grid {
    center: ChunkCoord,
    near: [OnceLock<Box<Chunk>>; 9],
}

pub(super) enum View<'a> {
    Live(&'a Chunk),
    Stored(&'a Chunk),
    Far(Box<Chunk>),
}

impl Deref for View<'_> {
    type Target = Chunk;
    fn deref(&self) -> &Chunk {
        match self {
            Self::Live(chunk) | Self::Stored(chunk) => chunk,
            Self::Far(chunk) => chunk,
        }
    }
}

impl Grid {
    pub(super) fn new(x: i32, y: i32) -> Self {
        let s = CHUNK_SIZE as i32;
        Self {
            center: ChunkCoord(x.div_euclid(s), y.div_euclid(s)),
            near: Default::default(),
        }
    }

    pub(super) fn read<'a>(
        &'a self,
        world: &'a WorldManager,
        coord: ChunkCoord,
    ) -> Option<View<'a>> {
        if !world.is_storage_recent.contains(&coord)
            && let Some(live) = world
                .outbound_model
                .chunk(coord)
                .or_else(|| world.inbound_model.chunk(coord))
        {
            return Some(View::Live(live));
        }
        let stored = world.chunk_storage.get(&coord)?;
        let decode = || {
            let mut chunk = Box::<Chunk>::default();
            stored.apply_to_chunk(&mut chunk);
            chunk
        };
        let col = coord.0 - self.center.0 + 1;
        let row = coord.1 - self.center.1 + 1;
        if (0..3).contains(&col) && (0..3).contains(&row) {
            let slot = &self.near[(row * 3 + col) as usize];
            Some(View::Stored(slot.get_or_init(decode)))
        } else {
            // Keep the bound independent of large modded blast radii.
            Some(View::Far(decode()))
        }
    }
}

// Use the same vector arithmetic as the original full 128x128 table.
// The direction of a cell depends only on the integer displacement and
// ray count. Share compact tables for the small radii used by DIGGER.
pub(super) struct Bins {
    extent: i32,
    stride: usize,
    data: Box<[u8]>,
}

impl Bins {
    fn new(rays: u64) -> Self {
        let extent = (1..=CHUNK_SIZE as u64)
            .rev()
            .find(|&r| get_ray(r) == rays)
            .unwrap() as i32;
        let width = (2 * extent + 1) as usize;
        let stride = width.next_multiple_of(8);
        let mut data = Vec::with_capacity(width * stride);
        for dy in -extent..=extent {
            let y = f32x8::splat(dy as f32);
            for start in (0..stride).step_by(8) {
                let x = f32x8::from(std::array::from_fn(|i| {
                    (start as i32 + i as i32 - extent) as f32
                }));
                let angles = rays as f32 * (1.0 + y.atan2(x) / TAU);
                data.extend(angles.to_array().map(|value| (value % rays as f32) as u8));
            }
        }
        Self {
            extent,
            stride,
            data: data.into_boxed_slice(),
        }
    }

    fn at(&self, x: i32, y: i32) -> usize {
        let col = (x + self.extent) as usize;
        let row = (y + self.extent) as usize;
        self.data[row * self.stride + col] as usize
    }
}

pub(super) enum Angles {
    Near(&'static Bins),
    Full(Vec<f32>, f32),
}

impl Angles {
    pub(super) fn new(r: u64, rays: u64, cx: i32, cy: i32, x: i32, y: i32) -> Self {
        static TABLES: [OnceLock<Bins>; 26] = [const { OnceLock::new() }; 26];
        if r <= CHUNK_SIZE as u64 && rays <= 200 {
            Self::Near(TABLES[(rays / 8) as usize].get_or_init(|| Bins::new(rays)))
        } else {
            Self::Full(compute_atans(cx, cy, rays as f32, x, y), rays as f32)
        }
    }

    pub(super) fn at(&self, px: usize, dx: i32, dy: i32) -> usize {
        match self {
            Self::Near(table) => table.at(dx, dy),
            Self::Full(grid, rays) => (grid[px] % rays) as usize,
        }
    }
}

// The result still spans a complete chunk on the wire. Accumulate in
// x-major order (including the original RNG order), then fill the unvisited
// margins with single unknown runs while encoding in row-major order.
use super::world_model::{
    ChunkData,
    chunk::{CompactPixel, Pixel},
    encoding::PixelRunner,
};
use std::ops::Range;

pub(super) struct Patch {
    origin: usize,
    width: usize,
    pixels: Vec<CompactPixel>,
}

impl Patch {
    pub(super) fn new(xs: &Range<i32>, ys: &Range<i32>) -> Self {
        Self {
            origin: ys.start as usize * CHUNK_SIZE + xs.start as usize,
            width: xs.len(),
            pixels: vec![CompactPixel::default(); xs.len() * ys.len()],
        }
    }

    pub(super) fn set_pixel(&mut self, px: usize, value: Pixel) {
        let local = px - self.origin;
        let offset = local / CHUNK_SIZE * self.width + local % CHUNK_SIZE;
        self.pixels[offset] = value.to_compact();
    }

    pub(super) fn encode(self) -> ChunkData {
        let mut runner = PixelRunner::new();
        let unknown = CompactPixel::default();
        let mut end = 0;
        for (row, cells) in self.pixels.chunks(self.width.max(1)).enumerate() {
            let start = self.origin + row * CHUNK_SIZE;
            runner.put_span(unknown, start - end);
            for &cell in cells {
                runner.put_pixel(cell);
            }
            end = start + self.width;
        }
        runner.put_span(unknown, CHUNK_SIZE * CHUNK_SIZE - end);
        ChunkData {
            runs: runner.build(),
        }
    }
}

// All ray endpoints and the complete edge chunk must have representable
// signed offsets. Invalid input must not wrap into an unrelated location.
pub(super) fn in_bounds(ex: &super::ExplosionData) -> bool {
    let Ok(r) = i32::try_from(ex.r) else {
        return false;
    };
    r <= i32::MAX - CHUNK_SIZE as i32
        && [ex.x, ex.y]
            .into_iter()
            .all(|v| v.checked_sub(r).is_some() && v.checked_add(r).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_angles_match_all_original_simd_bins_even_at_vector_boundaries() {
        let mut last = 0;
        for r in (1..=CHUNK_SIZE as u64).rev() {
            let rays = get_ray(r);
            if rays == last {
                continue;
            }
            last = rays;
            let limit = r as i32;
            for x in [-128, -47, 0, 1] {
                for y in [-128, 0, 1] {
                    let bins = Angles::new(r, rays, x, y, 0, 0);
                    let original = compute_atans(x, y, rays as f32, 0, 0);
                    for (i, &v) in original.iter().enumerate() {
                        let dx = x + (i % CHUNK_SIZE) as i32;
                        let dy = y + (i / CHUNK_SIZE) as i32;
                        if dx.abs() <= limit && dy.abs() <= limit {
                            assert_eq!(
                                bins.at(i, dx, dy),
                                (v % rays as f32) as usize,
                                "r={r} dx={dx} dy={dy}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn clipped_patch_matches_full_chunk_including_gaps_and_empty_rows() {
        for (x0, x1) in [(0, 0), (0, 1), (0, 128), (2, 87), (57, 128), (127, 128)] {
            for (y0, y1) in [(0, 0), (0, 1), (0, 128), (37, 91), (127, 128)] {
                let mut patch = Patch::new(&(x0..x1), &(y0..y1));
                let mut original = Chunk::default();
                for x in x0..x1 {
                    for y in y0..y1 {
                        let px = y as usize * CHUNK_SIZE + x as usize;
                        if px % 7 != 3 {
                            let pixel = Pixel {
                                flags: super::super::PixelFlags::Normal,
                                material: (px % 19) as u16,
                            };
                            original.set_pixel(px, pixel);
                            patch.set_pixel(px, pixel);
                        }
                    }
                }
                assert_eq!(patch.encode().runs, original.to_chunk_data().runs);
            }
        }
    }

    #[test]
    fn prefer_live_outbound_then_inbound_then_snapshot_until_newer_cut() {
        let (_dir, mut world) = super::super::drill_tests::fixture();
        let c = ChunkCoord(-1, -1);
        let far = ChunkCoord(1, 1);
        let value =
            |grid: &Grid, world: &WorldManager| grid.read(world, c).unwrap().pixel(0).material;
        {
            let grid = Grid::new(-1, -1);
            let one = grid.read(&world, c).unwrap();
            let two = grid.read(&world, c).unwrap();
            assert!(matches!(one, View::Stored(_)));
            assert!(std::ptr::eq(&*one, &*two));
            assert!(matches!(grid.read(&world, far), Some(View::Far(_))));
            assert_eq!(value(&grid, &world), 1);
        }
        world.inbound_model.apply_chunk_data(c, &ChunkData::new(4));
        assert_eq!(value(&Grid::new(-1, -1), &world), 4);
        world.outbound_model.apply_chunk_data(c, &ChunkData::new(9));
        let grid = Grid::new(-1, -1);
        assert!(matches!(grid.read(&world, c), Some(View::Live(_))));
        assert_eq!(value(&grid, &world), 9);
        world.is_storage_recent.insert(c);
        world.chunk_storage.insert(c, ChunkData::new(3));
        assert_eq!(value(&Grid::new(-1, -1), &world), 3);
        world.chunk_storage.remove(&c);
        assert!(Grid::new(-1, -1).read(&world, c).is_none());
    }

    #[test]
    fn invalid_blast_cannot_wrap_or_interrupt_the_next_valid_cast() {
        let (_dir, mut world) = super::super::drill_tests::fixture();
        let shot =
            |x, y, r| super::super::ExplosionData::new(x, y, r, 12, 100_000, true, true, 15, 100);
        world.cut_through_world_explosion(vec![
            shot(i32::MIN, 0, 12),
            shot(0, i32::MAX, 12),
            shot(0, 0, u64::MAX),
            shot(40, 40, 12),
        ]);
        assert_eq!(world.partial.counts(), (0, 0));
        let grid = Grid::new(40, 40);
        let c = grid.read(&world, ChunkCoord(0, 0)).unwrap();
        assert_eq!(c.pixel(40 * CHUNK_SIZE + 40).material, 15);
        assert_eq!(c.pixel(0).material, 1);
    }
}
