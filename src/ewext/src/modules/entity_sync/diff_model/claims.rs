//! Manual pickups of remote DES items are provisional until the exact
//! (owner, lid, gid) has been retired. Noita's "item_pickup" can precede
//! actual parenting. The Lua half parks the real object after simulation,
//! before it can enter a fire packet, inventory snapshot or death archive.
use super::*;

pub(super) const PENDING: &str = "ew_foxy_claim_pending";
const GRANTED: &str = "ew_foxy_claim_granted";

pub(super) fn install_picker(handle: &mut EntityHandle) -> eyre::Result<()> {
    let Some(item) =
        handle.try_get_first_component_including_disabled::<ItemComponent>(ComponentTag::None)
    else {
        return Ok(());
    };
    // Orb/health/gold/perk scripts can consume auto-pickups immediately.
    // These have their own rules and never enter a quick or full slot.
    if item.auto_pickup()? {
        return Ok(());
    }
    let hook = handle.add_component::<LuaComponent>()?;
    for tag in [
        "ew_foxy_claim_hook",
        "enabled_in_world",
        "enabled_in_hand",
        "enabled_in_inventory",
        "ew_remove_on_send",
    ] {
        hook.add_tag(tag)?;
    }
    hook.set_execute_every_n_frame(-1)?;
    hook.set_script_item_picked_up(
        "mods/quant.ew/files/system/entity_sync_helper/claim_pickup.lua".into(),
    )?;
    Ok(())
}

impl LocalDiffModel {
    fn claimable(&self, lid: Lid, gid: Gid) -> bool {
        self.entity_entries.get(&lid).is_some_and(|entry| {
            entry.gid == gid
                && entry
                    .current
                    .as_ref()
                    .is_some_and(|info| info.kind == EntityKind::Item)
        }) && !self.tracker.pending_removal.contains(&lid)
    }

    fn retire_drop(&mut self, lid: Lid) {
        self.tracker.tracked.remove_by_left(&lid);
        self.position_schedule.remove(lid);
        self.dont_upload.remove(&lid);
        self.upload.remove(&lid);
        self.player_shots.remove(&lid);
        self.entity_entries.remove(&lid);
    }

    pub(crate) fn release_item(
        &mut self,
        lid: Lid,
        gid: Gid,
        net: &mut NetManager,
        manager: &mut EntityManager,
    ) -> eyre::Result<bool> {
        if !self.claimable(lid, gid) {
            return Ok(false);
        }
        let Ok(entity) = self.tracker.entity_by_lid(lid) else {
            return Ok(false);
        };
        // Local pickup may precede the (budgeted) DES sweep by many ticks.
        // The entity itself is authoritative even in that interval.
        if !entity.is_alive() || entity.root()? != Some(entity) {
            return Ok(false);
        }
        let handle = manager.handle(entity)?;
        net.send(&NoitaOutbound::DesToProxy(
            shared::des::DesToProxy::DeleteEntity(gid, None),
        ))?;
        safe_entitykill(handle);
        self.retire_drop(lid);
        Ok(true)
    }
}

impl RemoteDiffModel {
    pub(super) fn request_item(&mut self, lid: Lid) {
        if let Some(&gid) = self.lid_to_gid.get(&lid)
            && self.awaiting.insert(lid)
        {
            self.grab_request.push((lid, gid));
            self.entity_infos.remove(&lid);
        }
    }

    pub(crate) fn retry_grab(&mut self, lid: Lid, gid: Gid) {
        if self.awaiting.contains(&lid) && self.lid_to_gid.get(&lid) == Some(&gid) {
            self.grab_request.push((lid, gid));
        }
    }

