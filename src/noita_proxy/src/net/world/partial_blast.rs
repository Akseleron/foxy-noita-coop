//! A pending blast stores only its reached cells, its cursors on the rays
//! and material runs observed beyond gaps. No edits to cells already seen.
use super::blast::{Area, Delta};
use super::blast_grid::Grid;
use super::blast_ray::Ray;
use super::{CHUNK_SIZE, ChunkCoord, ExplosionData, FxHashMap, FxHashSet, WorldManager, get_ray};

#[derive(Default)]
pub(super) struct Pending {
    next: u64,
    batch: u64,
    waiting: FxHashMap<ChunkCoord, Vec<u64>>,
    // Large blasts use a sparse spatial test. Never expand a modded
    // radius into a list of millions of missing terrain coordinates.
    wide: FxHashSet<u64>,
    work: FxHashMap<u64, Blast>,
}

pub(super) struct Blast {
    ex: ExplosionData,
    area: Area,
    batch: u64,
    seen: FxHashMap<ChunkCoord, u64>,
    rays: Vec<Ray>,
    reached: Vec<u64>,
    max_squared: u64,
}

impl Pending {
    pub(super) fn begin_flush(&mut self) {
        self.batch += 1;
    }

    pub(super) fn insert(&mut self, mut work: Blast) {
        let id = self.next;
        self.next += 1;
        work.batch = self.batch;
        if work.small() {
            for c in work.area.tiles().filter(|&c| work.needs(c)) {
                self.waiting.entry(c).or_default().push(id);
            }
        } else {
            self.wide.insert(id);
        }
        self.work.insert(id, work);
    }

    pub(super) fn contains(&self, coord: ChunkCoord) -> bool {
        self.waiting.contains_key(&coord) || self.wide.iter().any(|id| self.work[id].needs(coord))
    }

    fn take(&mut self, coord: ChunkCoord) -> Vec<u64> {
        let mut ids = self.waiting.remove(&coord).unwrap_or_default();
        if !self.wide.is_empty() {
            ids.extend(
                self.wide
                    .iter()
                    .copied()
                    .filter(|id| self.work[id].needs(coord)),
            );
            ids.sort_unstable();
        }
        ids
    }

    fn retire(&mut self, id: u64, work: Blast) {
        if self.wide.remove(&id) {
            return;
        }
        // Hitting a wall may have made other missing tiles unreachable.
        for c in work.area.tiles().filter(|c| !work.seen.contains_key(c)) {
            if let Some(ids) = self.waiting.get_mut(&c) {
                ids.retain(|other| *other != id);
                if ids.is_empty() {
                    self.waiting.remove(&c);
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn counts(&self) -> (usize, usize) {
        (self.waiting.len() + self.wide.len(), self.work.len())
    }
}

impl Blast {
    pub(super) fn begin(
        world: &WorldManager,
        ex: ExplosionData,
        area: Area,
        grid: &Grid,
    ) -> (Vec<Delta>, Option<Self>) {
        let mut coords = area.loaded(world);
        // Near to far is an optimization only. Tests load in reverse too.
        coords.sort_unstable_by_key(|&c| area.distance(c));
        let mut work = Self {
            ex,
            area,
            batch: 0,
            seen: FxHashMap::default(),
            rays: Vec::new(),
            reached: Vec::new(),
            max_squared: ex.r * ex.r,
        };
        for coord in coords {
            work.observe(world, grid, coord);
        }
        let changes = work.paint(world, grid, None, &[]);
        let pending = work.unfinished();
        (changes, pending.then_some(work))
    }

    fn small(&self) -> bool {
        self.ex.r <= CHUNK_SIZE as u64
    }

    fn needs(&self, coord: ChunkCoord) -> bool {
        !self.seen.contains_key(&coord) && self.area.distance(coord) <= self.max_squared
    }

    fn unfinished(&mut self) -> bool {
        if self.rays.is_empty() || self.rays.iter().any(|ray| !ray.complete()) {
            return true;
        }
        // All rays ended. A corner tile with no sample on the central
        // line can still contain cells in the final angular sector.
        self.max_squared = self.reached.iter().copied().max().unwrap_or(0);
        let clipped = Area::new(ExplosionData {
            r: (self.max_squared.isqrt() + 1).min(self.ex.r),
            ..self.ex
        });
        clipped.tiles().any(|coord| self.needs(coord))
    }

    fn observe(&mut self, world: &WorldManager, grid: &Grid, coord: ChunkCoord) {
        let Some(source) = grid.read(world, coord) else {
            return;
        };
        if self.rays.is_empty() {
            let count = get_ray(self.ex.r);
            self.rays = (0..count).map(|i| Ray::new(self.ex, i, count)).collect();
            self.reached = vec![0; count as usize];
        }
        self.seen.insert(coord, u64::MAX);
        for (ray, reached) in self.rays.iter_mut().zip(&mut self.reached) {
            ray.load(world, self.ex, coord, &source, reached);
        }
    }

    fn paint(
        &mut self,
        world: &WorldManager,
        grid: &Grid,
        fresh: Option<ChunkCoord>,
        previous: &[u64],
    ) -> Vec<Delta> {
        let mut changed = 0_u64;
        let mut farthest = 0;
        let mut before = u64::MAX;
        let mut after = 0;
        for (i, &r) in self.reached.iter().enumerate() {
            if let Some(&old) = previous.get(i)
                && r > old
            {
                changed |= 1 << (i / 32);
                before = before.min(old);
                after = after.max(r);
            }
            farthest = farthest.max(r);
        }
        let mut changes = Vec::new();
        for (&coord, mask) in &mut self.seen {
            let new = previous.is_empty() || fresh == Some(coord);
            if new {
                if self.area.distance(coord) > farthest {
                    continue;
                }
            } else if changed & *mask == 0
                || self.area.distance(coord) > after
                || self.area.farthest(coord) <= before
            {
                // A resumed ray can only change a cell in (old, new].
                continue;
            }
            let old = if new { &[][..] } else { previous };
            let (change, groups) = world.paint(grid, self.ex, coord, &self.reached, old);
            *mask = groups;
            if let Some(change) = change {
                changes.push(change);
            }
        }
        changes
    }
}

impl WorldManager {
    pub(crate) fn cut_through_world_explosion_chunk(&mut self, coord: ChunkCoord) {
        if !self.chunk_storage.contains_key(&coord) {
            return;
        }
        let mut batch = None;
        let mut changes = Vec::new();
        for id in self.partial.take(coord) {
            let mut work = self.partial.work.remove(&id).expect("pending blast");
            if batch != Some(work.batch) {
                for change in changes.drain(..) {
                    self.apply_blast_delta(change);
                }
                batch = Some(work.batch);
            }
            let grid = Grid::new(work.ex.x, work.ex.y);
            let previous = work.reached.clone();
            work.observe(self, &grid, coord);
            changes.extend(work.paint(self, &grid, Some(coord), &previous));
            if work.unfinished() {
                self.partial.work.insert(id, work);
            } else {
                self.partial.retire(id, work);
            }
        }
        for change in changes {
            self.apply_blast_delta(change);
        }
    }
}
