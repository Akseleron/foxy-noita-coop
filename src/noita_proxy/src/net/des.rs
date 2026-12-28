use std::mem;

use bitcode::{Decode, Encode};
use rstar::{RTree, primitives::GeomWithData};
use rustc_hash::FxHashMap;
use shared::des::{
    DesToProxy, FullEntityData, Gid, ProxyToDes, REQUEST_AUTHORITY_RADIUS, UpdateOrUpload,
    UpdatePosition,
};
use tracing::{info, warn};

use crate::bookkeeping::save_state::SaveStateEntry;
#[cfg(test)]
use crate::bookkeeping::save_state::SaveState;

use super::omni::OmniPeerId;

#[derive(Encode, Decode, Default)]
pub(super) struct EntityStorage {
    entities: FxHashMap<Gid, FullEntityData>,
}

impl SaveStateEntry for EntityStorage {
    const FILENAME: &'static str = "des_entity_storage";
    fn consistent(&self) -> bool {
        self.entities.iter().all(|(id, entity)| *id == entity.gid)
    }
}

pub(crate) struct DesManager {
    pub(super) entity_storage: EntityStorage,
    rtree: RTree<GeomWithData<[i64; 2], Gid>>,
    authority: FxHashMap<Gid, OmniPeerId>,
    pending_messages: Vec<(OmniPeerId, ProxyToDes)>,
}

impl DesManager {
    #[cfg(test)]
    pub(crate) fn new(_is_host: bool, _save_state: SaveState) -> Self {
        Self::from_state(Default::default())
    }

    pub(super) fn from_state(entity_storage: EntityStorage) -> Self {
        info!("Preparing elements...");
        let elements: Vec<_> = entity_storage
            .entities
            .iter()
            .map(|(&gid, ent)| GeomWithData::new(ent.pos.as_array(), gid))
            .collect();
        info!("Building RTree of {} elements...", elements.len());
        let rtree = RTree::bulk_load(elements);
        info!("DesManager created!");
        Self {
            entity_storage,
            rtree,
            authority: Default::default(),
            pending_messages: Vec::new(),
        }
    }

    fn remove_gid_from_tree(&mut self, gid: Gid) {
        if let Some(entity) = self.entity_storage.entities.get(&gid) {
            self.rtree
                .remove(&GeomWithData::new(entity.pos.as_array(), gid));
        }
    }

    fn add_gid_to_tree(&mut self, gid: Gid) {
        if let Some(entity) = self.entity_storage.entities.get(&gid) {
            let t = GeomWithData::new(entity.pos.as_array(), gid);
            self.rtree.remove(&t); // Makes sure there isn't a way to add the same point twice somehow.
            self.rtree.insert(t);
        }
    }

    fn handle_update(&mut self, update: UpdateOrUpload, source: OmniPeerId) {
        let gid = match &update {
            UpdateOrUpload::Upload(data) => data.gid,
            UpdateOrUpload::Update(data) => data.gid,
        };
        if self.authority.get(&gid).is_some_and(|owner| *owner != source) {
            // Previous owner's queued checkpoint must not overwrite live state
            // after authority changed. A released record can still accept the
            // existing trailing-update behavior until another owner claims it.
            return;
        }
        match update {
            UpdateOrUpload::Upload(full_entity_data) => {
                // Remove the previous position *before* overwriting the entity.
                // A re-upload may reclaim previously released/disconnected data.
                self.remove_gid_from_tree(full_entity_data.gid);
                self.authority.insert(full_entity_data.gid, source);
                self.entity_storage
                    .entities
                    .insert(full_entity_data.gid, full_entity_data);
            }
            UpdateOrUpload::Update(update) => {
                let UpdatePosition {
                    gid,
                    pos,
                    counter,
                    is_charmed,
                    hp,
                    max_hp,
                    phys,
                    synced_var,
                } = update;
                self.remove_gid_from_tree(gid);
                if let Some(entity) = self.entity_storage.entities.get_mut(&gid) {
                    entity.pos = pos;
                    entity.is_charmed = is_charmed;
                    entity.hp = hp;
                    entity.max_hp = max_hp;
                    entity.counter = counter;
                    entity.phys = phys;
                    entity.synced_var = synced_var;
                    // If a trailing update arrived just after release/disconnect,
                    // the entity must remain available for authority requests.
                    if !self.authority.contains_key(&gid) {
                        self.add_gid_to_tree(gid);
                    }
                } else {
                    warn!(
                        "Failed to find entity {gid:?} to update from {source}: no full entity data"
                    );
                }
            }
        }
    }