    pub(crate) fn decide_item(
        &mut self,
        lid: Lid,
        gid: Gid,
        winner: Option<PeerId>,
        me: PeerId,
        manager: &mut EntityManager,
    ) -> eyre::Result<()> {
        // This model is selected by the authenticated sender, never by a
        // peer ID supplied inside ItemDecision. A stale ID is a no-op.
        if self.lid_to_gid.get(&lid) != Some(&gid) || self.pending_remove.iter().any(|r| r.lid == lid) {
            return Ok(());
        }
        let requested = self.awaiting.contains(&lid);
        if winner == Some(me) && requested {
            if let Some(&entity) = self.tracked.get_by_left(&lid)
                && entity.is_alive()
                && entity.has_tag(PENDING)
            {
                entity.add_tag(GRANTED)?;
            }
            if let Some((_, entity)) = self.tracked.remove_by_left(&lid) {
                // Lua strips the pickup hook and the DES identity on grant.
                // A later throw of this entity must read the new components.
                manager.remove_ent(&entity);
            }
            self.entity_infos.remove(&lid);
            self.lid_to_gid.remove(&lid);
        } else if winner.is_some() || requested {
            // The common kill path waits for the comparison dialog to close.
            self.pending_remove.push(shots::Removal::ordinary(lid));
        } else {
            return Ok(());
        }
        self.awaiting.remove(&lid);
        self.grab_request.retain(|pair| *pair != (lid, gid));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const L: Lid = Lid(3);
    const G: Gid = Gid(9);
    const ME: PeerId = PeerId(7);
    fn remote() -> RemoteDiffModel {
        let mut r = RemoteDiffModel::new(PeerId(2));
        r.lid_to_gid.insert(L, G);
        r.entity_infos.insert(
            L,
            EntityInfo {
                kind: EntityKind::Item,
                ..Default::default()
            },
        );
        r
    }
    #[test]
    fn current_item_only_and_one_retirement() {
        let mut m = LocalDiffModel::default();
        m.entity_entries.insert(
            L,
            EntityEntryPair {
                current: None,
                last: None,
                gid: G,
            },
        );
        assert!(!m.claimable(L, G));
        m.entity_entries.get_mut(&L).unwrap().current = Some(EntityInfo::default());
        assert!(!m.claimable(L, G));
        m.entity_entries
            .get_mut(&L)
            .unwrap()
            .current
            .as_mut()
            .unwrap()
            .kind = EntityKind::Item;
        assert!(!m.claimable(L, Gid(4)));
        m.tracker.pending_removal.push(L);
        assert!(!m.claimable(L, G));
        m.tracker.pending_removal.clear();
        assert!(m.claimable(L, G));
        m.retire_drop(L);
        assert!(!m.claimable(L, G));
    }
    #[test]
    fn delayed_grant_matches_a_single_live_request() {
        let mut manager = EntityManager::default();
        let mut m = remote();
        m.request_item(L);
        m.request_item(L);
        assert_eq!(m.drain_grab_request(), [(L, G)]);
        m.retry_grab(L, G);
        m.decide_item(L, Gid(11), Some(ME), ME, &mut manager).unwrap();
        assert!(m.awaiting.contains(&L));
        assert!(m.pending_remove.is_empty());
        assert_eq!(m.drain_grab_request(), [(L, G)]);
        m.decide_item(L, G, Some(ME), ME, &mut manager).unwrap();
        m.decide_item(L, G, None, ME, &mut manager).unwrap();
        m.retry_grab(L, G);
        assert!(m.awaiting.is_empty() && m.pending_remove.is_empty());
        assert!(m.grab_request.is_empty() && m.lid_to_gid.is_empty());
    }
    #[test]
    fn competing_claims_and_late_self_grant_cannot_unlock_a_loser() {
        let mut manager = EntityManager::default();
        for winner in [None, Some(PeerId(15))] {
            let mut r = remote();
            r.request_item(L);
            r.decide_item(L, G, winner, ME, &mut manager).unwrap();
            r.decide_item(L, G, Some(ME), ME, &mut manager).unwrap();
            assert_eq!(r.pending_remove, [shots::Removal::ordinary(L)]);
            assert!(r.awaiting.is_empty() && r.grab_request.is_empty());
        }
        let mut observer = remote();
        observer.decide_item(L, G, None, ME, &mut manager).unwrap();
        assert!(observer.pending_remove.is_empty());
        observer.decide_item(L, G, Some(ME), ME, &mut manager).unwrap();
        assert_eq!(observer.pending_remove, [shots::Removal::ordinary(L)]);
    }
}
