//! Single-pass resident terrain and shared patch writer. Both immediate
//! and streamed cuts use the same material predicate and angular table.
use super::blast_grid::{self, Grid};
use super::partial_blast::Blast;
use super::*;
use std::ops::RangeInclusive;

pub(super) struct Delta {
    coord: ChunkCoord,
    data: ChunkData,
    from_live: bool,
    full: bool,
}

pub(super) struct Area {
    ex: ExplosionData,
    xs: RangeInclusive<i32>,
    ys: RangeInclusive<i32>,
}

impl Area {
    pub(super) fn new(ex: ExplosionData) -> Self {
        let span = |v: i32| {
            (v - ex.r as i32).div_euclid(CHUNK_SIZE as i32)
                ..=(v + ex.r as i32).div_euclid(CHUNK_SIZE as i32)
        };
        Self {
            ex,
            xs: span(ex.x),
            ys: span(ex.y),
        }
    }

    pub(super) fn distance(&self, c: ChunkCoord) -> u64 {
        if !self.xs.contains(&c.0) || !self.ys.contains(&c.1) {
            return u64::MAX;
        }
        let offset = |v: i32, tile: i32| {
            let start = tile * CHUNK_SIZE as i32;
            u64::from(v.abs_diff(v.clamp(start, start + (CHUNK_SIZE as i32 - 1))))
        };
        let dx = offset(self.ex.x, c.0);
        let dy = offset(self.ex.y, c.1);
        dx * dx + dy * dy
    }

    pub(super) fn farthest(&self, c: ChunkCoord) -> u64 {
        let extent = |v: i32, tile: i32| {
            let start = tile * CHUNK_SIZE as i32;
            u64::from(
                v.abs_diff(start)
                    .max(v.abs_diff(start + (CHUNK_SIZE as i32 - 1))),
            )
        };
        let dx = extent(self.ex.x, c.0);
        let dy = extent(self.ex.y, c.1);
        dx * dx + dy * dy
    }

    pub(super) fn contains(&self, c: ChunkCoord) -> bool {
        self.distance(c) <= self.ex.r * self.ex.r
    }

    pub(super) fn tiles(&self) -> impl Iterator<Item = ChunkCoord> + '_ {
        self.xs
            .clone()
            .flat_map(|x| self.ys.clone().map(move |y| ChunkCoord(x, y)))
            .filter(|&c| self.contains(c))
    }

    pub(super) fn loaded(&self, world: &WorldManager) -> Vec<ChunkCoord> {
        // A modded spell can have a very large radius. Never allocate or
        // enumerate all the chunks in that disc if only a few exist.
        let span =
            |range: &RangeInclusive<i32>| u64::from(range.start().abs_diff(*range.end())) + 1;
        let area = span(&self.xs) * span(&self.ys);
        if area > world.chunk_storage.len() as u64 + 9 {
            world
                .chunk_storage
                .keys()
                .copied()
                .filter(|&c| self.contains(c))
                .collect()
        } else {
            self.tiles()
                .filter(|c| world.chunk_storage.contains_key(c))
                .collect()
        }
    }
}

impl WorldManager {
    fn cast(&self, ex: ExplosionData) -> (Vec<Delta>, Option<Blast>) {
        if ex.r == 0 || !blast_grid::in_bounds(&ex) {
            return (Vec::new(), None);
        }
        let area = Area::new(ex);
        let grid = Grid::new(ex.x, ex.y);
        if self.nice_terraforming
            && (ex.r > CHUNK_SIZE as u64
                || area.tiles().any(|c| !self.chunk_storage.contains_key(&c)))
        {
            return Blast::begin(self, ex, area, &grid);
        }
        let rays = get_ray(ex.r);
        let reached: Vec<_> = (0..rays)
            .into_par_iter()
            .map(|n| self.loaded_ray(&grid, ex, n, rays))
            .collect();
        let limit = *reached.iter().max().unwrap_or(&0);
        let cuts = area
            .loaded(self)
            .into_par_iter()
            .filter(|&c| area.distance(c) <= limit)
            .filter_map(|coord| self.paint(&grid, ex, coord, &reached, &[]).0)
            .collect();
        (cuts, None)
    }