    pub(crate) fn handle_noita_msg(&mut self, source: OmniPeerId, msg: DesToProxy) {
        // A terminal message from an old owner must not release, delete,
        // rewrite or transfer an entity now controlled by a different peer.
        if let DesToProxy::DeleteEntity(gid, _) | DesToProxy::ReleaseAuthority(gid)
            | DesToProxy::UpdateWand(gid, _) | DesToProxy::TransferAuthorityTo(gid, _) = &msg
            && self.authority.get(gid).is_some_and(|owner| *owner != source) {
            return;
        }
        match msg {
            DesToProxy::UpdateWand(gid, wand) => {
                self.entity_storage
                    .entities
                    .entry(gid)
                    .and_modify(|data| data.wand = wand);
            }
            DesToProxy::DeleteEntity(gid, ent) => {
                if self.entity_storage.entities.contains_key(&gid) {
                    self.authority.remove(&gid);
                    self.remove_gid_from_tree(gid);
                    self.entity_storage.entities.remove(&gid);
                } else if let Some(ent) = ent {
                    self.pending_messages
                        .push((source, ProxyToDes::DeleteEntity(ent)));
                }
            }
            DesToProxy::ReleaseAuthority(gid) => {
                self.authority.remove(&gid);
                self.add_gid_to_tree(gid);
            }
            DesToProxy::RequestAuthority { pos } => {
                // drain_within_distance panics without this check. Funny.
                if self.rtree.size() == 0 {
                    return;
                }
                let radius = REQUEST_AUTHORITY_RADIUS;
                let mut auths = Vec::new();
                for point in self
                    .rtree
                    .drain_within_distance(pos.as_array(), i64::from(radius).pow(2))
                {
                    let gid = point.data;
                    if let Some(entity) = self.entity_storage.entities.get(&gid).cloned() {
                        // Never let an obsolete spatial-index point reassign a
                        // live entity that already has an authority.
                        if self.authority.contains_key(&gid) {
                            continue;
                        }
                        self.authority.insert(gid, source);
                        auths.push(entity)
                    } else {
                        warn!("Expected to find entity data to give authority");
                    }
                }
                if !auths.is_empty() {
                    if auths.len() == 1 {
                        self.pending_messages
                            .push((source, ProxyToDes::GotAuthority(auths.pop().unwrap())));
                    } else {
                        self.pending_messages
                            .push((source, ProxyToDes::GotAuthoritys(auths)))
                    }
                }
            }
            DesToProxy::UpdatePosition(update) => self.handle_update(update, source),
            DesToProxy::UpdatePositions(updates) => {
                for update in updates {
                    self.handle_update(update, source)
                }
            }
            DesToProxy::TransferAuthorityTo(gid, peer_id) => {
                if self.authority.get(&gid) != Some(&source) || source == peer_id.into() {
                    return;
                }
                if let Some(entity) = self.entity_storage.entities.get(&gid).cloned() {
                    //info!("Transferring authority over entity from {source:?} to {peer_id:?}");
                    self.authority.insert(gid, peer_id.into());
                    self.pending_messages
                        .push((peer_id.into(), ProxyToDes::GotAuthority(entity)));
                } else {
                    warn!("Failed to find entity {gid:?} to transfer authority");
                }
            }
        }
    }

