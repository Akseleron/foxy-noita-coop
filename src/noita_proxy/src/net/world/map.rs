//! Visual map cache. The authority model keeps the pixels; each viewer only
//! needs a revision cursor. GUI work happens outside the network thread.
use super::{ChunkCoord, ChunkData, OmniPeerId, WorldManager, create_image};
use crate::net::{NetManager, NetMsg};
use image::RgbaImage;
use rustc_hash::FxHashMap;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, atomic::Ordering},
};
use tangled::Reliability;

pub(crate) const WINDOW: u8 = 32;
pub(crate) const PER_PACKET: usize = 4;
const PER_FRAME: usize = 6;
type Tiles = FxHashMap<ChunkCoord, ChunkData>;
type Palette = FxHashMap<u16, u32>;

#[derive(Default, Debug)]
struct Subscriber {
    view: u64,
    remaining: u8,
    cursor: u64,
}

#[derive(Default)]
pub(in crate::net) struct MapIndex {
    revision: u64,
    by_coord: FxHashMap<ChunkCoord, u64>,
    latest: BTreeMap<u64, ChunkCoord>,
    local: u64,
    viewers: FxHashMap<OmniPeerId, Subscriber>,
    order: VecDeque<OmniPeerId>,
    sharing: bool,
    clear_inbox: bool,
}

impl MapIndex {
    pub(super) fn reset(&mut self) {
        *self = Self {
            clear_inbox: true,
            ..Default::default()
        };
    }

    pub(in crate::net) fn changed(&mut self, c: ChunkCoord) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("exhausted map revisions");
        if let Some(old) = self.by_coord.insert(c, self.revision) {
            self.latest.remove(&old);
        }
        self.latest.insert(self.revision, c);
    }

    pub(super) fn forget(&mut self, id: OmniPeerId) {
        self.viewers.remove(&id);
        self.order.retain(|p| *p != id);
    }

    pub(in crate::net) fn grant(&mut self, id: OmniPeerId, view: u64, count: u8) {
        if view == 0 || !(1..=WINDOW).contains(&count) {
            return;
        }
        let sub = self.viewers.entry(id).or_insert_with(|| {
            self.order.push_back(id);
            Subscriber::default()
        });
        if sub.view != view {
            *sub = Subscriber {
                view,
                ..Default::default()
            };
        }
        sub.remaining = sub.remaining.saturating_add(count).min(WINDOW);
    }

    fn take_after(
        latest: &BTreeMap<u64, ChunkCoord>,
        data: &Tiles,
        cursor: &mut u64,
        limit: usize,
    ) -> Tiles {
        use std::ops::Bound::{Excluded, Unbounded};
        let mut tiles = Tiles::default();
        for (&revision, &coord) in latest.range((Excluded(*cursor), Unbounded)).take(limit) {
            if let Some(chunk) = data.get(&coord) {
                tiles.insert(coord, chunk.clone());
            }
            *cursor = revision;
        }
        tiles
    }

    pub(in crate::net) fn remote(
        &mut self,
        data: &Tiles,
        ready: impl Fn(OmniPeerId) -> bool,
    ) -> Option<(OmniPeerId, NetMsg)> {
        for _ in 0..self.order.len() {
            let id = self.order.pop_front()?;
            self.order.push_back(id);
            let sub = self.viewers.get_mut(&id).unwrap();
            if sub.remaining == 0 || sub.cursor == self.revision || !ready(id) {
                continue;
            }
            let tiles = Self::take_after(
                &self.latest,
                data,
                &mut sub.cursor,
                PER_PACKET.min(sub.remaining as usize),
            );
            if tiles.is_empty() {
                continue;
            }
            sub.remaining -= tiles.len() as u8;
            return Some((
                id,
                NetMsg::MapWindow {
                    view: sub.view,
                    tiles,
                },
            ));
        }
        None
    }
}

impl WorldManager {
    pub(crate) fn map_credit(&mut self, peer: OmniPeerId, view: u64, count: u8) {
        if self.is_host && peer != self.my_peer_id {
            self.map.grant(peer, view, count);
        }
    }
}

/// At most WINDOW complete RLE tiles, plus the small batch currently uploaded
/// by the UI. No task or channel survives world teardown.
pub(crate) struct MapInbox {
    view: u64,
    reserved: u8,
    visible: bool,
    clear: bool,
    tiles: Tiles,
    order: VecDeque<ChunkCoord>,
    palette: Arc<Palette>,
}

impl Default for MapInbox {
    fn default() -> Self {
        Self {
            view: 1,
            reserved: 0,
            visible: false,
            clear: true,
            tiles: Tiles::default(),
            order: VecDeque::new(),
            palette: Default::default(),
        }
    }
}

impl MapInbox {
    pub(crate) fn reset(&mut self) {
        self.view = self.view.wrapping_add(1).max(1);
        self.reserved = 0;
        self.visible = false;
        self.clear = true;
        self.tiles.clear();
        self.order.clear();
    }

    pub(crate) fn palette(&self) -> Option<Palette> {
        (!self.palette.is_empty()).then(|| self.palette.as_ref().clone())
    }

