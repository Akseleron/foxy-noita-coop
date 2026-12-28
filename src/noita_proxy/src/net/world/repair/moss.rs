//! Use the local CellFactory order already sent for the material digest.
//! Numeric IDs vary by installation. Never infer them from a colour.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Surface {
    moss: u16,
    rock: u16,
}

impl Surface {
    fn parse(mut names: &[u8]) -> Option<Self> {
        let (mut moss, mut rock) = (None, None);
        let mut id = 0u16;
        while !names.is_empty() {
            if id >= Pixel::MAX_MATERIAL {
                return None;
            }
            let colon = names.iter().take(6).position(|v| *v == b':')?;
            let digits = &names[..colon];
            if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let len = std::str::from_utf8(digits).ok()?.parse::<usize>().ok()?;
            let (name, rest) = names[colon + 1..].split_at_checked(len)?;
            if name.is_empty() || (id == 0) != (name == b"air") {
                return None;
            }
            match name {
                b"moss" if moss.replace(id).is_some() => return None,
                b"rock_static" if rock.replace(id).is_some() => return None,
                _ => {}
            }
            id += 1;
            names = rest;
        }
        Some(Self {
            moss: moss?,
            rock: rock?,
        })
    }
}

impl WorldManager {
    pub(in crate::net) fn material_order(&mut self, names: &[u8]) {
        let previous = self.checks.surface;
        self.checks.surface = Surface::parse(names);
        if previous != self.checks.surface {
            self.checks.views.clear();
            self.checks.candidates.clear();
        }
        tracing::trace!(target:"foxy_terrain","local surface types available={}", self.checks.surface.is_some());
    }
}

// A few individual cells, not a way to synchronise bulk powder. The lease
// covers the existing 12 s cooldown after a higher-priority stone repair.
pub(super) const LIMIT_PER_CHUNK: usize = 16;
const LIFETIME: Duration = Duration::from_secs(22);

pub(super) struct Growth {
    at: u16,
    anchor: u16,
    target: CompactPixel,
    mobile: bool,
    fresh_cut: bool,
    new: bool,
    until: Instant,
}

impl Growth {
    fn eligible(&self) -> bool {
        // Powder inside an already witnessed stone gap can settle before
        // the next sample. The preceding missing-rock observation is the
        // extra proof in this case. Clearing a sleeping sprout needs a
        // recent ordered cut and the subsequent local observation of air.
        self.mobile || self.fresh_cut || self.target != air()
    }

    pub(super) fn untouched(&self, chunk: &Chunk) -> bool {
        let i = usize::from(self.at);
        !chunk.changed(i) && self.same_surroundings(chunk)
    }
    fn same_surroundings(&self, chunk: &Chunk) -> bool {
        let i = usize::from(self.at);
        !chunk.changed(i - CHUNK_SIZE)
            && !chunk.changed(i + CHUNK_SIZE)
            && !chunk.changed(usize::from(self.anchor))
    }
    pub(super) fn after_write(&mut self, local: &Chunk) -> bool {
        if self.new {
            self.new = false;
            return local.changed(usize::from(self.at)) && self.same_surroundings(local);
        }
        self.untouched(local)
    }
    pub(super) fn valid(
        &self,
        now: Instant,
        types: Option<Surface>,
        local: &Chunk,
        owner: &Chunk,
        body: &Body,
    ) -> bool {
        let i = usize::from(self.at);
        now < self.until
            && !self.new
            && !body.close(i)
            && types.is_some_and(|s| {
                local.pixel(i).material == s.moss
                    && owner.compact_pixel(i) == self.target
                    && s.anchor(i, local, owner) == Some(self.anchor)
            })
    }
}

impl Surface {
    fn sprout(self) -> CompactPixel {
        Pixel {
            material: self.moss,
            flags: PixelFlags::Normal,
        }
        .to_compact()
    }
    pub(super) fn absent(self, i: usize, local: &Chunk, owner: &Chunk) -> bool {
        // Only restore one layer over known identical solid support, into
        // a genuinely empty cell. Do not copy a pile or unsupported powder.
        owner.compact_pixel(i) == self.sprout()
            && i >= CHUNK_SIZE
            && i < CHUNK_SIZE * (CHUNK_SIZE - 1)
            && !owner.changed(i)
            && self.anchor(i, local, owner).is_some()
    }
    fn rock(self) -> CompactPixel {
        Pixel {
            material: self.rock,
            flags: PixelFlags::Fluid,
        }
        .to_compact()
    }

    // One layer only. A lip may be anchored at the side of a cavity
    // instead of the floor. Never wrap between rows or across a chunk.
    pub(super) fn anchor(self, i: usize, local: &Chunk, owner: &Chunk) -> Option<u16> {
        let same = |j, pixel| owner.compact_pixel(j) == pixel && local.compact_pixel(j) == pixel;
        if !same(i - CHUNK_SIZE, air()) {
            return None;
        }
        let below = i + CHUNK_SIZE;
        if same(below, self.rock()) {
            return Some(below as u16);
        }
        if !same(below, air()) {
            return None;
        }
        [i - 1, i + 1]
            .into_iter()
            .find(|j| *j / CHUNK_SIZE == i / CHUNK_SIZE && same(*j, self.rock()))
            .map(|j| j as u16)
    }
}