    pub(crate) fn noita_disconnected(&mut self, source: OmniPeerId) {
        // TODO also remove entities from affected clients faster.
        info!("Peer {source} disconnected, freeing entities that were under authority");
        let mut free_again = Vec::new();
        self.pending_messages.retain(|(peer,_)| *peer != source);
        self.authority.retain(|gid, authority| {
            let remove = source == *authority;
            if remove {
                free_again.push(*gid);
            }
            !remove
        });
        for gid in free_again {
            self.add_gid_to_tree(gid);
        }
    }

    pub(crate) fn pending_messages(&mut self) -> Vec<(OmniPeerId, ProxyToDes)> {
        mem::take(&mut self.pending_messages)
    }

    pub(crate) fn reset(&mut self) {
        self.entity_storage = Default::default();
        self.rtree = RTree::default();
        self.authority.clear();
        self.pending_messages.clear();
    }
}

#[cfg(test)]
mod authority_index_tests {
    use super::*;
    use shared::WorldPos;

    fn full(gid: Gid, x: i32) -> FullEntityData {
        FullEntityData {
            gid,
            pos: WorldPos { x, y: 0 },
            data: Default::default(),
            wand: None,
            hp: 1.0,
            max_hp: None,
            drops_gold: false,
            is_charmed: false,
            counter: 0,
            phys: Vec::new(),
            synced_var: Vec::new(),
        }
    }

    #[test]
    fn host_snapshot_roundtrips_with_entities_and_terrain_without_leaking_into_guest()
    -> std::io::Result<()> {
        use crate::net::{
            restore_world,
            world::world_model::{ChunkCoord, ChunkData},
        };
        let dir = tempfile::tempdir()?;
        let save = SaveState::new(dir.path());
        let mut flags = rustc_hash::FxHashSet::<String>::default();
        flags.insert("boss_dead".into());
        let mut entities = EntityStorage::default();
        let gid = Gid(713);
        let mut entity = full(gid, 37);
        entity.wand = Some(vec![0, 255, 1, 7]);
        entities.entities.insert(gid, entity);
        let mut chunks = FxHashMap::default();
        let coord = ChunkCoord(-2, 33);
        chunks.insert(coord, ChunkData::new(44));
        save.mark_game_started();
        save.begin(9876, 2)?;
        save.enter_biome(5);
        save.store(&flags, &entities, &chunks)?;
        save.finish();
        let reopened = SaveState::new(dir.path());
        let (generation, (f, des, world)) = restore_world(&reopened, true, 9876, 2)?;
        assert_eq!(generation, 5);
        assert_eq!(f, flags);
        assert_eq!(
            des.entities[&gid].wand.as_deref(),
            Some([0, 255, 1, 7].as_slice())
        );
        assert_eq!(
            bitcode::encode(&world[&coord]),
            bitcode::encode(&chunks[&coord])
        );
        for (host, seed, run) in [(false, 9876, 2), (true, 9876, 3), (true, 1000, 2)] {
            let (generation, (f, des, world)) = restore_world(&reopened, host, seed, run)?;
            assert_eq!(generation, 0);
            assert!(f.is_empty() && des.entities.is_empty() && world.is_empty());
        }
        let mut mismatched = des;
        mismatched.entities.get_mut(&gid).unwrap().gid = Gid(1);
        assert!(!mismatched.consistent());
        chunks.insert(coord, ChunkData { runs: vec![] });
        assert!(!chunks.consistent());
        Ok(())
    }

