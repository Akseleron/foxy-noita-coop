//! A locally simulated timed projectile is a single use of the owner's
//! cast. If it expires before RemoveEntity arrives, reloading the original
//! spawn data starts a new fuse. Permanent rocks, props and ordinary DES
//! entities must still be able to recover from a local unload.
use super::*;
use noita_api::ProjectileComponent;
use std::time::Duration;

// These shots already need a per-lid entry to exclude them from
// persistence. Keep the end reason there, only on the owning client.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum LocalShot {
    Flying,
    Consumed,
}

pub(super) fn terminal(lid: Lid, gid: Option<Gid>, shot: Option<LocalShot>) -> EntityUpdate {
    match (gid, shot) {
        (Some(gid), Some(LocalShot::Consumed)) => EntityUpdate::ConsumeProjectile { lid, gid },
        _ => EntityUpdate::RemoveEntity(lid),
    }
}

// One terminal record, not a hint on another stream. Match the GID
// again at the actual kill, including after a retry or a new init.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Removal {
    pub(super) lid: Lid,
    pub(super) consumed: Option<Gid>,
}

impl Removal {
    pub(super) fn ordinary(lid: Lid) -> Self {
        Self { lid, consumed: None }
    }

    pub(super) fn matches(self, gid: Option<&Gid>) -> bool {
        self.consumed.is_none() || self.consumed.as_ref() == gid
    }
}

// This runs in EW's Lua state with the same entity the DES model will
// retire. The callback also cancels the host's pending terrain preview.
pub(super) fn disarm(entity: EntityID) -> eyre::Result<bool> {
    if !entity.is_alive() {
        return Ok(true);
    }
    let lua = noita_api::lua::LuaState::current()?;
    lua.get_global(c"EwextFoxyConsumeProjectile");
    lua.push_integer(entity.raw());
    lua.call(1, 1).wrap_err("Failed to disarm DES projectile")?;
    let ok = lua.to_bool(-1);
    lua.pop_last_n(1);
    Ok(ok)
}

#[derive(Clone, Copy)]
pub(super) struct Prediction {
    pub(super) entity: EntityID,
    timed: bool,
    replay: Option<Replay>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Replay {
    entity: EntityID,
    recovery: u32,
    frame: i32,
}

fn finite(projectile: Option<i32>, lifetime: Option<i32>) -> bool {
    [projectile, lifetime]
        .into_iter()
        .flatten()
        .any(|frames| frames >= 0)
}

// Read before init_remote_entity removes LifetimeComponent. This is only
// called on the fire hook and on the first spawn of a tagged fallback.
fn timed(entity: EntityID) -> bool {
    let projectile = entity
        .try_get_first_component_including_disabled::<ProjectileComponent>(None)
        .ok()
        .flatten()
        .and_then(|component| component.lifetime().ok());
    let life = entity
        .try_get_first_component_including_disabled::<LifetimeComponent>(None)
        .ok()
        .flatten()
        .and_then(|component| component.lifetime().ok());
    finite(projectile, life)
}

#[derive(Default)]
pub(super) struct Played {
    active: FxHashMap<Lid, (Gid, Option<Replay>)>,
    guarded: bool,
    recovery: u32,
    frame: i32,
    pub(super) heard: bool,
    last_message: Option<Instant>,
    resumed: Option<Instant>,
}

// Even an unloaded or retired projectile can still have an owner's
// position in the ordered DES stream. Never synthesize one from an
// observer's clock, velocity or rounded chunk coordinate.
fn detonation_xy(info: Option<&EntityInfo>) -> Option<(f64, f64)> {
    let info = info?;
    (info.x.is_finite() && info.y.is_finite())
        .then(|| (f64::from(info.x), f64::from(info.y)))
}

impl Played {
    // A host has no local shield when just one guest loses their uplink.
    // Count owner silence (not the absence of a particular entity delta)
    // once per apply pass. No initial sample means no evidence of an outage.
    // This is a replay hint only, never permission to unlock the player.
    pub(super) fn tick(&mut self, frame: i32, now: Instant, shield: bool) {
        let silent = self
            .last_message
            .is_some_and(|last| now.saturating_duration_since(last) >= Duration::from_secs(4));
        if std::mem::take(&mut self.heard) {
            self.last_message = Some(now);
            if silent {
                self.resumed = Some(now);
            }
        }
        let resumed = self
            .resumed
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(1));
        self.frame = frame;
        self.guard(shield || silent || resumed);
    }