impl WorldManager {
    pub(super) fn surface_types(&self) -> Option<Surface> {
        let types = self.checks.surface?;
        (matches!(
            self.materials.get(&types.moss),
            Some((_, _, CellType::Liquid(LiquidType::Sand), _))
        ) && matches!(
            self.materials.get(&types.rock),
            Some((_, _, CellType::Liquid(LiquidType::Static), _))
        ))
        .then_some(types)
    }

    /// Observe a single new sprout in shared air or an already recorded
    /// gap, only on an unambiguous full sample. A moss pixel in a
    /// snapshot, at an unknown boundary or beneath the player is ineligible.
    pub(in crate::net::world) fn surface_changes(
        &mut self,
        updates: &[NoitaWorldUpdate],
        priority: u8,
        now: Instant,
    ) {
        if priority > 1 || self.checks.views.is_empty() || updates.is_empty() {
            return;
        }
        let Some(types) = self.surface_types() else {
            return;
        };
        let side = CHUNK_SIZE as i32;
        if updates.iter().any(|u| {
            let h = u.header;
            h.x % side != 0
                || h.y % side != 0
                || i32::from(h.w) + 1 != side
                || i32::from(h.h) + 1 != side
        }) {
            return;
        }
        for update in updates {
            let h = update.header;
            let chunk = ChunkCoord(h.x / side, h.y / side);
            let Some(view) = self.checks.views.get(&chunk) else {
                continue;
            };
            if !view.recent(now)
                || self.listening_to(chunk) != Some(view.owner)
                || updates
                    .iter()
                    .filter(|u| u.header.x == h.x && u.header.y == h.y)
                    .count()
                    != 1
            {
                continue;
            }
            let (Some(local), Some(owner), Some(body)) = (
                self.outbound_model.chunk(chunk),
                self.inbound_model.chunk(chunk),
                self.nearby_body(chunk, now),
            ) else {
                continue;
            };
            let Some(view) = self.checks.views.get_mut(&chunk) else {
                continue;
            };
            let mut start = 0usize;
            for run in &update.runs {
                let i = start;
                start = start.saturating_add(run.length as usize);
                if start > CHUNK_SIZE * CHUNK_SIZE {
                    break;
                }
                if run.length != 1
                    || run.data.material != types.moss
                    || run.data.flags > 1
                    || i < CHUNK_SIZE
                    || i >= CHUNK_SIZE * (CHUNK_SIZE - 1)
                    || body.close(i)
                    || owner.changed(i)
                    || owner.changed(i - CHUNK_SIZE)
                    || owner.changed(i + CHUNK_SIZE)
                {
                    continue;
                }
                let previous = local.pixel(i);
                let mobile = run.data.flags == 0;
                if previous.material == types.moss {
                    // A real sprout sleeps and wakes. A full single write
                    // that changes just its flag keeps the original lease.
                    // Merely changing the flag never extends its lifetime.
                    if (previous.flags == PixelFlags::Normal) != mobile
                        && let Some(g) = view.growth.iter_mut().find(|g| usize::from(g.at) == i)
                    {
                        g.mobile |= mobile;
                        g.new = true;
                    }
                    continue;
                }
                if view.growth.len() >= LIMIT_PER_CHUNK || local.compact_pixel(i) != air() {
                    continue;
                }
                let Some(anchor) = types.anchor(i, local, owner) else {
                    continue;
                };
                if owner.changed(usize::from(anchor)) {
                    continue;
                }
                let target = owner.compact_pixel(i);
                // The guest may overcut a cell and grow moss inside that
                // exact gap before the normal stone probe can finish. No
                // permission to replace existing moss with arbitrary stone.
                if target != air()
                    && !(target == types.rock()
                        && usize::from(anchor) == i + CHUNK_SIZE
                        && self.checks.candidates.get(&chunk).is_some_and(|c| {
                            c.owner == view.owner
                                && !c.moss
                                && now < c.until
                                && c.mask.contains(&(i as u16, target))
                        }))
                {
                    continue;
                }
                let fresh_cut = target == air() && view.shared_opening(i as u16, types.rock(), now);
                tracing::trace!(target:"foxy_terrain","observed sprout {} {} at={} anchor={} mobile={} fill={} cut={}",
                    chunk.0, chunk.1, i, anchor, mobile, target != air(), fresh_cut);
                view.growth.push(Growth {
                    at: i as u16,
                    anchor,
                    target,
                    mobile,
                    fresh_cut,
                    new: true,
                    until: now + LIFETIME,
                });
            }
        }
    }
}

impl cuts::View {
    pub(super) fn saw_new_growth(&self) -> bool {
        self.growth.iter().any(Growth::eligible)
    }

    pub(super) fn append_growth(&self, mask: &mut Mask) {
        let space = LIMIT_PER_CHUNK.saturating_sub(mask.len());
        mask.extend(
            self.growth
                .iter()
                .filter(|g| g.eligible())
                .take(space)
                .map(|g| (g.at, g.target)),
        );
    }

    pub(super) fn consumed_growth(&mut self, mask: &Mask, now: Instant) {
        self.growth
            .retain(|g| !mask.iter().any(|&(at, _)| at == g.at));
        self.next_growth = Some(now + COOLDOWN);
    }
}
