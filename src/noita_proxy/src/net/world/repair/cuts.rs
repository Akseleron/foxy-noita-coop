//! Evidence for a *single* retry of an already delivered owner removal.
//! Air in a snapshot is never evidence. The listener must still see exactly
//! the original solid, continuously since the observed solid -> air delta.
use super::*;

const CAP: usize = 64;
const FRESH: Duration = Duration::from_secs(2);
const LIFETIME: Duration = Duration::from_secs(9);

#[derive(Clone, Copy)]
struct Cut {
    at: u16,
    before: CompactPixel,
    expires: Instant,
}

// An acknowledged removal cannot authorize another removal by itself.
// It can show that a new sprout was inside the owner's fresh cut.
struct Opening {
    cut: Cut,
    seen: bool,
}

pub(super) struct View {
    pub(super) owner: OmniPeerId,
    read: Instant,
    pending: Vec<Cut>,
    opened: Vec<Opening>,
    pub(super) growth: Vec<moss::Growth>,
    pub(super) next_growth: Option<Instant>,
    pub(super) next_solid: Option<Instant>,
}

impl View {
    pub(super) fn recent(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.read) <= FRESH
    }

    pub(super) fn shared_opening(&self, at: u16, rock: CompactPixel, now: Instant) -> bool {
        self.opened
            .iter()
            .any(|o| o.seen && o.cut.at == at && o.cut.before == rock && now < o.cut.expires)
    }

    pub(super) fn append_pending(&self, mask: &mut Mask, owner: &Chunk) {
        for cut in &self.pending {
            // The first write is still being prepared. Do not start a
            // probe before the ordinary update leaves the inbound model.
            if !owner.changed(usize::from(cut.at)) {
                mask.push((cut.at, air()));
            }
        }
    }

    pub(super) fn consumed(&mut self) {
        self.pending.clear();
    }
}

impl WorldManager {
    // Even a partial observation can disprove continuity. Check before the
    // batch's change bits are reset, including changes reverted in that End.
    pub(in crate::net::world) fn local_cut_changes(&mut self, chunk: ChunkCoord) {
        if let Some(view) = self.checks.views.get_mut(&chunk)
            && (!view.pending.is_empty() || !view.growth.is_empty() || !view.opened.is_empty())
            && let Some(local) = self.outbound_model.chunk(chunk)
        {
            view.opened
                .retain(|o| !local.changed(usize::from(o.cut.at)));
            view.pending.retain(|cut| {
                let i = usize::from(cut.at);
                if !local.changed(i) {
                    return true;
                }
                if self.checks.surface.is_some()
                    && local.compact_pixel(i) == air()
                    && view.opened.len() < CAP
                {
                    view.opened.push(Opening {
                        cut: *cut,
                        seen: false,
                    });
                }
                false
            });
            view.growth.retain_mut(|g| g.after_write(local));
        }
    }

    pub(super) fn observe_view(&mut self, chunk: ChunkCoord, source: OmniPeerId, now: Instant) {
        let Some(body) = self.nearby_body(chunk, now) else {
            self.checks.views.remove(&chunk);
            return;
        };
        let (Some(local), Some(owner)) = (
            self.outbound_model.chunk(chunk),
            self.inbound_model.chunk(chunk),
        ) else {
            self.checks.views.remove(&chunk);
            return;
        };
        let surface = self.surface_types();
        let views = &mut self.checks.views;
        if views.len() >= LIMIT && !views.contains_key(&chunk) {
            return;
        }
        let view = views.entry(chunk).or_insert_with(|| View {
            owner: source,
            read: now,
            pending: Vec::new(),
            opened: Vec::new(),
            growth: Vec::new(),
            next_growth: None,
            next_solid: None,
        });
        if view.owner != source || !view.recent(now) {
            view.pending.clear();
            view.opened.clear();
            view.growth.clear();
            view.next_growth = None;
            view.next_solid = None;
        }
        view.opened.retain_mut(|o| {
            let i = usize::from(o.cut.at);
            o.seen = now < o.cut.expires
                && !body.close(i)
                && local.compact_pixel(i) == air()
                && owner.compact_pixel(i) == air();
            o.seen
        });
        view.growth
            .retain(|growth| growth.valid(now, surface, local, owner, &body));
        view.owner = source;
        view.read = now;
        view.pending.retain(|cut| {
            let i = usize::from(cut.at);
            now < cut.expires
                && owner.compact_pixel(i) == air()
                && local.compact_pixel(i) == cut.before
                && is_static(local.pixel(i), &self.materials)
                && !body.close(i)
        });
    }

    /// Called only from the two ordered paths after source validation.
    pub(in crate::net::world) fn owner_delta(
        &mut self,
        source: OmniPeerId,
        delta: &ChunkDelta,
        priority: u8,
    ) {
        let chunk = delta.chunk_coord;
        if priority > 1 {
            self.checks.views.remove(&chunk);
        }
        if !delta.has_pixels() {
            return;
        }
        if !self.checks.views.contains_key(&chunk) {
            self.inbound_model.apply_chunk_delta(delta);
        } else {
            let now = Instant::now();
            let active = self.listening_to(chunk) == Some(source);
            let body = self.nearby_body(chunk, now);
            let view = self
                .checks
                .views
                .get_mut(&chunk)
                .filter(|v| active && v.owner == source && v.recent(now));
            if let (Some(view), Some(body), Some(local)) =
                (view, body, self.outbound_model.chunk(chunk))
            {
                let pending = &mut view.pending;
                self.inbound_model
                    .apply_observed_delta(delta, |prior, span, value| {
                        if value != air() || pending.len() >= CAP {
                            return;
                        }
                        for i in span {
                            let before = prior.compact_pixel(i);
                            if before == air()
                                || before != local.compact_pixel(i)
                                || prior.changed(i)
                                || !is_static(prior.pixel(i), &self.materials)
                                || body.close(i)
                            {
                                continue;
                            }
                            pending.push(Cut {
                                at: i as u16,
                                before,
                                expires: now + LIFETIME,
                            });
                            if pending.len() == CAP {
                                break;
                            }
                        }
                    });
                // A subsequent owner replacement cancels a previous cut
                // immediately, even when both arrived between local reads.
                if (!pending.is_empty() || !view.growth.is_empty() || !view.opened.is_empty())
                    && let Some(owner) = self.inbound_model.chunk(chunk)
                {
                    pending.retain(|cut| owner.compact_pixel(usize::from(cut.at)) == air());
                    view.opened
                        .retain(|o| !owner.changed(usize::from(o.cut.at)));
                    view.growth.retain(|g| g.untouched(owner));
                }
            } else {
                self.checks.views.remove(&chunk);
                self.inbound_model.apply_chunk_delta(delta);
            }
        }
        self.is_storage_recent.remove(&chunk);
    }
}