    // ewext_init sends -1 only while this client is awaiting confirmation
    // or is still protected during catch-up. Network replay precedes the
    // next apply_entities call. Both ends must see the same uninterrupted
    // guard. A live shot cannot become historical on a later disconnect.
    pub(super) fn guard(&mut self, guarded: bool) {
        if guarded && !self.guarded {
            self.recovery = self.recovery.wrapping_add(1);
        }
        self.guarded = guarded;
    }

    fn replay(&self, entity: EntityID) -> Option<Replay> {
        self.guarded.then_some(Replay {
            entity,
            recovery: self.recovery,
            frame: self.frame,
        })
    }

    pub(super) fn observe(&self, entity: EntityID) -> Prediction {
        Prediction {
            entity,
            timed: timed(entity),
            replay: self.replay(entity),
        }
    }

    fn historical(&self, lid: Lid, gid: Option<&Gid>, entity: EntityID) -> bool {
        self.guarded
            && self.active.get(&lid).is_some_and(|(cast, replay)| {
                Some(cast) == gid
                    && replay.is_some_and(|shot| {
                        // Replay runs before apply, hence +1 for that first pass.
                        // Keep the same four-frame margin as outlives() in init.lua.
                        // A bomb that survived the initial catch-up really is live,
                        // even if the one-second player shield has not ended yet.
                        shot.entity == entity
                            && shot.recovery == self.recovery
                            && matches!(self.frame.checked_sub(shot.frame), Some(0..=5))
                    })
            })
    }

    // Only the owner's terminal DES update can retire this exact replay.
    // EntityKill otherwise executes a brand new native explosion, hitting
    // targets that did not even exist when the owner's bomb went off.
    // Normal expiry, fallback loads, other spells and the owner are untouched.
    pub(super) fn retire(
        &self,
        lid: Lid,
        gid: Option<&Gid>,
        entity: EntityID,
        info: Option<&EntityInfo>,
    ) -> eyre::Result<()> {
        if self.historical(lid, gid, entity)
            && entity.is_alive()
            && entity.filename()? == "data/entities/projectiles/bomb.xml"
            && let Some(p) =
                entity.try_get_first_component_including_disabled::<ProjectileComponent>(None)?
            && p.lifetime()? > 0
            && p.on_death_explode()?
        {
            // The receiver may own the terrain, especially when a guest is
            // the caster. Removing the entire explosion would fill the
            // owner's crater back in. Keep the native terrain operation and
            // prevent a new direct hit against present-day bodies only.
            p.object_set_value("config_explosion", "damage_mortals", false)?;
            // A replay can be born and retired in the very same apply.
            // Box2D will not get a tick to move its entity from the wand
            // to the last received position before the native explosion.
            if let Some((x, y)) = detonation_xy(info) {
                entity.set_position(x, y, None)?;
            }
        }
        Ok(())
    }

    pub(super) fn begin(&mut self, lid: Lid, gid: Gid, predicted: Option<Prediction>) {
        if self.active.get(&lid).is_some_and(|&(old, _)| old != gid) {
            self.active.remove(&lid);
        }
        if let Some(p) = predicted.filter(|p| p.timed) {
            self.active.insert(lid, (gid, p.replay));
        }
    }

    pub(super) fn spawned(&mut self, lid: Lid, gid: Gid, entity: EntityID) {
        if entity.has_tag("ew_projectile_position_sync") && timed(entity) {
            self.active.insert(lid, (gid, None));
        }
    }

    pub(super) fn contains(&self, lid: &Lid, gid: &Gid) -> bool {
        self.active.get(lid).is_some_and(|(cast, _)| cast == gid)
    }