    // Fast resident path. When delayed terraforming is disabled we stop
    // at unavailable pixels and never schedule a later edit.
    fn loaded_ray(&self, grid: &Grid, ex: ExplosionData, index: u64, rays: u64) -> u64 {
        if ex.ray == 0 {
            return 0;
        }
        let theta = (TAU / rays as f32) * (index as f32 + 0.5);
        let vx = (ex.r as f64 * theta.cos() as f64) as i32;
        let vy = (ex.r as f64 * theta.sin() as f64) as i32;
        let mult = (((theta + TAU / 8.0) % (TAU / 4.0)) - TAU / 8.0)
            .cos()
            .recip();
        let (dx, dy) = (vx.abs(), vy.abs());
        let mut err = if dx > dy { dx } else { -dy } / 2;
        let size = CHUNK_SIZE as i32;
        let coord = |x: i32, y: i32| ChunkCoord(x.div_euclid(size), y.div_euclid(size));
        let mut last = coord(ex.x, ex.y);
        let Some(mut tile) = grid.read(self, last) else {
            return 0;
        };
        let mut left = ex.ray;
        let mut reach = 0;
        let (mut u, mut v) = (0, 0);
        let distance =
            |x: i32, y: i32| (i64::from(x) * i64::from(x) + i64::from(y) * i64::from(y)) as u64;
        while u != vx || v != vy {
            let (x, y) = (ex.x + u, ex.y + v);
            let here = coord(x, y);
            if here != last {
                let Some(next) = grid.read(self, here) else {
                    return reach;
                };
                last = here;
                tile = next;
            }
            let px = y.rem_euclid(size) as usize * CHUNK_SIZE + x.rem_euclid(size) as usize;
            if let Some(stats) = self.materials.get(&tile.pixel(px).material) {
                let cost = (stats.1 as f64 * mult as f64) as u64;
                if stats.0 > ex.d || left < cost {
                    return reach;
                }
                left -= cost;
            }
            reach = distance(u, v);
            let e = err;
            if e > -dx {
                err -= dy;
                u += vx.signum();
            }
            if e < dy {
                err += dx;
                v += vy.signum();
            }
        }
        distance(u, v)
    }

    pub(super) fn has_pending_blast(&self, coord: ChunkCoord) -> bool {
        self.partial.contains(coord)
    }

    pub(super) fn apply_blast_delta(&mut self, change: Delta) {
        let Delta {
            coord,
            data,
            from_live,
            full,
        } = change;
        self.map.changed(coord);
        if full {
            self.chunk_storage.insert(coord, data);
        } else if let Some(chunk) = self.chunk_storage.get_mut(&coord) {
            chunk.apply_delta(data);
        }
        if from_live {
            self.is_storage_recent.insert(coord);
        }
    }

    pub(crate) fn cut_through_world_explosion(&mut self, exp: Vec<ExplosionData>) {
        // Keep the original flush contract: all rays in this group sample
        // the same world, then the writes are applied in cast order.
        let results: Vec<_> = exp.into_par_iter().map(|ex| self.cast(ex)).collect();
        self.partial.begin_flush();
        for (changes, pending) in results {
            for change in changes {
                self.apply_blast_delta(change);
            }
            if let Some(work) = pending {
                self.partial.insert(work);
            }
        }
    }

    // A bit covers 32 consecutive angular bins (at most 2048 rays). When
    // the frontier later advances, skip a tile only when its EXACT set of
    // observed groups and the advanced groups are disjoint.
    pub(super) fn paint(
        &self,
        grid: &Grid,
        ex: ExplosionData,
        coord: ChunkCoord,
        reached: &[u64],
        previous: &[u64],
    ) -> (Option<Delta>, u64) {
        let Some(chunk) = grid.read(self, coord) else {
            return (None, u64::MAX);
        };
        let from_live = matches!(&chunk, blast_grid::View::Live(_));
        let ExplosionData {
            x,
            y,
            r,
            d,
            hole,
            liquid,
            mat,
            prob,
            ..
        } = ex;
        let sx = coord.0 * CHUNK_SIZE as i32;
        let sy = coord.1 * CHUNK_SIZE as i32;
        let xs = cut_span(sx, x, x, r as i32);
        let ys = cut_span(sy, y, y, r as i32);
        let mut delta = blast_grid::Patch::new(&xs, &ys);
        let mut count = 0;
        let mut mask = 0;
        let mut rng = rng();
        let air = Pixel {
            flags: PixelFlags::Normal,
            material: 0,
        };
        let bins = blast_grid::Angles::new(r, reached.len() as u64, sx, sy, x, y);
        for col in xs {
            let dx = sx + col - x;
            let xx = i64::from(dx) * i64::from(dx);
            for row in ys.clone() {
                let dy = sy + row - y;
                let px = row as usize * CHUNK_SIZE + col as usize;
                let bin = bins.at(px, dx, dy);
                let dist = (xx + i64::from(dy) * i64::from(dy)) as u64;
                if dist > reached[bin] {
                    // Only directions that can still expose new pixels need
                    // to participate when more distant tiles become available.
                    mask |= 1u64 << (bin / 32);
                    continue;
                }
                if previous.get(bin).is_some_and(|&old| dist <= old) {
                    continue;
                }
                if let Some((dur, _, cell, _)) = self.materials.get(&chunk.pixel(px).material)
                    && (*dur > d || !cell.can_remove(hole, liquid))
                {
                    continue;
                }
                let make = prob != 0 && (prob >= 100 || rng.random_bool(prob as f64 / 100.0));
                delta.set_pixel(px, if make { mat } else { air });
                count += 1;
            }
        }
        let change = (count != 0).then(|| Delta {
            coord,
            data: delta.encode(),
            from_live,
            full: count == CHUNK_SIZE * CHUNK_SIZE,
        });
        (change, mask)
    }
}