    #[test]
    fn previous_owner_cannot_mutate_the_transferred_wand() {
        let path=std::env::temp_dir().join(format!("ew-transfer-{}-{}",std::process::id(),rand::random::<u64>()));
        let mut m=DesManager::new(false,SaveState::new(&path));
        let (gid,a,b)=(Gid(77),OmniPeerId(7),OmniPeerId(8));
        m.handle_update(UpdateOrUpload::Upload(full(gid,3)),a);
        m.handle_noita_msg(a, DesToProxy::TransferAuthorityTo(gid,b.into()));
        assert_eq!(m.pending_messages().len(),1);
        m.handle_noita_msg(b,DesToProxy::UpdateWand(gid,Some(vec![0,7,5])));
        for event in [DesToProxy::ReleaseAuthority(gid),DesToProxy::UpdateWand(gid,None),
            DesToProxy::TransferAuthorityTo(gid,a.into()),DesToProxy::DeleteEntity(gid,None)] {
            m.handle_noita_msg(a,event);
            assert_eq!(m.authority.get(&gid),Some(&b));
            assert_eq!(m.entity_storage.entities[&gid].wand.as_deref(),Some(&[0,7,5][..]));
            assert!(m.pending_messages().is_empty());
            assert_eq!(m.rtree.size(),0);
        }
        m.handle_noita_msg(b,DesToProxy::DeleteEntity(gid,None));
        assert!(!m.entity_storage.entities.contains_key(&gid));
        drop(m);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn deleted_or_reuploaded_entities_leave_no_stale_authority_entries() {
        let path = std::env::temp_dir().join(format!(
            "ew-des-authority-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let mut manager = DesManager::new(false, SaveState::new(&path));
        let peer = OmniPeerId(1);
        let requester = OmniPeerId(2);
        let gid = Gid(1);
        manager.handle_update(UpdateOrUpload::Upload(full(gid, 0)), peer);
        manager.noita_disconnected(peer);
        assert_eq!(manager.rtree.size(), 1);
        manager.handle_update(UpdateOrUpload::Upload(full(gid, 2000)), peer);
        assert_eq!(manager.rtree.size(), 0);
        manager.handle_noita_msg(
            requester,
            DesToProxy::RequestAuthority {
                pos: WorldPos { x: 0, y: 0 },
            },
        );
        assert_eq!(manager.authority.get(&gid), Some(&peer));
        assert!(manager.pending_messages().is_empty());

        manager.noita_disconnected(peer);
        assert_eq!(manager.rtree.size(), 1);
        // A trailing update after disconnect must not orphan the free entity.
        manager.handle_update(
            UpdateOrUpload::Update(UpdatePosition {
                gid,
                pos: WorldPos { x: 3000, y: 0 },
                counter: 1,
                is_charmed: false,
                hp: 1.0,
                max_hp: None,
                phys: Vec::new(),
                synced_var: Vec::new(),
            }),
            peer,
        );
        assert_eq!(manager.rtree.size(), 1);
        manager.handle_noita_msg(
            requester,
            DesToProxy::RequestAuthority {
                pos: WorldPos { x: 3000, y: 0 },
            },
        );
        assert_eq!(manager.authority.get(&gid), Some(&requester));
        assert_eq!(manager.pending_messages().len(), 1);
        manager.handle_update(UpdateOrUpload::Upload(full(gid,9999)),peer);
        manager.handle_update(UpdateOrUpload::Update(UpdatePosition{
            gid,pos:WorldPos{x:8888,y:0},counter:1,is_charmed:false,hp:1.,max_hp:None,phys:vec![],synced_var:vec![],
        }),peer);
        assert_eq!(manager.authority.get(&gid),Some(&requester));
        assert_eq!(manager.entity_storage.entities[&gid].pos.x,3000);
        manager.noita_disconnected(requester);
        manager.handle_noita_msg(requester, DesToProxy::DeleteEntity(gid, None));
        assert_eq!(manager.rtree.size(), 0);
        assert!(!manager.entity_storage.entities.contains_key(&gid));
        assert!(!manager.authority.contains_key(&gid));

        // Defend against ghost points even if one somehow slipped through.
        manager.rtree.insert(GeomWithData::new([0, 0], gid));
        manager.handle_noita_msg(
            requester,
            DesToProxy::RequestAuthority {
                pos: WorldPos { x: 0, y: 0 },
            },
        );
        assert!(!manager.authority.contains_key(&gid));
        assert!(manager.pending_messages().is_empty());
        drop(manager);
        let _ = std::fs::remove_dir_all(path);
    }
}
