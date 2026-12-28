//! Exact continuation for a Bresenham ray that spans several chunks.
//! A tile can arrive before the one nearer to the origin. Keep only the
//! original material runs on its ray, until the gap closes. Every observed
//! cell is charged once, even if another projectile later erases that tile.
use super::world_model::encoding::{PixelRun, PixelRunner};
use super::{CHUNK_SIZE, Chunk, ChunkCoord, ExplosionData, TAU, WorldManager};
use std::ops::Range;

struct Piece {
    start: u32,
    samples: Vec<PixelRun<u16>>,
}

pub(super) struct Ray {
    delta: (i32, i32),
    scale: f32,
    next: u32,
    fuel: u64,
    // Furthest first, so closing the next gap only needs pop().
    pending: Vec<Piece>,
}

impl Ray {
    pub(super) fn new(ex: ExplosionData, index: u64, rays: u64) -> Self {
        let theta = (TAU / rays as f32) * (index as f32 + 0.5);
        let x = (ex.r as f64 * theta.cos() as f64) as i32;
        let y = (ex.r as f64 * theta.sin() as f64) as i32;
        let scale = (((theta + TAU / 8.0) % (TAU / 4.0)) - TAU / 8.0)
            .cos()
            .recip();
        let mut ray = Self {
            delta: (x, y),
            scale,
            next: 0,
            fuel: ex.ray,
            pending: Vec::new(),
        };
        if ex.ray == 0 {
            ray.next = ray.len();
        }
        ray
    }

    fn len(&self) -> u32 {
        self.delta.0.unsigned_abs().max(self.delta.1.unsigned_abs())
    }

    pub(super) fn complete(&self) -> bool {
        self.next == self.len()
    }

    // Both axes have the closed form below. Exact half-way points round
    // towards the previous cell, as in the original strict > and < steps.
    fn offset(&self, k: u32) -> (i32, i32) {
        let n = self.len() as i64;
        let step = |d: i32| {
            let v = (i64::from(k) * i64::from(d.abs()) + (n - 1) / 2) / n;
            d.signum() * v as i32
        };
        (step(self.delta.0), step(self.delta.1))
    }

    fn distance(&self, k: u32) -> u64 {
        let (x, y) = self.offset(k);
        (i64::from(x) * i64::from(x) + i64::from(y) * i64::from(y)) as u64
    }

    // Invert the integer step equation once per axis. The result excludes
    // the final endpoint: it contributes reach, but consumes no energy.
    fn intersection(&self, x: i32, y: i32, coord: ChunkCoord) -> Range<u32> {
        let n = i64::from(self.len());
        let mut steps = 0..n;
        for (center, chunk, delta) in [(x, coord.0, self.delta.0), (y, coord.1, self.delta.1)] {
            let lo = i64::from(chunk) * CHUNK_SIZE as i64 - i64::from(center);
            let hi = lo + CHUNK_SIZE as i64;
            let (lo, hi) = if delta < 0 {
                (1 - hi, 1 - lo)
            } else {
                (lo, hi)
            };
            if delta == 0 {
                if !(lo..hi).contains(&0) {
                    return 0..0;
                }
                continue;
            }
            let scale = i64::from(delta.abs());
            let first = |v: i64| {
                if v <= 0 {
                    return 0;
                }
                if v > scale {
                    return n;
                }
                ((v * n - (n - 1) / 2 + scale - 1) / scale).clamp(0, n)
            };
            steps.start = steps.start.max(first(lo));
            steps.end = steps.end.min(first(hi));
        }
        steps.start as u32..steps.end as u32
    }

    fn charge(&mut self, world: &WorldManager, ex: ExplosionData, id: u16, reached: &mut u64) {
        if let Some(stats) = world.materials.get(&id) {
            let cost = (stats.1 as f64 * self.scale as f64) as u64;
            if stats.0 > ex.d || self.fuel < cost {
                self.next = self.len();
                self.pending.clear();
                return;
            }
            self.fuel -= cost;
        }
        self.next += 1;
        *reached = self.distance(if self.complete() {
            self.next
        } else {
            self.next - 1
        });
    }

    pub(super) fn load(
        &mut self,
        world: &WorldManager,
        ex: ExplosionData,
        coord: ChunkCoord,
        source: &Chunk,
        reached: &mut u64,
    ) {
        if self.complete() {
            return;
        }
        let range = self.intersection(ex.x, ex.y, coord);
        if range.is_empty() {
            return;
        }
        debug_assert!(range.start >= self.next);
        let sample = |ray: &Self, k| {
            let (dx, dy) = ray.offset(k);
            let x = (ex.x + dx).rem_euclid(CHUNK_SIZE as i32) as usize;
            let y = (ex.y + dy).rem_euclid(CHUNK_SIZE as i32) as usize;
            source.pixel(y * CHUNK_SIZE + x).material
        };
        if range.start > self.next {
            let start = range.start;
            let mut runner = PixelRunner::new();
            for k in range {
                runner.put_pixel(sample(self, k));
            }
            let index = self.pending.partition_point(|p| p.start > start);
            self.pending.insert(
                index,
                Piece {
                    start,
                    samples: runner.build(),
                },
            );
            return;
        }
        for k in range {
            self.charge(world, ex, sample(self, k), reached);
            if self.complete() {
                return;
            }
        }
        while self.pending.last().is_some_and(|p| p.start == self.next) {
            for run in self.pending.pop().unwrap().samples {
                for _ in 0..run.length {
                    self.charge(world, ex, run.data, reached);
                    if self.complete() {
                        return;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inverse_matches_original_steps_all_octants_ties_and_boundaries() {
        for (x, y) in [(-128, 127), (-1, -1), (0, 0), (57, 26)] {
            for a in -40_i32..=40 {
                for b in -40_i32..=40 {
                    let ray = Ray {
                        delta: (a, b),
                        scale: 1.,
                        next: 0,
                        fuel: 100,
                        pending: Vec::new(),
                    };
                    let (dx, dy) = (a.abs(), b.abs());
                    let (mut u, mut v) = (0, 0);
                    let mut err = if dx > dy { dx } else { -dy } / 2;
                    let mut total = 0;
                    let mut current = None;
                    for k in 0..ray.len() {
                        assert_eq!(ray.offset(k), (u, v), "dx={a} dy={b} k={k}");
                        let coord = ChunkCoord(
                            (x + u).div_euclid(CHUNK_SIZE as i32),
                            (y + v).div_euclid(CHUNK_SIZE as i32),
                        );
                        if current != Some(coord) {
                            let visits = ray.intersection(x, y, coord);
                            assert_eq!(visits.start, k);
                            total += visits.len();
                            current = Some(coord);
                        }
                        let e = err;
                        if e > -dx {
                            err -= dy;
                            u += a.signum();
                        }
                        if e < dy {
                            err += dx;
                            v += b.signum();
                        }
                    }
                    assert_eq!(total, ray.len() as usize);
                    assert_eq!((u, v), (a, b));
                }
            }
        }
    }
}