    pub(crate) fn colors(&mut self, colors: Palette) {
        if !colors.is_empty() {
            self.palette = Arc::new(colors);
        }
    }

    fn available(&self) -> u8 {
        if !self.visible || self.palette.is_empty() {
            return 0;
        }
        WINDOW - self.tiles.len() as u8 - self.reserved
    }

    pub(in crate::net) fn credit(&mut self) -> Option<NetMsg> {
        let count = self.available();
        if count < PER_PACKET as u8 {
            return None;
        }
        // One credit notification at most per actual draw. A closed tab cannot
        // keep extending its window through repeated writes to the same tile.
        self.visible = false;
        self.reserved += count;
        Some(NetMsg::MapCredit {
            view: self.view,
            count,
        })
    }

    fn insert(&mut self, tiles: Tiles) {
        for (c, tile) in tiles {
            if self.tiles.insert(c, tile).is_none() {
                self.order.push_back(c);
            }
        }
        debug_assert!(self.tiles.len() <= WINDOW as usize);
    }

    pub(crate) fn receive(&mut self, view: u64, tiles: Tiles) {
        if view != self.view || tiles.len() > self.reserved as usize || tiles.len() > PER_PACKET {
            return;
        }
        self.reserved -= tiles.len() as u8;
        self.insert(tiles);
    }

    pub(in crate::net) fn take(&mut self) -> (bool, Arc<Palette>, Tiles, bool) {
        self.visible = true;
        let mut batch = Tiles::default();
        while batch.len() < PER_FRAME {
            let Some(coord) = self.order.pop_front() else {
                break;
            };
            batch.insert(coord, self.tiles.remove(&coord).unwrap());
        }
        (
            std::mem::take(&mut self.clear),
            self.palette.clone(),
            batch,
            !self.order.is_empty(),
        )
    }
}

impl NetManager {
    pub(crate) fn take_map_images(&self) -> (bool, FxHashMap<ChunkCoord, RgbaImage>, bool) {
        let (clear, palette, batch, more) = self.chunk_map.lock().unwrap().take();
        // Expensive expansion and texture upload must never hold the inbox lock.
        let images = batch
            .into_iter()
            .map(|(coord, data)| (coord, create_image(data, &palette)))
            .collect();
        (clear, images, more)
    }

