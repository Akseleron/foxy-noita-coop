//! Replay vanilla chests with their original seed. Only the DES owner may
//! publish shared loot. Other peers still roll their local, excluded drops.
use super::{EntitySync, NetManager, send_remotedes};
use crate::my_peer_id;
use bimap::BiHashMap;
use eyre::{OptionExt, Result};
use noita_api::{EntityID, LuaComponent, PositionSeedComponent};
use shared::{
    Destination, PeerId, SpawnOnce, WorldPos,
    des::{Gid, RemoteDes},
};

pub(super) const SHADOW: &str = "ew_foxy_chest_shadow";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Admission {
    Track,
    Local,
    Duplicate,
}

pub(super) fn admission(shared: bool, shadow: bool) -> Admission {
    match (shared, shadow) {
        (true, true) => Admission::Duplicate,
        (true, false) => Admission::Track,
        (false, _) => Admission::Local,
    }
}

// Use only the vanilla assets handled by the seven local chest appends.
// A network message is never a general EntityLoad or script selector.
fn chest_asset(path: &str) -> bool {
    matches!(
        path,
        "data/entities/items/pickup/chest_random.xml"
            | "data/entities/items/pickup/chest_random_super.xml"
            | "data/entities/items/pickup/utility_box.xml"
            | "data/entities/buildings/chest_light.xml"
            | "data/entities/buildings/chest_dark.xml"
            | "data/entities/buildings/chest_steel.xml"
            | "data/entities/buildings/chest_darkness.xml"
            | "data/biome_impl/static_tile/chest_darkness.xml"
    )
}

fn chest_script(path: &str) -> bool {
    matches!(
        path,
        "data/scripts/items/chest_random.lua"
            | "data/scripts/items/chest_random_super.lua"
            | "data/scripts/items/utility_box.lua"
            | "data/scripts/buildings/chest_light.lua"
            | "data/scripts/buildings/chest_dark.lua"
            | "data/scripts/buildings/chest_steel.lua"
            | "data/biome_impl/static_tile/chest_darkness.lua"
    )
}

pub(super) fn valid(file: &str, pos: WorldPos, rx: f32, ry: f32) -> bool {
    chest_asset(file)
        && pos.x.unsigned_abs() <= 1_000_000
        && pos.y.unsigned_abs() <= 1_000_000
        && rx.abs() <= 1_000_000.0
        && ry.abs() <= 1_000_000.0
}

/// A request may have raced a transfer, despawn or another open. Resolve
/// the actual owner's coordinates, asset and seed before broadcasting it.
impl EntitySync {
    pub(super) fn open_request(
        &self,
        net: &mut NetManager,
        players: &BiHashMap<PeerId, EntityID>,
        gid: Gid,
        requested_file: &str,
    ) -> Result<()> {
        let Some(ent) = self
            .local_diff_model
            .find_by_gid(gid)
            .filter(|e| e.is_alive())
        else {
            return Ok(());
        };
        let file = ent.filename()?;
        if file != requested_file || !chest_asset(&file) {
            return Ok(());
        }
        let (x, y) = ent.position()?;
        let (rx, ry) = if let Some(seed) =
            ent.try_get_first_component_including_disabled::<PositionSeedComponent>(None)?
        {
            (seed.pos_x()?, seed.pos_y()?)
        } else {
            (-1.0, -1.0)
        };
        self.open_chest(net, players, gid, WorldPos::from_f64(x, y), &file, (rx, ry))
    }

    pub(crate) fn open_chest(
        &self,
        net: &mut NetManager,
        players: &BiHashMap<PeerId, EntityID>,
        gid: Gid,
        pos: WorldPos,
        file: &str,
        (rx, ry): (f32, f32),
    ) -> Result<()> {
        if !valid(file, pos, rx, ry) {
            return Ok(());
        }
        let open = || RemoteDes::ChestOpen(gid, pos.x, pos.y, file.to_owned(), rx, ry);
        send_remotedes(net, true, Destination::Peer(my_peer_id()), open())?;
        for (immediate, peer) in self.iter_peers(players) {
            let msg = if immediate {
                open()
            } else {
                RemoteDes::SpawnOnce(pos, SpawnOnce::Chest(file.to_owned(), rx, ry))
            };
            send_remotedes(net, true, Destination::Peer(peer), msg)?;
        }
        Ok(())
    }
}

pub(super) fn replay(
    file: &str,
    pos: WorldPos,
    rx: f32,
    ry: f32,
    replica: bool,
    existing: Option<EntityID>,
) -> Result<()> {
    if !valid(file, pos, rx, ry) {
        return Ok(());
    }
    if let Some(entity) = existing.filter(|e| e.is_alive()) {
        if entity.filename()? != file {
            return Ok(());
        }
        entity.kill();
    }
    let entity = EntityID::load(file, Some(pos.x as f64), Some(pos.y as f64))?;
    if !entity.is_alive() {
        return Ok(());
    }
    let result = (|| -> Result<()> {
        entity.add_tag("ew_no_enemy_sync")?;
        if replica {
            entity.add_tag("ew_foxy_chest_replica")?;
        }
        let script = entity
            .iter_all_components_of_type_including_disabled::<LuaComponent>(None)?
            .filter_map(|lua| lua.script_physics_body_modified().ok())
            .find(|path| chest_script(path))
            .ok_or_eyre("Cannot find a supported reward callback on a chest")?;
        if let Some(seed) =
            entity.try_get_first_component_including_disabled::<PositionSeedComponent>(None)?
        {
            seed.set_pos_x(rx)?;
            seed.set_pos_y(ry)?;
        }
        entity.add_lua_init_component::<LuaComponent>(&script)?;
        Ok(())
    })();
    if result.is_err() && entity.is_alive() {
        entity.kill();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_deduplicate_replicas_that_des_would_sync() {
        assert_eq!(admission(false, false), Admission::Local);
        assert_eq!(admission(false, true), Admission::Local);
        assert_eq!(admission(true, false), Admission::Track);
        assert_eq!(admission(true, true), Admission::Duplicate);
    }
    #[test]
    fn limit_replay_to_local_chest_callbacks_and_finite_seeds() {
        let file = "data/entities/items/pickup/chest_random.xml";
        let at = WorldPos { x: -3, y: 9 };
        assert!(valid(file, at, 2.0, -90.0));
        assert!(valid(file, at, -1.0, -1.0));
        assert!(!valid(file, at, f32::NAN, 0.0));
        assert!(!valid(file, at, 0.0, f32::INFINITY));
        assert!(!valid(file, WorldPos { x: i32::MIN, y: 0 }, 0.0, 0.0));
        assert!(!valid(
            "data/entities/items/wand_level_01.xml",
            at,
            0.0,
            0.0
        ));
        assert!(!valid("mods/example/chest_random.xml", at, 0.0, 0.0));
        assert!(!chest_script("data/scripts/items/potion.lua"));
        assert!(chest_script("data/scripts/items/chest_random.lua"));
    }
}