    pub(super) fn finish(&mut self, lid: &Lid) {
        self.active.remove(lid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const L: Lid = Lid(17);
    const G: Gid = Gid(48);
    #[test]
    fn detonation_keeps_owner_subpixels_and_requires_both_coordinates() {
        let mut info = EntityInfo {
            x: 116.12489,
            y: -116.038376,
            ..Default::default()
        };
        assert_eq!(
            detonation_xy(Some(&info)),
            Some((116.12489318847656, -116.03837585449219))
        );
        assert_eq!(detonation_xy(None), None);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            (info.x, info.y) = (bad, 0.0);
            assert_eq!(detonation_xy(Some(&info)), None);
            (info.x, info.y) = (-1.0, bad);
            assert_eq!(detonation_xy(Some(&info)), None);
        }
    }

    #[test]
    fn only_a_registered_owned_shot_gets_the_consumed_terminal() {
        let entity = EntityID(NonZero::new(72).unwrap());
        let other = EntityID(NonZero::new(73).unwrap());
        let mut m = LocalDiffModel::default();
        m.tracker.tracked.insert(L, entity);
        m.consume_projectile(entity);
        assert!(m.player_shots.is_empty());
        m.player_shot(L);
        m.consume_projectile(other);
        assert_eq!(m.player_shots.get(&L), Some(&LocalShot::Flying));
        assert!(matches!(terminal(L, Some(G), Some(LocalShot::Flying)), EntityUpdate::RemoveEntity(L)));
        m.consume_projectile(entity);
        m.consume_projectile(entity);
        m.player_shot(L);
        let state = m.player_shots.remove(&L);
        assert!(matches!(terminal(L, Some(G), state), EntityUpdate::ConsumeProjectile { lid: L, gid: G }));
        assert!(matches!(terminal(L, None, state), EntityUpdate::RemoveEntity(L)));
        assert!(matches!(terminal(L, Some(G), None), EntityUpdate::RemoveEntity(L)));
    }

    #[test]
    fn a_consumption_reason_cannot_follow_a_reused_lid_or_pending_item() {
        let mut m = RemoteDiffModel::new(PeerId(77));
        let mut manager = EntityManager::default();
        let event = EntityUpdate::ConsumeProjectile { lid: L, gid: G };
        let other = Gid(G.0+1);
        m.apply_diff(vec![event.clone()], &mut manager).unwrap();
        m.lid_to_gid.insert(L, other);
        m.apply_diff(vec![event.clone()], &mut manager).unwrap();
        m.lid_to_gid.insert(L, G);
        m.awaiting.insert(L);
        m.apply_diff(vec![event.clone()], &mut manager).unwrap();
        assert!(m.pending_remove.is_empty());
        m.awaiting.clear();
        m.apply_diff(vec![event], &mut manager).unwrap();
        assert_eq!(m.pending_remove.len(), 1);
        let req = m.pending_remove[0];
        assert_eq!(req.lid, L);
        assert!(req.matches(Some(&G)));
        assert!(!req.matches(None));
        assert!(!req.matches(Some(&other)));
        assert!(Removal::ordinary(L).matches(None));
    }

    fn prediction(timed: bool) -> Prediction {
        Prediction {
            entity: EntityID(NonZero::new(72).unwrap()),
            timed,
            replay: None,
        }
    }

    #[test]
    fn timed_projectile_is_spent_even_if_it_expired_before_the_init_or_remove() {
        let mut shots = Played::default();
        assert!(!shots.contains(&L, &G));
        shots.begin(L, G, Some(prediction(true)));
        // A new initial batch during reconnect must not re-arm it.
        shots.begin(L, G, None);
        for _ in 0..7200 {
            assert!(shots.contains(&L, &G));
        }
        shots.finish(&L);
        assert!(shots.active.is_empty());
    }
    #[test]
    fn terminal_update_and_reused_id_do_not_suppress_new_entities() {
        let mut shots = Played::default();
        shots.begin(L, G, Some(prediction(true)));
        assert!(!shots.contains(&L, &Gid(47)));
        assert!(!shots.contains(&Lid(18), &G));
        shots.begin(L, Gid(47), None);
        assert!(shots.active.is_empty());
        shots.begin(L, G, Some(prediction(false)));
        assert!(!shots.contains(&L, &G));
        shots.finish(&L);
    }
    #[test]
    fn only_the_same_predicted_body_during_one_uninterrupted_guard_is_historical() {
        let mut shots = Played::default();
        let mut p = prediction(true);
        let id = p.entity;
        let other = EntityID(NonZero::new(73).unwrap());
        shots.guard(true);
        p.replay = shots.replay(id);
        shots.begin(L, G, Some(p));
        shots.guard(true);
        shots.begin(L, G, None);
        assert!(shots.historical(L, Some(&G), id));
        assert!(!shots.historical(Lid(2), Some(&G), id));
        assert!(!shots.historical(L, Some(&Gid(3)), id));
        assert!(!shots.historical(L, None, id));
        assert!(!shots.historical(L, Some(&G), other));
        shots.guard(false);
        assert!(!shots.historical(L, Some(&G), id));
        shots.guard(true);
        assert!(!shots.historical(L, Some(&G), id));
        shots.finish(&L);
        assert!(shots.active.is_empty());
    }

    #[test]
    fn ordinary_fires_and_untimed_bodies_do_not_become_replays_on_disconnect() {
        let mut shots = Played::default();
        let mut p = prediction(true);
        shots.begin(L, G, Some(p));
        shots.guard(true);
        assert!(!shots.historical(L, Some(&G), p.entity));
        shots.finish(&L);
        p.timed = false;
        p.replay = shots.replay(p.entity);
        shots.begin(L, G, Some(p));
        assert!(!shots.historical(L, Some(&G), p.entity));
        // A delayed init that crossed an intervening unlock is not evidence.
        p.timed = true;
        shots.guard(false);
        shots.guard(true);
        shots.begin(L, G, Some(p));
        assert!(!shots.historical(L, Some(&G), p.entity));
    }

    #[test]
    fn a_short_but_still_live_fuse_is_never_cancelled_by_the_longer_player_shield() {
        let mut shots = Played::default();
        let now = Instant::now();
        shots.tick(800, now, true);
        let mut p = prediction(true);
        p.replay = shots.replay(p.entity);
        shots.begin(L, G, Some(p));
        for (frame, stale) in [
            (799, false),
            (801, true),
            (805, true),
            (806, false),
            (841, false),
        ] {
            shots.tick(frame, now, true);
            assert_eq!(shots.historical(L, Some(&G), p.entity), stale);
        }
    }

    #[test]
    fn only_a_silent_owner_gets_a_replay_window_on_the_host() {
        let mut lost = Played::default();
        let mut live = Played::default();
        let now = Instant::now();
        lost.tick(90, now, false);
        assert!(!lost.guarded);
        for i in 0..=5 {
            lost.heard = i == 0;
            live.heard = true;
            let at = now + Duration::from_secs(i);
            lost.tick(i as i32 + 100, at, false);
            live.tick(i as i32 + 100, at, false);
            assert_eq!(lost.guarded, i >= 4);
            assert!(!live.guarded);
        }
        let mut p = prediction(true);
        p.replay = lost.replay(p.entity);
        lost.begin(L, G, Some(p));
        lost.heard = true;
        lost.tick(106, now + Duration::from_secs(6), false);
        assert!(lost.historical(L, Some(&G), p.entity));
        lost.tick(107, now + Duration::from_secs(7), false);
        assert!(!lost.historical(L, Some(&G), p.entity));
    }

    #[test]
    fn only_a_real_fuse_or_expiry_makes_the_shot_single_use() {
        assert!(finite(Some(180), None));
        assert!(finite(Some(-1), Some(14)));
        assert!(finite(None, Some(0)));
        assert!(!finite(Some(-1), None));
        assert!(!finite(None, None));
        assert!(!finite(Some(-1), Some(-1)));
    }
}