    pub(in crate::net) fn pump_map(&self, world: &mut WorldManager) {
        if std::mem::take(&mut world.map.clear_inbox) {
            self.chunk_map.lock().unwrap().reset();
        }
        if !world.is_host {
            if self.chunk_map.lock().unwrap().available() < PER_PACKET as u8 {
                return;
            }
            let host = self.peer.host_id();
            if self.session.lock().unwrap().map_ready(host) {
                let request = self.chunk_map.lock().unwrap().credit();
                if let Some(request) = request {
                    self.send(host, &request, Reliability::Reliable);
                }
            }
            return;
        }
        let index = &mut world.map;
        if !self.no_chunkmap.load(Ordering::Relaxed) && index.local != index.revision {
            let mut inbox = self.chunk_map.lock().unwrap();
            let limit = (inbox.available() as usize).min(PER_PACKET);
            if limit != 0 {
                inbox.visible = false;
                inbox.insert(MapIndex::take_after(
                    &index.latest,
                    &world.chunk_storage,
                    &mut index.local,
                    limit,
                ));
            }
        }

        let enabled = !self.no_chunkmap_to_players.load(Ordering::Relaxed);
        if enabled && !index.sharing {
            let palette = self.chunk_map.lock().unwrap().palette();
            if let Some(colors) = palette {
                self.broadcast(&NetMsg::MatData(colors), Reliability::Reliable);
            }
        }
        index.sharing = enabled;
        if enabled && !index.order.is_empty() {
            let next = {
                let session = self.session.lock().unwrap();
                index.remote(&world.chunk_storage, |id| session.map_ready(id))
            };
            if let Some((id, msg)) = next {
                self.send(id, &msg, Reliability::Reliable);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::protocol;

    fn data(n: i32) -> Tiles {
        let template = ChunkData::new(1);
        (0..n)
            .map(|i| (ChunkCoord(i, -1), template.clone()))
            .collect()
    }
    fn palette() -> Palette {
        [(1, 0xff123456), (2, 0xffff0000)].into_iter().collect()
    }
    fn feed(index: &mut MapIndex, id: OmniPeerId, inbox: &mut MapInbox) {
        if let Some(NetMsg::MapCredit { view, count }) = inbox.credit() {
            index.grant(id, view, count);
        }
    }

    #[test]
    fn paused_view_has_a_fixed_window_and_reopens_without_losing_the_latest_revision() {
        let mut map = MapIndex::default();
        let mut store = data(97);
        for coord in store.keys() {
            map.changed(*coord);
        }
        let mut inbox = MapInbox::default();
        let peer = OmniPeerId(7);
        assert!(inbox.credit().is_none());
        let (clear, _, _, _) = inbox.take();
        assert!(clear && inbox.credit().is_none());
        inbox.colors(palette());
        feed(&mut map, peer, &mut inbox);
        while let Some((id, NetMsg::MapWindow { view, tiles })) = map.remote(&store, |_| true) {
            assert_eq!(id, peer);
            assert!(tiles.len() <= PER_PACKET);
            inbox.receive(view, tiles);
        }
        assert_eq!(inbox.tiles.len(), 32);
        assert_eq!(inbox.reserved, 0);
        let c = ChunkCoord(10, -1);
        for _ in 0..10_000 {
            map.changed(c);
        }
        store.insert(c, ChunkData::new(2));
        assert_eq!(map.latest.len(), 97);
        assert_eq!(map.by_coord.len(), 97);
        assert!(inbox.credit().is_none());
        assert!(map.remote(&store, |_| true).is_none());
        let mut drawn = Tiles::default();
        for _ in 0..100 {
            let (clear, _, tiles, _) = inbox.take();
            assert!(!clear && tiles.len() <= PER_FRAME);
            drawn.extend(tiles);
            feed(&mut map, peer, &mut inbox);
            if let Some((_, NetMsg::MapWindow { view, tiles })) = map.remote(&store, |_| true) {
                inbox.receive(view, tiles);
            }
            assert!(inbox.tiles.len() + inbox.reserved as usize <= WINDOW as usize);
        }
        assert_eq!(drawn.len(), 97);
        let rendered = create_image(drawn[&c].clone(), &palette());
        assert_eq!((rendered.width(), rendered.height()), (128, 128));
        assert!(rendered.pixels().all(|p| p.0 == [255, 0, 0, 255]));
    }

    #[test]
    fn repeated_tiles_do_not_reopen_a_closed_view_and_old_views_are_fenced() {
        let mut inbox = MapInbox::default();
        inbox.colors(palette());
        inbox.take();
        let Some(NetMsg::MapCredit { view, count }) = inbox.credit() else {
            panic!()
        };
        for _ in 0..count {
            inbox.receive(view, data(1));
            assert!(inbox.credit().is_none());
        }
        assert_eq!(inbox.tiles.len(), 1);
        assert_eq!(inbox.order.len(), 1);
        inbox.receive(view, data(4));
        assert_eq!(inbox.tiles.len(), 1);
        inbox.reset();
        assert!(inbox.take().0);
        let Some(NetMsg::MapCredit { view: next, .. }) = inbox.credit() else {
            panic!()
        };
        assert_ne!(view, next);
        inbox.receive(view, data(4));
        assert!(inbox.tiles.is_empty());
        assert_eq!(inbox.reserved, WINDOW);
        inbox.receive(next, data(2));
        assert_eq!(inbox.tiles.len(), 2);
    }

    #[test]
    fn slow_viewer_does_not_block_others_or_duplicate_the_world() {
        let mut map = MapIndex::default();
        let store = data(1000);
        for coord in store.keys() {
            map.changed(*coord);
        }
        for id in 1..=8 {
            map.grant(OmniPeerId(id), 1, 32);
        }
        let mut got = Vec::new();
        for _ in 0..7 {
            let (peer, window) = map.remote(&store, |id| id.0 != 3).unwrap();
            let wire = protocol::encode(&window);
            assert!(
                matches!(protocol::decode(&wire),Ok(NetMsg::MapWindow{view:1,tiles}) if tiles.len()==4)
            );
            got.push(peer.0);
        }
        assert_eq!(got, vec![1, 2, 4, 5, 6, 7, 8]);
        assert_eq!(map.viewers[&OmniPeerId(3)].cursor, 0);
        assert_eq!(map.latest.len(), 1000);
        assert_eq!(map.remote(&store, |id| id.0 == 3).unwrap().0, OmniPeerId(3));
        map.forget(OmniPeerId(3));
        assert!(map.remote(&store, |id| id.0 == 3).is_none());
        map.reset();
        assert!(
            map.clear_inbox
                && map.latest.is_empty()
                && map.viewers.is_empty()
                && map.order.is_empty()
        );
    }
    #[test]
    fn map_windows_are_role_checked_and_reject_invalid_rle_before_dispatch() {
        let (h, p, q) = (OmniPeerId(0), OmniPeerId(8), OmniPeerId(9));
        let grant = NetMsg::MapCredit { view: 3, count: 4 };
        assert!(grant.allowed_route(p, h, h) && !grant.allowed_route(p, h, q));
        let tile = NetMsg::MapWindow {
            view: 3,
            tiles: data(2),
        };
        assert!(tile.allowed_route(h, h, p) && !tile.allowed_route(q, h, p));
        let mut broken = data(1);
        broken.values_mut().next().unwrap().runs[0].length = 999;
        for msg in [
            NetMsg::MapCredit { view: 0, count: 1 },
            NetMsg::MapCredit { view: 1, count: 33 },
            NetMsg::MapWindow {
                view: 1,
                tiles: data(5),
            },
            NetMsg::MapWindow {
                view: 1,
                tiles: broken,
            },
        ] {
            assert!(matches!(
                protocol::decode(&protocol::encode(&msg)),
                Err(protocol::Fault::Malformed)
            ));
        }
    }
}
