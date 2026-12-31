use audio::AudioManager;
use bitcode::{Decode, Encode};
use des::DesManager;
use image::RgbaImage;
use messages::{MessageRequest, NetMsg};
use omni::OmniPeerId;
use proxy_opt::ProxyOpt;
use rustc_hash::{FxHashMap, FxHashSet};
use shared::message_socket::MessageSocket;
use shared::{Destination, NoitaInbound, NoitaOutbound, RemoteMessage, WorldPos};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::{
    env,
    fmt::Display,
    io::{self},
    net::SocketAddr,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use world::WorldManager;

use crate::lobby_code::LobbyKind;
use crate::net::world::world_model::chunk::{Pixel, PixelFlags};
use crate::paths::Paths;
use crate::player_cosmetics::{PlayerPngDesc, SpriteCache};
use crate::steam_helper::LobbyExtraData;
use crate::{
    AudioSettings, DefaultSettings, GameSettings,
    bookkeeping::save_state::{SaveState, SaveStateEntry},
    game_settings::{GameMode, LocalHealthMode, normalize_fixed_seed, random_world_seed, valid_world_seed},
};
use shared::des::ProxyToDes;
use tangled::Reliability;
use tracing::{error, info, warn};
pub(crate) mod audio;
mod bridge;
mod des;
mod flow;
mod driver;
mod ingress;
pub(crate) mod link;
mod motion_log;
mod protocol;
mod session;
pub(crate) use session::PeerHealth;
#[cfg(test)]
mod simulation;
pub mod messages;
pub(crate) mod mod_list;
mod proxy_opt;
pub mod steam_networking;
pub mod world;

fn mod_destination(raw: &[u8]) -> Option<(Option<OmniPeerId>,Reliability,&[u8])> {
    let (&route, bytes) = raw.split_first()?;
    let reliability = match route {
        2 | 10 => Reliability::Unreliable,
        18 if protocol::player_frame_valid(bytes) => Reliability::Unreliable,
        6 | 14 | 38 | 46 => Reliability::Reliable,
        _ => return None,
    };
    if route & 32 != 0
        && !(1..=protocol::MAX_SKIN).contains(&bytes.len().saturating_sub(if route & 8 == 0 {
            0
        } else {
            16
        }))
    {
        return None;
    }
    if route & 8 == 0 {
        return Some((None, reliability, bytes));
    }
    let (id, payload) = bytes.split_at_checked(16)?;
    if payload.is_empty() || !id.iter().all(u8::is_ascii_hexdigit) {return None;}
    let id=OmniPeerId::from_hex(std::str::from_utf8(id).ok()?)?;
    Some((Some(id), reliability, payload))
}

pub(crate) fn ws_encode_proxy(key: &'static str, value: impl Display) -> NoitaInbound {
    let mut buf = Vec::new();
    buf.push(2);
    write!(buf, "{key} {value}").unwrap();
    NoitaInbound::RawMessage(buf)
}

pub fn ws_encode_proxy_bin(key: u8, data: &[u8]) -> NoitaInbound {
    let mut buf = Vec::new();
    buf.push(3);
    buf.push(key);
    buf.extend(data);
    NoitaInbound::RawMessage(buf)
}

// Local bridge only. A peer can already be in the proxy roster long
// before Noita has a body or the welcome reply reaches the game. Use
// only its announced display name, never query a platform profile here.
fn peer_label(peer: OmniPeerId, name: &str) -> NoitaInbound {
    // Match nickname_font.lua's input limit without splitting a codepoint.
    let mut value = peer.as_hex().into_bytes();
    value.extend_from_slice(&name.as_bytes()[..name.floor_char_boundary(128)]);
    ws_encode_proxy_bin(4, &value)
}

// The local game supplies CellFactory names in numeric order. Keep the
// full table on loopback. Peers compare only a fixed-size fingerprint.
fn material_digest(names: &[u8]) -> NoitaInbound {
    let digest = ring::digest::digest(&ring::digest::SHA256, names);
    ws_encode_proxy_bin(2, digest.as_ref())
}

pub(crate) fn ws_encode_mod(peer: OmniPeerId, data: &[u8]) -> NoitaInbound {
    ws_from_peer(peer, data, 1)
}

fn ws_from_peer(peer: OmniPeerId, data: &[u8], kind: u8) -> NoitaInbound {
    let mut buf = Vec::with_capacity(data.len() + 9);
    buf.push(kind);
    buf.extend_from_slice(&peer.0.to_le_bytes());
    buf.extend_from_slice(data);
    NoitaInbound::RawMessage(buf)
}

#[derive(Encode, Decode)]
pub(crate) struct RunInfo {
    pub(crate) seed: u64,
}

impl SaveStateEntry for RunInfo {
    /// Legacy v4.17 seed filename. New checkpoints have a separate format.
    const FILENAME: &'static str = "run_info_v2";
}

#[derive(Encode, Decode)]
pub(crate) struct RunSequence {
    pub(crate) seed: u64,
    pub(crate) world_num: u16,
}

impl SaveStateEntry for RunSequence {
    const FILENAME: &'static str = "run_sequence_v1";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndSource {
    HostButton,
    LocalGame(u64, u16, u16),
}

fn game_over_request(mut fields: std::str::SplitAsciiWhitespace<'_>) -> Option<EndSource> {
    if fields.next()? != "2" {
        return None;
    }
    let seed = fields.next()?.parse::<u64>().ok()?;
    let run = fields.next()?.parse::<u16>().ok()?;
    let generation = fields.next()?.parse::<u16>().ok()?;
    (valid_world_seed(seed) && fields.next().is_none())
        .then_some(EndSource::LocalGame(seed, run, generation))
}

/// Choose what to advertise before Noita reports its genuinely loaded seed.
pub(crate) fn prepare_host_run_seed(settings: &mut GameSettings, save: &SaveState) {
    let (saved, sequence) = save.seed_info();
    let requested = if settings.use_constant_seed {
        let requested = settings.seed;
        settings.seed = normalize_fixed_seed(requested);
        if settings.seed != requested {
            warn!("Fixed seed {requested} outside Noita range; using {}", settings.seed);
        }
        info!("Using constant seed: {}", settings.seed);
        Some(requested)
    } else if let Some(saved) = saved {
        if valid_world_seed(saved.seed) {
            settings.seed = saved.seed;
            info!("Using saved seed: {}", settings.seed);
        } else {
            // An old u64 checkpoint might be provisional; truncation would
            // invent a value that does not necessarily match the saved world.
            // Keep its run number and wait for Noita's authoritative report.
            settings.seed = random_world_seed();
            warn!("Legacy saved seed {} outside Noita range; using provisional {}", saved.seed, settings.seed);
        }
        Some(saved.seed)
    } else {
        settings.seed = random_world_seed();
        info!("Using random seed: {}", settings.seed);
        None
    };
    if let Some(sequence) = sequence
        && (Some(sequence.seed) == requested || sequence.seed == settings.seed)
    {
        settings.world_num = sequence.world_num;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorldOffer {
    Apply,
    Keep,
    Reload,
}

fn world_offer(
    connected: bool,
    joining: bool,
    local: (u64, u16),
    remote: (u64, u16),
) -> WorldOffer {
    if !connected || !joining {
        WorldOffer::Apply
    } else if local == remote {
        // Keep the running world and caches when the same host reconnects.
        WorldOffer::Keep
    } else {
        WorldOffer::Reload
    }
}

pub(crate) struct NetInnerState {
    offered_generation: u16,
    seed_reload: bool,
    run_transition: bool,
    last_position_sent: Option<Instant>,
    next_pressure_report: Instant,
    link_log: link::LinkLog,
    motion_log: motion_log::MotionLog,
    pressure_level: u32,
    guest_seed_correction: Option<((u64, u16), u64)>,
    connected_run: Option<(u64, u16)>,
    awaiting_host_offer: bool,
    pub(crate) ms: Option<MessageSocket<NoitaOutbound, NoitaInbound>>,
    world: WorldManager,
    des: DesManager,
    audio: Option<AudioManager>,
    local_mods: mod_list::LocalMods,
    explosion_data: Vec<ExplosionData>,
    had_a_disconnect: bool,
    flags: FxHashSet<String>,
}

impl NetInnerState {
    fn game_disconnected(&mut self, err: impl Display) {
        warn!("Lost game bridge: {err}");
        self.ms = None;
        self.connected_run = None;
        self.link_log.detach_game();
        self.run_transition = false;
        self.had_a_disconnect = true;
    }

    fn flush_game(&mut self) {
        if let Some(ws) = &mut self.ms
            && let Err(err) = ws.flush()
        {
            self.game_disconnected(err);
        }
    }

    pub(crate) fn try_ms_write(&mut self, data: &NoitaInbound) {
        if let Some(ws) = &mut self.ms
            && let Err(err) = ws.write(data)
        {
            self.game_disconnected(err);
        };
    }
    pub(crate) fn try_ws_write_option(&mut self, key: &str, value: impl ProxyOpt) {
        let mut buf = Vec::new();
        buf.push(2);
        value.write_opt(&mut buf, key);
        let message = NoitaInbound::RawMessage(buf);
        self.try_ms_write(&message);
    }
}

pub mod omni;

enum FlagType {
    Normal(String),
    Slow(String, usize),
    Moon(String, i32, i32, bool),
    Stevari(String, i32, i32),
}

/// Cap on the declared uncompressed size of a peer-supplied message.
///
/// `lz4_flex::decompress_size_prepended` reads the u32 length prefix and
/// allocates it *before* decompressing, so ~8 hostile bytes could request a
/// 4 GiB allocation. Read the prefix ourselves and reject implausible sizes.
const MAX_DECOMPRESSED_LEN: usize = 64 * 1024 * 1024;

fn decompress_bounded(data: &[u8]) -> Option<Vec<u8>> {
    let (size, rest) = lz4_flex::block::uncompressed_size(data).ok()?;
    if size > MAX_DECOMPRESSED_LEN {
        warn!("Rejecting message declaring {size} decompressed bytes");
        return None;
    }
    lz4_flex::decompress(rest, size).ok().filter(|body| body.len() == size)
}

fn get_flags(mut flags: String) -> Option<FlagType> {
    if flags.is_empty() {
        return None;
    }
    let tag = flags.remove(0);
    // `flags` is the payload of NetMsg::Flags, i.e. it comes from a peer. These
    // used to index c[1]..c[3] directly, so a short message panicked the net
    // thread; match on the split slice instead.
    let c: Vec<&str> = flags.split(' ').collect();
    match tag {
        '0' => Some(FlagType::Normal(flags)),
        '1' => match c.as_slice() {
            [slow, name, ..] => Some(FlagType::Slow(
                (*name).to_string(),
                slow.parse().unwrap_or_default(),
            )),
            _ => None,
        },
        '2' => match c.as_slice() {
            [x, y, flag, name, ..] => Some(FlagType::Moon(
                (*name).to_string(),
                x.parse().unwrap_or_default(),
                y.parse().unwrap_or_default(),
                *flag == "1",
            )),
            _ => None,
        },
        '3' => match c.as_slice() {
            [x, y, name, ..] => Some(FlagType::Stevari(
                (*name).to_string(),
                x.parse().unwrap_or_default(),
                y.parse().unwrap_or_default(),
            )),
            _ => None,
        },
        _ => None,
    }
}

/// A safer subset of Paths for use with NetManager
#[derive(Debug)]
pub struct NetManagerPaths {
    pub noita_quantew_install: PathBuf,
    pub noita_quantew_player_spritesheet: PathBuf,
    pub noita_save: Option<PathBuf>,
}

impl NetManagerPaths {
    pub fn try_from_paths(paths: &Paths) -> Option<NetManagerPaths> {
        let noita_quantew_install = paths.noita_quantew_install.as_ref()?;
        let noita_quantew_player_spritesheet = paths.noita_quantew_player_spritesheet.as_ref()?;
        let noita_save = paths.noita_save.as_ref();
        Some(NetManagerPaths {
            noita_quantew_install: noita_quantew_install.clone(),
            noita_quantew_player_spritesheet: noita_quantew_player_spritesheet.clone(),
            noita_save: noita_save.cloned(),
        })
    }
}

/// Local profile setting. Do not send it to the lobby as a game rule.
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum MotionRate {
    #[default]
    Auto,
    Hz20,
    Hz10,
    Hz5,
}

impl MotionRate {
    fn interval_ms(self) -> u8 {
        match self {
            Self::Auto => 0,
            Self::Hz20 => 50,
            Self::Hz10 => 100,
            Self::Hz5 => 200,
        }
    }
}

pub struct NetManagerInit {
    pub motion_rate: MotionRate,
    pub my_nickname: crate::util::local_name::LocalName,
    pub save_state: SaveState,
    pub paths: NetManagerPaths,
    pub player_png_desc: PlayerPngDesc,
    pub noita_port: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProtocolNotice {
    Incompatible,
    PeerPaused,
    HostPaused,
    RetryBlocked,
}

impl ProtocolNotice {
    pub(crate) fn allows_retry(self, failed: OmniPeerId, host: OmniPeerId) -> bool {
        failed == host && matches!(self, Self::HostPaused | Self::RetryBlocked)
    }
}

pub struct NetManager {
    pub peer: omni::PeerVariant,
    motion_interval_ms: AtomicU8,
    session: Mutex<session::Session>,
    pub(crate) link: link::Monitor,
    pub(crate) release_offer: Mutex<Option<crate::release_manifest::Release>>,
    pub(crate) protocol_notice: Mutex<Option<(OmniPeerId, ProtocolNotice)>>,
    pub(crate) recovering: AtomicBool,
    pub pending_settings: Mutex<GameSettings>,
    pub guest_settings_preview: Mutex<Option<GameSettings>>,
    preview_needs_broadcast: AtomicBool,
    pub settings: Mutex<GameSettings>,
    pub continue_running: AtomicBool,
    pub accept_local: AtomicBool,
    pub local_connected: AtomicBool,
    pub seed_retry_needed: AtomicBool,
    pub(crate) map_retry: Mutex<Option<(u16, u16)>>,
    pub resync_requested: AtomicBool,
    pub resync_relaunch: AtomicBool,
    pub stopped: AtomicBool,
    pub error: Mutex<Option<io::Error>>,
    pub init_settings: NetManagerInit,
    pub camera_pos: (AtomicI32, AtomicI32),
    pub player_pos: (AtomicI32, AtomicI32),
    pub enable_recorder: AtomicBool,
    pub end_run: AtomicBool,
    pub ban_list: Mutex<Vec<OmniPeerId>>,
    pub kick_list: Mutex<Vec<OmniPeerId>>,
    pub no_more_players: AtomicBool,
    pub no_chunkmap_to_players: AtomicBool,
    pub no_chunkmap: AtomicBool,
    pub dirty: AtomicBool,
    pub(crate) actual_noita_addr: OnceLock<SocketAddr>,
    pub(crate) active_mods: Mutex<mod_list::Selection>,
    pub(crate) integrity_local: Mutex<String>,
    integrity_peers: Mutex<HashMap<OmniPeerId, (String, Instant)>>,
    pub nicknames: Mutex<HashMap<OmniPeerId, String>>,
    pub minas: Mutex<HashMap<OmniPeerId, RgbaImage>>,
    new_desc: Mutex<Option<PlayerPngDesc>>,
    sprite_cache: Mutex<SpriteCache>,
    pub(crate) appearance_error: Mutex<Option<String>>,
    loopback_channel: (
        crossbeam::channel::Sender<NetMsg>,
        crossbeam::channel::Receiver<NetMsg>,
    ),
    pub audio: Mutex<AudioSettings>,
    pub(crate) audio_devices: Mutex<Option<(bool, bool)>>,
    push_to_talk: AtomicBool,
    is_dead: AtomicBool,
    is_polied: AtomicBool,
    is_cess: AtomicBool,
    duplicate: AtomicBool,
    pub back_out: AtomicBool,
    chunk_map: Mutex<world::map::MapInbox>,
    #[allow(clippy::type_complexity)]
    pub players_sprite: Mutex<FxHashMap<OmniPeerId, (Option<WorldPos>, bool, bool, RgbaImage)>>,
}

type RestoredWorld = (
    FxHashSet<String>,
    des::EntityStorage,
    FxHashMap<world::world_model::ChunkCoord, world::world_model::ChunkData>,
);

fn restore_world(
    save: &SaveState,
    is_host: bool,
    seed: u64,
    run: u16,
) -> io::Result<(u16, RestoredWorld)> {
    if is_host {
        save.restore(seed, run)
    } else {
        Ok(Default::default())
    }
}

impl NetManager {
    // The UI can keep its previous sample if a network tick holds the session.
    pub(crate) fn connection_health(&self) -> Option<Vec<PeerHealth>> {
        self.session
            .try_lock()
            .ok()
            .map(|s| s.health(Instant::now()))
    }

    pub fn new(peer: omni::PeerVariant, init: NetManagerInit, audio: AudioSettings) -> Arc<Self> {
        let integrity_local = crate::integrity::verify(&init.paths.noita_quantew_install);
        info!("Local EW integrity: {integrity_local}");
        Self {
            peer,
            session: Default::default(),
            link: Default::default(),
            release_offer: Default::default(),
            motion_interval_ms: AtomicU8::new(init.motion_rate.interval_ms()),
            protocol_notice: Default::default(),
            recovering: Default::default(),
            pending_settings: Mutex::new(GameSettings::default()),
            guest_settings_preview: Mutex::new(None),
            preview_needs_broadcast: AtomicBool::new(false),
            settings: Mutex::new(GameSettings::default()),
            continue_running: AtomicBool::new(true),
            accept_local: AtomicBool::new(false),
            local_connected: AtomicBool::new(false),
            seed_retry_needed: AtomicBool::new(false),
            map_retry: Default::default(),
            resync_requested: AtomicBool::new(false),
            resync_relaunch: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            error: Default::default(),
            init_settings: init,
            camera_pos: Default::default(),
            player_pos: Default::default(),
            enable_recorder: AtomicBool::new(false),
            end_run: AtomicBool::new(false),
            ban_list: Default::default(),
            kick_list: Default::default(),
            no_more_players: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            actual_noita_addr: OnceLock::new(),
            active_mods: Default::default(),
            integrity_local: Mutex::new(integrity_local),
            integrity_peers: Default::default(),
            nicknames: Default::default(),
            minas: Default::default(),
            new_desc: Default::default(),
            sprite_cache: Default::default(),
            appearance_error: Default::default(),
            loopback_channel: crossbeam::channel::unbounded(),
            audio: audio.into(),
            audio_devices: Mutex::new(None),
            push_to_talk: Default::default(),
            is_dead: Default::default(),
            is_polied: Default::default(),
            is_cess: Default::default(),
            duplicate: Default::default(),
            back_out: Default::default(),
            chunk_map: Default::default(),
            players_sprite: Default::default(),
            no_chunkmap_to_players: AtomicBool::new(true),
            no_chunkmap: AtomicBool::new(true),
        }
        .into()
    }

    pub(crate) fn integrity_status(&self, peer: OmniPeerId) -> &'static str {
        let local = self.integrity_local.lock().unwrap();
        if peer == self.peer.my_id() {
            return crate::integrity::classify(&local, Some(&local));
        }
        let peers = self.integrity_peers.lock().unwrap();
        crate::integrity::classify(&local, peers.get(&peer).map(|p| p.0.as_str()))
    }

    pub(crate) fn refresh_integrity(&self) -> bool {
        let report = crate::integrity::verify(&self.init_settings.paths.noita_quantew_install);
        let matching = crate::integrity::matches_embedded_proof(&report);
        let mut local = self.integrity_local.lock().unwrap();
        if *local != report {
            info!("Local EW integrity changed: {report}");
            *local = report.clone();
            drop(local);
            self.broadcast(
                &NetMsg::IntegrityV1 { proof: report },
                Reliability::Reliable,
            );
        }
        matching
    }

    fn forward_integrity(&self, state: &mut NetInnerState, peer: OmniPeerId) {
        let status = self.integrity_status(peer);
        state.try_ms_write(&ws_encode_proxy("foxy_integrity", format!("{} {}", peer.as_hex(), status)));
    }

    pub(crate) fn update_pending_settings(&self, new_settings: &GameSettings) -> bool {
        if !self.is_host() {
            return false;
        }
        // end_run locks pending first; use the same order when both locks are needed.
        let mut pending = self.pending_settings.lock().unwrap();
        let active = self.settings.lock().unwrap();
        let mut candidate = new_settings.clone();
        candidate.progress.clone_from(&active.progress);
        candidate.world_num = active.world_num;
        if candidate.use_constant_seed {
            candidate.seed = normalize_fixed_seed(candidate.seed);
        } else {
            candidate.seed = active.seed;
        }
        if *pending == candidate {
            return false;
        }
        let changed_for_next_run = !active.same_run_rules(&candidate);
        *pending = candidate;
        self.dirty.store(changed_for_next_run, Ordering::Relaxed);
        self.preview_needs_broadcast.store(true, Ordering::Release);
        true
    }

    fn game_settings_preview_packet(&self) -> NetMsg {
        let pending = self.pending_settings.lock().unwrap();
        let active = self.settings.lock().unwrap();
        let settings = if active.same_run_rules(&pending) {
            None
        } else {
            let mut preview = pending.clone();
            preview.progress.clear();
            Some(preview)
        };
        NetMsg::GameSettingsPreview { settings }
    }

    pub(crate) fn update_lobby_data(&self, data: LobbyExtraData) {
        match &self.peer {
            omni::PeerVariant::Tangled(_) => {}
            omni::PeerVariant::Steam(steam_peer) => {
                steam_peer.update_lobby_data(data);
            }
        }
    }

    pub(crate) fn send(&self, peer: OmniPeerId, msg: &NetMsg, reliability: Reliability) {
        if peer == self.peer.my_id() {
            // Shortcut for sending stuff to myself
            let _ = self.loopback_channel.0.send(msg.clone());
        } else {
            self.enqueue(Some(peer), msg, reliability);
        }
    }

    pub(crate) fn broadcast(&self, msg: &NetMsg, reliability: Reliability) {
        self.enqueue(None, msg, reliability);
    }

    fn local_desc(&self) -> PlayerPngDesc {
        self.new_desc
            .lock()
            .unwrap()
            .unwrap_or(self.init_settings.player_png_desc)
    }

    fn render_player(&self, id: OmniPeerId, desc: PlayerPngDesc) -> io::Result<()> {
        // Encode PNGs and stage files outside the locks used by the map and GUI.
        let icon = self.sprite_cache.lock().unwrap().apply(
            &self.init_settings.paths.noita_quantew_install,
            id,
            desc,
            id == self.peer.host_id(),
        )?;
        if let Some(icon) = icon {
            self.players_sprite
                .lock()
                .unwrap()
                .entry(id)
                .and_modify(|entry| entry.3 = icon.clone())
                .or_insert_with(|| (None, false, false, icon.clone()));
            self.minas.lock().unwrap().insert(id, icon);
        }
        Ok(())
    }

    fn try_appearance(&self, id: OmniPeerId, desc: PlayerPngDesc) -> bool {
        if let Err(e) = self.render_player(id, desc) {
            warn!("Could not render player {id}: {e}");
            *self.appearance_error.lock().unwrap() = Some(format!("{id} / {e}"));
            return false;
        }
        true
    }

    pub fn new_desc(&self, desc: PlayerPngDesc) {
        if !self.try_appearance(self.peer.my_id(), desc) {
            return;
        }
        if let Err(e) = crate::player_cosmetics::set_markers(
            &self.init_settings.paths.noita_quantew_install,
            desc.cosmetics,
        ) {
            *self.appearance_error.lock().unwrap() = Some(e.to_string());
            return;
        }
        *self.new_desc.lock().unwrap() = Some(desc);
        *self.appearance_error.lock().unwrap() = None;
        self.broadcast(
            &NetMsg::PlayerColor(
                desc,
                self.is_host(),
                Some(self.peer.my_id()),
                self.init_settings.my_nickname.get().to_owned(),
            ),
            Reliability::Reliable,
        );
    }

    pub(crate) fn start_inner(
        self: Arc<NetManager>,
        player_path: PathBuf,
        mut kind: Option<LobbyKind>,
    ) -> io::Result<()> {
        // Check the entire host snapshot before publishing the local port.
        // Guests must never inherit terrain, entities or flags from a past host run.
        let (seed, run) = {
            let settings = self.settings.lock().unwrap();
            (settings.seed, settings.world_num)
        };
        let (restored_generation, (flags, entities, chunks)) =
            restore_world(&self.init_settings.save_state, self.is_host(), seed, run)?;
        let local_server = bridge::listen(
            env::var_os("NP_NOITA_ADDR").as_deref(),
            self.init_settings.noita_port,
            env::var_os("NP_ALLOW_REUSE_ADDR").is_some(),
        )?;
        let _cache_lease = crate::player_cosmetics::prepare(
            &self.init_settings.paths.noita_quantew_install,
            &player_path,
            self.local_desc().cosmetics,
        )?;
        self.render_player(self.peer.my_id(), self.local_desc())?;

        let address = local_server.local_addr()?;
        self.actual_noita_addr
            .set(address)
            .map_err(|_| io::Error::other("Noita bridge already active"))?;
        info!("Actual Noita port: {}", address.port());

        if self.is_host() {
            self.accept_local.store(true, Ordering::Relaxed);
        }

        let is_host = self.is_host();
        info!("Is host: {is_host}");
        let mut session =
            session::Session::new(self.peer.host_id(), is_host, rand::random(), rand::random());
        if restored_generation > 0 {
            session.enter_biome(restored_generation, Instant::now());
            info!("Restored NG+ map {restored_generation} before lobby admission");
        }
        *self.session.lock().unwrap() = session;

        let audio_settings = self.audio.lock().unwrap().clone();
        let audio_state = if !audio_settings.disabled {
            let manager = AudioManager::new(&audio_settings);
            *self.audio_devices.lock().unwrap() = Some(manager.device_status());
            Some(manager)
        } else {
            None
        };

        let world = WorldManager::with_terrain(
            is_host,
            self.peer.my_id(),
            self.init_settings.save_state.clone(),
            run,
            chunks,
        );
        let mut state = NetInnerState {
            offered_generation: restored_generation,
            ms: None,
            seed_reload: false,
            run_transition: false,
            last_position_sent: None,
            next_pressure_report: Instant::now(),
            link_log: Default::default(),
            motion_log: Default::default(),
            pressure_level: 0,
            guest_seed_correction: None,
            connected_run: None,
            awaiting_host_offer: false,
            world,
            explosion_data: Vec::new(),
            des: DesManager::from_state(entities),
            had_a_disconnect: false,
            flags,
            audio: audio_state,
            local_mods: mod_list::LocalMods::read(self.init_settings.paths.noita_save.as_deref()),
        };
        let mut last_iter = Instant::now();
        let mut pending_bridge = bridge::Pending::default();
        // Coalesce rapid edits (e.g. dragging a slider).
        let mut next_preview_send = last_iter;
        self.nicknames
            .lock()
            .unwrap()
            .insert(self.peer.my_id(), self.init_settings.my_nickname.get().to_owned());
        let local_name = &self.init_settings.my_nickname;
        let mut next_lookup = local_name.pending().then_some(last_iter);
        while self.continue_running.load(Ordering::Relaxed) {
            if next_lookup.is_some_and(|due| last_iter >= due) {
                if let Some(name) = local_name.refresh() {
                    next_lookup = None;
                    self.nicknames.lock().unwrap().insert(self.peer.my_id(), name.to_owned());
                    state.try_ws_write_option("name", name);
                    self.broadcast(
                        &NetMsg::PlayerColor(self.local_desc(), self.is_host(), None, name.to_owned()),
                        Reliability::Reliable,
                    );
                } else {
                    next_lookup = Some(last_iter + Duration::from_secs(1));
                }
            }
            if let Some(k) = kind
                && let Some(n) = self.peer.lobby_id()
            {
                let c = crate::lobby_code::LobbyCode { kind: k, code: n };
                info!("Lobby ID: {}", c.serialize());
                kind = None
            }
            if self.end_run.swap(false, Ordering::Relaxed) && self.is_host() && !state.run_transition {
                self.end_run(&mut state, EndSource::HostButton);
            }
            self.local_connected
                .store(state.ms.is_some(), Ordering::Relaxed);
            if self.resync_requested.swap(false, Ordering::AcqRel) {
                // A GUI click can arrive after the host has already resumed.
                // Never tear down a healthy game for an obsolete warning.
                let host = self.peer.host_id();
                let notice = *self.protocol_notice.lock().unwrap();
                if !self.is_host()
                    && notice.is_some_and(|(id, kind)| kind.allows_retry(id, host))
                    && !self.rebind_game(&mut state)
                {
                    *self.protocol_notice.lock().unwrap() = Some((host, ProtocolNotice::RetryBlocked));
                }
            }
            self.apply_moderation(&mut state);
            let mut busy = self.receive_transport(&mut state);
            if self.back_out.load(Ordering::Relaxed) {
                break;
            }
            // Apply this turn's suspensions and host offers before admitting a new game.
            let now = Instant::now();
            if let Some((stream, addr)) = pending_bridge.poll(&local_server, now, || {
                state.ms.is_none() && !state.had_a_disconnect
                    && self.accept_local.load(Ordering::SeqCst)
                    && self.session.lock().unwrap().can_attach_at(now)
            }) {
                info!("New stream incoming from {}", addr);
                stream.set_nodelay(true).ok();
                stream.set_nonblocking(false).ok();
                state.ms = MessageSocket::new(stream)
                    .inspect_err(|e| error!("Could not init websocket: {:?}", e))
                    .ok();
                if state.ms.is_some() {
                    state.local_mods = mod_list::LocalMods::read(self.init_settings.paths.noita_save.as_deref());
                    self.on_ms_connection(&mut state);
                }
            }
            for net_msg in self.loopback_channel.1.try_iter().take(ingress::LOCAL_TURN) {
                self.clone()
                    .handle_net_msg(&mut state, self.peer.my_id(), net_msg);
            }
            busy |= !self.loopback_channel.1.is_empty();
            let mut turn = ingress::GameTurn::new(Instant::now());
            while let Some(ws) = &mut state.ms {
                if state.seed_reload {
                    break;
                }
                if !turn.available(Instant::now()) {
                    busy = true;
                    break;
                }
                let msg = ws.try_read();
                match msg {
                    Ok(Some(msg)) => {
                        if !state.awaiting_host_offer && !state.run_transition {
                            self.handle_mod_message_2(msg, &mut state);
                        }
                    }
                    Ok(None) => break,
                    Err(err) => {
                        state.game_disconnected(err);
                    }
                }
            }
            // A game action received this turn can leave on this same poll.
            // Poll during rebind and world changes too: they need handshakes.
            self.poll_transport(&mut state);
            if self.back_out.load(Ordering::Relaxed) {
                break;
            }
            if std::mem::take(&mut state.seed_reload) {
                state.flush_game();
                self.reset_voice(&mut state);
                // Restart only Noita, never the multiplayer lobby.
                state.ms = None;
                state.connected_run = None;
                state.link_log.detach_game();
                state.run_transition = false;
                state.awaiting_host_offer = false;
                self.local_connected.store(false, Ordering::Relaxed);
                self.seed_retry_needed.store(true, Ordering::Relaxed);
                continue;
            }
            if Instant::now() >= state.next_pressure_report {
                self.update_pressure(&mut state);
            }
            if state.awaiting_host_offer {
                state.flush_game();
                if let Some(voice) = &mut state.audio {
                    voice.poll(false, 0);
                }
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            for msg in state.world.get_emitted_msgs() {
                self.do_message_request(msg)
            }
            state.world.update();

            let updates = state.world.get_noita_updates();
            for update in updates {
                state.try_ms_write(&ws_encode_proxy_bin(0, &update));
            }
            if let Some(area) = state.world.next_sample(Instant::now()) {
                state.try_ms_write(&ws_encode_proxy_bin(3, area.as_bytes()));
            }

            if state.had_a_disconnect {
                self.reset_voice(&mut state);
                state.world.game_closed();
                for msg in state.world.get_emitted_msgs() {
                    self.do_message_request(msg);
                }
                self.broadcast(&NetMsg::NoitaDisconnected, Reliability::Reliable);
                if self.is_host() {
                    state.des.noita_disconnected(self.peer.my_id());
                    state.world.save_state.report(state.persist_group());
                }
                state.had_a_disconnect = false;
            }

            let des_pending = state.des.pending_messages();
            for (dest, msg) in des_pending {
                self.send(dest, &NetMsg::ForwardProxyToDes(msg), Reliability::Reliable);
            }

            if let Some(voice) = &mut state.audio {
                let audio = self.audio.lock().unwrap();
                let open = !audio.disabled
                    && !audio.mute_in
                    && (!audio.mute_in_while_dead || !self.is_dead.load(Ordering::Relaxed))
                    && (!audio.mute_in_while_polied
                        || !self.is_polied.load(Ordering::Relaxed)
                        || self.is_dead.load(Ordering::Relaxed))
                    && (!audio.push_to_talk || self.push_to_talk.load(Ordering::Relaxed))
                    && !self.is_cess.load(Ordering::Relaxed)
                    && audio.global_input_volume.is_finite()
                    && audio.global_input_volume > 0.0;
                let audio_data = voice.poll(open, state.pressure_level);
                if !audio_data.is_empty() {
                    let (x, y) = if audio.player_position {
                        (
                            self.player_pos.0.load(Ordering::Relaxed),
                            self.player_pos.1.load(Ordering::Relaxed),
                        )
                    } else {
                        (
                            self.camera_pos.0.load(Ordering::Relaxed),
                            self.camera_pos.1.load(Ordering::Relaxed),
                        )
                    };
                    let data = NetMsg::AudioData(
                        audio_data,
                        audio.global,
                        x,
                        y,
                        audio.global_input_volume.min(8.0),
                    );
                    if audio.loopback {
                        self.send(self.peer.my_id(), &data, Reliability::Reliable)
                    }
                    self.broadcast(&data, Reliability::Unreliable);
                }
            }
            self.pump_map(&mut state.world);
            if self.is_host()
                && Instant::now() >= next_preview_send
                && self.preview_needs_broadcast.swap(false, Ordering::AcqRel)
            {
                self.broadcast(&self.game_settings_preview_packet(), Reliability::Reliable);
                next_preview_send = Instant::now() + Duration::from_millis(200);
            }
            // Expose the committed inbound prefix to Noita before sleeping.
            // An exhausted read turn can resume as soon as every other
            // subsystem has had a chance to run.
            state.flush_game();
            let min_update_time = Duration::from_millis(8);
            let elapsed = last_iter.elapsed();
            if !busy && elapsed < min_update_time {
                let timeout = min_update_time - elapsed;
                // The bridge already has a reader thread. An action can
                // start the next ordinary turn without an extra timer tick.
                // Keep the idle bound so remote traffic, voice and map work
                // are still polled when the local game is paused.
                if let Some(game) = &state.ms {
                    game.wait_readable(timeout);
                } else {
                    thread::sleep(timeout);
                }
            }
            last_iter = Instant::now();
        }
        Ok(())
    }
    fn peer_joined(&self, state: &mut NetInnerState, id: OmniPeerId) {
        if !self.is_host() && id == self.peer.host_id() && state.ms.is_some() {
            state.awaiting_host_offer = true;
        }
        info!("Peer connected {id}");
        if self.peer.my_id() == self.peer.host_id() {
            info!("Sending start game message");
            let generation = self.session.lock().unwrap().generation();
            let settings = self.settings.lock().unwrap().clone();
            self.send(
                id,
                &NetMsg::initial_world(settings, generation),
                Reliability::Reliable,
            );
            if id != self.peer.my_id() {
                self.send(
                    id,
                    &self.game_settings_preview_packet(),
                    Reliability::Reliable,
                );
            }
        }
        if id != self.peer.my_id() {
            self.send(
                id,
                &NetMsg::IntegrityV1 {
                    proof: self.integrity_local.lock().unwrap().clone(),
                },
                Reliability::Reliable,
            );
            // Create temporary appearance files for new player.
            self.try_appearance(id, PlayerPngDesc::default());
            info!("Sending PlayerColor to {id}");
            self.send(
                id,
                &NetMsg::PlayerColor(
                    self.local_desc(),
                    self.is_host(),
                    Some(self.peer.my_id()),
                    self.init_settings.my_nickname.get().to_owned(),
                ),
                Reliability::Reliable,
            );
            if self.is_host() && !self.no_chunkmap_to_players.load(Ordering::Relaxed) {
                let palette = self.chunk_map.lock().unwrap().palette();
                if let Some(colors) = palette {
                    self.send(id, &NetMsg::MatData(colors), Reliability::Reliable);
                }
            }
        }
        self.session
            .lock()
            .unwrap()
            .announce_biome(id, Instant::now());
        self.broadcast(&NetMsg::Welcome, Reliability::Reliable);
        state.try_ms_write(&ws_encode_proxy("join", id.as_hex()));
    }

    fn peer_departed(&self, state: &mut NetInnerState, id: OmniPeerId) {
        self.clear_protocol_notice(id);
        if let Some(audio) = &mut state.audio {
            audio.departed(id);
        }
        self.integrity_peers.lock().unwrap().remove(&id);
        self.active_mods.lock().unwrap().forget(id);
        state.local_mods.forget(id);
        self.sprite_cache.lock().unwrap().forget(id);
        self.players_sprite.lock().unwrap().remove(&id);
        self.minas.lock().unwrap().remove(&id);
        self.nicknames.lock().unwrap().remove(&id);
        state.try_ms_write(&ws_encode_proxy("foxy_integrity", format!("{} offline", id.as_hex())));
        state.try_ms_write(&ws_encode_proxy("leave", id.as_hex()));
        state.world.handle_peer_left(id);
        state.des.noita_disconnected(id);
        state.try_ms_write(&NoitaInbound::ProxyToDes(ProxyToDes::RemoveEntities(
            id.into(),
        )));
        if id == self.peer.host_id() {
            self.back_out.store(true, Ordering::Relaxed)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_net_msg(
        self: Arc<NetManager>,
        state: &mut NetInnerState,
        src: OmniPeerId,
        net_msg: NetMsg,
    ) {
        if !net_msg.allowed_route(src, self.peer.host_id(), self.peer.my_id()) {
            warn!("Rejected {} with incompatible sender or destination", net_msg.traffic_kind());
            return;
        }
        if let NetMsg::ReleaseOffer { signed } = &net_msg {
            if let Ok(offer) = crate::release_manifest::Release::parse(signed) {
                let mut slot = self.release_offer.lock().unwrap();
                if offer.newer()
                    && slot.as_ref().is_none_or(|old| offer.order() > old.order())
                {
                    info!("Host offered signed Foxy Noita Co-op {}", offer.version);
                    *slot = Some(offer);
                }
            }
            return;
        }
        if let NetMsg::IntegrityV1 { proof } = &net_msg {
            if src == self.peer.my_id() || !self.peer.iter_peer_ids().contains(&src)
                || !crate::integrity::valid_proof(proof) { return; }
            let mut peers = self.integrity_peers.lock().unwrap();
            let now=Instant::now();
            if peers.get(&src).is_some_and(|(old, last)| old == proof || now.duration_since(*last) < Duration::from_secs(1)) { return; }
            peers.insert(src, (proof.clone(), now));
            drop(peers);
            let status = self.integrity_status(src);
            info!("EW integrity peer {src}: {status}");
            self.forward_integrity(state, src);
            return;
        }
        if (state.seed_reload || state.run_transition) && net_msg.is_run_payload() {
            return;
        }
        if state.awaiting_host_offer && !(src == self.peer.host_id() && net_msg.is_world_offer()) {
            return;
        }
        match net_msg {
            NetMsg::AudioData(data, global, tx, ty, vol) => {
                let Some(state_audio) = &mut state.audio else {
                    return;
                };
                if self.is_cess.load(Ordering::Relaxed) {
                    return;
                }
                let audio = self.audio.lock().unwrap();
                let pos = if audio.player_position {
                    (
                        self.player_pos.0.load(Ordering::Relaxed),
                        self.player_pos.1.load(Ordering::Relaxed),
                    )
                } else {
                    (
                        self.camera_pos.0.load(Ordering::Relaxed),
                        self.camera_pos.1.load(Ordering::Relaxed),
                    )
                };
                state_audio.play_audio(&audio, pos, src, &data, global, (tx, ty), vol);
            }
            NetMsg::PlayerPosition(x, y, is_dead, does_exist) => {
                let map = &mut self.players_sprite.lock().unwrap();
                map.entry(src).and_modify(|(w, b, d, _)| {
                    *w = Some(WorldPos::from((x, y)));
                    *b = is_dead;
                    *d = does_exist
                });
            }
            NetMsg::MapCredit { view, count } => state.world.map_credit(src, view, count),
            NetMsg::MapWindow { view, tiles } => {
                self.chunk_map.lock().unwrap().receive(view, tiles)
            }
            NetMsg::Biome { .. } => {} // Consumed by the ordered FEW5 stream.
            NetMsg::MapData(_) => {} // Legacy vector only. FEW5 requires a receiver-issued window.
            NetMsg::MatData(colors) => {
                let mut inbox = self.chunk_map.lock().unwrap();
                // Palette also announces the start of a fresh host map.
                inbox.reset();
                inbox.colors(colors);
            }
            NetMsg::RequestMods => {
                if let Some(reply) = state.local_mods.reply(src, Instant::now()) {
                    self.send(src, &reply, Reliability::Reliable);
                }
            }
            NetMsg::Mods { mods } => self.active_mods.lock().unwrap().receive(src, mods),
            NetMsg::Welcome => {}
            NetMsg::IntegrityV1 { .. } | NetMsg::ReleaseOffer { .. } => {}, // handled above, including pre-game sessions
            NetMsg::PeerDisconnected { id } => {
                info!("player kicked: {}", id);
                state.try_ms_write(&ws_encode_proxy("leave", id.as_hex()));
                state.world.handle_peer_left(id);
            }
            NetMsg::EndRun => {
                if !self.is_host() && src == self.peer.host_id() && !state.run_transition {
                    state.try_ms_write(&ws_encode_proxy("end_run", self.peer.my_id().to_string()));
                    // A detached game has no closing socket that could
                    // release a transition fence before the next offer.
                    state.run_transition = state.ms.is_some();
                    state.awaiting_host_offer = true;
                    self.accept_local.store(false, Ordering::SeqCst);
                }
            }
            NetMsg::GameSettingsPreview { settings } => {
                // The preview belongs only to the GUI. Never apply it to Noita or
                // reset a run, and never accept a prediction from a guest.
                if !self.is_host() && src == self.peer.host_id() {
                    *self.guest_settings_preview.lock().unwrap() = settings;
                }
            }
            NetMsg::StartGame { .. } | NetMsg::ResumeGame { .. } => {
                if src != self.peer.host_id() {
                    return;
                }
                let (mut settings, init, generation) = match net_msg {
                    NetMsg::StartGame { settings, init } => (settings, init, 0),
                    NetMsg::ResumeGame {
                        settings,
                        generation,
                    } => (settings, true, generation),
                    _ => unreachable!(),
                };
                state.offered_generation = generation;
                state.awaiting_host_offer = false;
                let current = {
                    let current = self.settings.lock().unwrap();
                    (current.seed, current.world_num)
                };
                let advertised = (settings.seed, settings.world_num);
                if let Some((old_offer, actual)) = state.guest_seed_correction {
                    if old_offer == advertised {
                        settings.seed = actual;
                    } else {
                        state.guest_seed_correction = None;
                    }
                }
                let offered = (settings.seed, settings.world_num);
                let local = state.connected_run.unwrap_or(offered);
                match world_offer(
                    state.ms.is_some() && state.connected_run.is_some(),
                    init,
                    local,
                    offered,
                ) {
                    WorldOffer::Reload => {
                        warn!("Host world changed ({local:?} -> {offered:?}); restart Noita, lobby kept");
                        state.seed_reload = true;
                    }
                    WorldOffer::Keep => {
                        self.accept_local.store(true, Ordering::SeqCst);
                        // The normal Lua welcome requests an up-to-date inventory,
                        // perks and player state. Reissue it in both directions
                        // after host-confirmed reconnect, without restarting Noita.
                        // bitser.dumps({key="welcome", value=nil}) in bundled Lua.
                        const WELCOME: &[u8] = &[0xf0, 0x1b, 0x1c, 0xc3, b'k', b'e', b'y',
                            0xc7, b'w', b'e', b'l', b'c', b'o', b'm', b'e'];
                        state.try_ms_write(&ws_encode_mod(src, WELCOME));
                        self.broadcast(&NetMsg::ModRaw { data: WELCOME.to_vec() }, Reliability::Reliable);
                        return;
                    }
                    WorldOffer::Apply => {}
                }
                // A new host-selected run is not a network failure. Forget
                // unsent packets from the previous world, but preserve lobby control.
                if current != offered {
                    if state.ms.is_some() && !init {
                        if !state.run_transition {
                            state.try_ms_write(&ws_encode_proxy("end_run", self.peer.my_id().to_string()));
                        }
                        state.run_transition = true;
                    }
                }
                if state.ms.is_none() {
                    state.run_transition = false;
                }
                *self.guest_settings_preview.lock().unwrap() = None;
                *self.settings.lock().unwrap() = settings;
                info!("Settings updated");
                self.admit_game(state);
                state.world.reset_for_run(offered.1);
                state.des.reset();
                state.flags.clear();
            }
            NetMsg::PlayerFrame { data } => {
                state.try_ms_write(&ws_from_peer(src, &data, 5));
            }
            NetMsg::SkinAsset { data } => {
                state.try_ms_write(&ws_from_peer(src, &data, 4));
            }
            NetMsg::ModRaw { data } => {
                state.try_ms_write(&ws_encode_mod(src, &data));
            }
            NetMsg::ModCompressed { data } => {
                if let Some(decompressed) = decompress_bounded(&data) {
                    state.try_ms_write(&ws_encode_mod(src, &decompressed));
                }
            }
            NetMsg::WorldMessage(msg) => state.world.handle_msg(src, msg),
            NetMsg::PlayerColor(rgb, _, pong, name) => {
                self.try_appearance(src, rgb);
                let label = {
                    let mut names = self.nicknames.lock().unwrap();
                    let changed = names.get(&src) != Some(&name);
                    let label = (changed && state.ms.is_some()).then(|| peer_label(src, &name));
                    names.insert(src, name);
                    label
                };
                if let Some(label) = label {
                    state.try_ms_write(&label);
                }
                if let Some(id) = pong
                    && id != self.peer.my_id()
                {
                    self.send(
                        id,
                        &NetMsg::PlayerColor(
                            self.local_desc(),
                            self.is_host(),
                            None,
                            self.init_settings.my_nickname.get().to_owned(),
                        ),
                        Reliability::Reliable,
                    );
                }
            }
            NetMsg::Kick => self.back_out.store(true, Ordering::Relaxed),
            NetMsg::RemoteMsg(remote_message) => self.handle_remote_msg(state, src, remote_message),
            NetMsg::ForwardDesToProxy(des_to_proxy) => {
                state.des.handle_noita_msg(src, des_to_proxy)
            }
            NetMsg::ForwardProxyToDes(proxy_to_des) => {
                state.try_ms_write(&NoitaInbound::ProxyToDes(proxy_to_des));
            }
            NetMsg::NoitaDisconnected => {
                state.des.noita_disconnected(src);
                state.try_ms_write(&NoitaInbound::ProxyToDes(ProxyToDes::RemoveEntities(
                    src.into(),
                )));
                state.try_ms_write(&ws_encode_proxy("dc", src.as_hex()));
            }
            NetMsg::Flags(flags) => {
                if let Some(flag) = get_flags(flags) {
                    match flag {
                        FlagType::Normal(flag) => {
                            let new = self.duplicate.load(Ordering::Relaxed)
                                || state.flags.insert(flag.clone());
                            self.send(
                                src,
                                &NetMsg::RespondFlagNormal(flag, new),
                                Reliability::Reliable,
                            )
                        }
                        FlagType::Slow(flag, ent) => {
                            let new =
                                self.duplicate.load(Ordering::Relaxed) || state.flags.insert(flag);
                            self.send(
                                src,
                                &NetMsg::RespondFlagSlow(ent, new),
                                Reliability::Reliable,
                            )
                        }
                        FlagType::Moon(flag, x, y, b) => {
                            let new =
                                self.duplicate.load(Ordering::Relaxed) || state.flags.insert(flag);
                            if new {
                                self.send(
                                    src,
                                    &NetMsg::RespondFlagMoon(x, y, b),
                                    Reliability::Reliable,
                                )
                            }
                        }
                        FlagType::Stevari(flag, x, y) => {
                            let new =
                                self.duplicate.load(Ordering::Relaxed) || state.flags.insert(flag);
                            if new {
                                self.broadcast(
                                    &NetMsg::RespondFlagStevari(x, y, src),
                                    Reliability::Reliable,
                                );
                                self.send(
                                    self.peer.my_id(),
                                    &NetMsg::RespondFlagStevari(x, y, src),
                                    Reliability::Reliable,
                                )
                            }
                        }
                    }
                }
            }
            NetMsg::RespondFlagNormal(flag, new) => {
                state.try_ms_write(&ws_encode_proxy("normal_flag", format!("{flag} {new}")));
            }
            NetMsg::RespondFlagSlow(ent, new) => {
                state.try_ms_write(&ws_encode_proxy("slow_flag", format!("{ent} {new}")));
            }
            NetMsg::RespondFlagMoon(x, y, b) => {
                state.try_ms_write(&ws_encode_proxy(
                    "moon_flag",
                    format!("{x} {y}{}", if b { "1" } else { "0" }),
                ));
            }
            NetMsg::RespondFlagStevari(x, y, id) => {
                state.try_ms_write(&ws_encode_proxy(
                    "stevari_flag",
                    format!("{x} {y}{}", if id == self.peer.my_id() { "1" } else { "0" }),
                ));
            }
        }
    }
    fn handle_remote_msg(
        &self,
        state: &mut NetInnerState,
        src: OmniPeerId,
        message: RemoteMessage,
    ) {
        state.try_ms_write(&NoitaInbound::RemoteMessage {
            source: src.into(),
            message,
        });
    }

    fn do_message_request(&self, request: impl Into<MessageRequest<NetMsg>>) {
        let request: MessageRequest<NetMsg> = request.into();
        match request.dst {
            Destination::Peers(peers) => {
                for peer in peers {
                    self.send(peer, &request.msg, request.reliability);
                }
            }
            Destination::Peer(peer) => {
                self.send(peer, &request.msg, request.reliability);
            }
            Destination::Host => {
                self.send(self.peer.host_id(), &request.msg, request.reliability);
            }
            Destination::Broadcast => self.broadcast(&request.msg, request.reliability),
        }
    }

    fn on_ms_connection(self: &Arc<NetManager>, state: &mut NetInnerState) {
        self.seed_retry_needed.store(false, Ordering::Relaxed);
        *self.map_retry.lock().unwrap() = None;
        self.resync_relaunch.store(false, Ordering::Relaxed);
        state.run_transition = false;
        state.last_position_sent = None;
        state.pressure_level = self.session.lock().unwrap().stats(Instant::now()).pressure;
        state.try_ws_write_option("foxy_recovering", self.recovering.load(Ordering::Relaxed));
        state.try_ws_write_option("foxy_net_pressure", state.pressure_level);
        info!("New stream connected");

        let settings = self.settings.lock().unwrap();
        state.connected_run = Some((settings.seed, settings.world_num));
        if self.is_host() {
            state.record_run(settings.seed, settings.world_num);
        }
        let def = DefaultSettings::default();
        state.try_ms_write(&ws_encode_proxy("seed", settings.seed));
        let my_id = self.peer.my_id();
        state.try_ms_write(&ws_encode_proxy("peer_id", format!("{:016x}", my_id.0)));
        state.try_ms_write(&ws_encode_proxy(
            "host_id",
            format!("{:016x}", self.peer.host_id().0),
        ));
        self.forward_integrity(state, my_id);
        let admitted = self.session.lock().unwrap().participants(false);
        for id in admitted {
            self.forward_integrity(state, id);
            let label = self.nicknames.lock().unwrap().get(&id).map(|name| peer_label(id, name));
            if let Some(label) = label {
                state.try_ms_write(&label);
            }
            state.try_ms_write(&ws_encode_proxy("join", id.as_hex()));
        }
        state.try_ws_write_option("name", self.init_settings.my_nickname.get());
        state.try_ws_write_option("world_num", settings.world_num as u32);
        state.try_ws_write_option("seed_guard_v1", true);
        let mode = settings.game_mode.unwrap_or(def.game_mode);
        let dont_run = matches!(mode, GameMode::LocalHealth(LocalHealthMode::Alternate | LocalHealthMode::HeartOnly))
            && settings
                .local_health_alternate_dont_run
                .unwrap_or(def.local_health_alternate_dont_run);
        let share_gold = settings.share_gold.unwrap_or(def.share_gold);
        info!("Applied Noita rules mode={mode} dont_run={dont_run} share_gold={share_gold}");
        state.try_ws_write_option(
            "friendly_fire",
            settings.friendly_fire.unwrap_or(def.friendly_fire)
                || mode == GameMode::LocalHealth(LocalHealthMode::PvP),
        );
        state.try_ws_write_option("share_gold", share_gold);
        state.try_ws_write_option(
            "same_loadout",
            settings.same_loadout.unwrap_or(def.same_loadout),
        );
        state.try_ws_write_option(
            "home_on_players",
            settings.home_on_players.unwrap_or(def.home_on_players),
        );
        state.try_ws_write_option("debug", settings.debug_mode.unwrap_or(def.debug_mode));
        if self.is_host() {
            self.duplicate.store(
                settings.duplicate.unwrap_or(def.duplicate),
                Ordering::Relaxed,
            );
        }
        state.try_ws_write_option(
            "randomize_perks",
            settings.randomize_perks.unwrap_or(def.randomize_perks),
        );
        state.try_ws_write_option(
            "enemy_hp_scale",
            settings.enemy_hp_mult.unwrap_or(def.enemy_hp_mult),
        );
        state.try_ws_write_option("game_mode", mode);
        if let GameMode::LocalHealth(mode) = mode {
            match mode {
                LocalHealthMode::Normal => {
                    state.try_ws_write_option(
                        "global_hp_loss",
                        settings.global_hp_loss.unwrap_or(def.global_hp_loss),
                    );
                    state.try_ws_write_option(
                        "physics_damage",
                        settings.physics_damage.unwrap_or(def.physics_damage),
                    );
                    state.try_ws_write_option(
                        "no_material_damage",
                        settings
                            .no_material_damage
                            .unwrap_or(def.no_material_damage),
                    );
                    state.try_ws_write_option(
                        "health_lost_on_revive",
                        settings
                            .health_lost_on_revive
                            .unwrap_or(def.health_lost_on_revive),
                    );
                }
                LocalHealthMode::PermaDeath => state.try_ws_write_option("perma_death", true),
                LocalHealthMode::Alternate | LocalHealthMode::HeartOnly => {
                    state.try_ws_write_option("no_notplayer", true);
                    state.try_ws_write_option("heart_no_ghost", mode == LocalHealthMode::HeartOnly);
                    state.try_ws_write_option(
                        "global_hp_loss",
                        settings.global_hp_loss.unwrap_or(def.global_hp_loss),
                    );
                    state.try_ws_write_option(
                        "health_lost_on_revive",
                        settings
                            .health_lost_on_revive
                            .unwrap_or(def.health_lost_on_revive),
                    );
                    state.try_ws_write_option("local_health_alternate_dont_run", dont_run);
                    state.try_ws_write_option(
                        "revive_on_drop",
                        settings.revive_on_drop.unwrap_or(def.revive_on_drop),
                    );
                }
                LocalHealthMode::PvP => {
                    state.try_ws_write_option("pvp", true);
                    state.try_ws_write_option(
                        "pvp_kill_steal",
                        if settings.share_gold.unwrap_or(def.share_gold) {
                            0
                        } else {
                            settings.pvp_kill_steal.unwrap_or(def.pvp_kill_steal)
                        },
                    );
                    state.try_ws_write_option(
                        "dont_steal",
                        settings.dont_steal.unwrap_or(def.dont_steal),
                    );
                    state.try_ws_write_option(
                        "chest_on_win",
                        settings.chest_on_win.unwrap_or(def.chest_on_win),
                    );
                    let timed = settings.timed.unwrap_or(def.timed);
                    state.try_ws_write_option("timed", timed);
                    if timed {
                        state.try_ws_write_option(
                            "wait_for_time",
                            settings.wait_for_time.unwrap_or(def.wait_for_time),
                        );
                        state.try_ws_write_option(
                            "time_in",
                            settings.time_in_hm.unwrap_or(def.time_in_hm),
                        );
                        state.try_ws_write_option(
                            "time_out",
                            settings.time_out_hm.unwrap_or(def.time_out_hm),
                        );
                    } else {
                        state.try_ws_write_option(
                            "wait_on_players",
                            settings.wait_on_players.unwrap_or(def.wait_on_players),
                        );
                    }
                }
            }
        }
        if GameMode::SharedHealth == mode {
            state.try_ws_write_option(
                "health_per_player",
                settings.health_per_player.unwrap_or(def.health_per_player),
            );
        }
        let lst = settings.clone();
        state.try_ws_write_option(
            "perk_ban_list",
            crate::perk_options::normalized(lst.perk_ban_list.as_deref().unwrap_or_default())
                .as_str(),
        );
        state.try_ws_write_option(
            "spell_ban_list",
            lst.spell_ban_list.unwrap_or(def.spell_ban_list).as_str(),
        );
        state.try_ws_write_option(
            "disabled_globals",
            crate::perk_options::wire(lst.disabled_globals.as_deref()).as_str(),
        );
        state.try_ws_write_option(
            "disable_kummitus",
            settings.disable_kummitus.unwrap_or(def.disable_kummitus),
        );
        state.try_ws_write_option(
            "host_sampo",
            settings.give_host_sampo.unwrap_or(def.give_host_sampo),
        );
        state.world.nice_terraforming = settings.nice_terraforming.unwrap_or(def.nice_terraforming);
        let rgb = self.local_desc().colors.player_main;
        state.try_ws_write_option(
            "mina_color",
            rgb[0] as u32 + ((rgb[1] as u32) << 8) + ((rgb[2] as u32) << 16),
        );

        let rgb = self.local_desc().colors.player_alt;
        state.try_ws_write_option(
            "mina_color_alt",
            rgb[0] as u32 + ((rgb[1] as u32) << 8) + ((rgb[2] as u32) << 16),
        );

        let progress = settings.progress.join(",");
        state.try_ws_write_option("progress", progress.as_str());

        state.try_ms_write(&NoitaInbound::Ready {
            my_peer_id: self.peer.my_id().into(),
        });
        info!("Settings sent")
    }

    fn handle_mod_message_2(&self, msg: NoitaOutbound, state: &mut NetInnerState) {
        match msg {
            NoitaOutbound::Raw(raw_msg) => {
                let Some(&route) = raw_msg.first() else {
                    warn!("Empty raw game message");
                    return;
                };
                match route & 0b11 {
                    // Message to proxy
                    1 => {
                        self.handle_message_to_proxy(&raw_msg[1..], state);
                    }
                    // Broadcast or one explicit destination. A malformed address
                    // must not expose the payload to the rest of the lobby.
                    2 => {
                        let Some((destination, reliability, data)) = mod_destination(&raw_msg) else {
                            warn!("Invalid addressed mod message");
                            return;
                        };
                        let msg = if route == 18 {
                            NetMsg::PlayerFrame {
                                data: data.to_vec(),
                            }
                        } else if route & 32 != 0 {
                            NetMsg::SkinAsset {
                                data: data.to_vec(),
                            }
                        } else {
                            NetMsg::ModRaw {
                                data: data.to_vec(),
                            }
                        };
                        match destination {
                            Some(id) => self.send(id, &msg, reliability),
                            None => self.broadcast(&msg, reliability),
                        }
                    }
                    // Binary message to proxy
                    3 => self.handle_bin_message_to_proxy(&raw_msg[1..], state),
                    0 => {
                        let flags = String::from_utf8_lossy(&raw_msg[1..]).into();
                        let msg = NetMsg::Flags(flags);
                        self.send(self.peer.host_id(), &msg, Reliability::Reliable)
                    }
                    msg_variant => {
                        error!("Unknown msg variant from mod: {}", msg_variant)
                    }
                }
            }
            NoitaOutbound::DesToProxy(des_to_proxy) => {
                if self.is_host() {
                    state.des.handle_noita_msg(self.peer.my_id(), des_to_proxy)
                } else {
                    self.send(
                        self.peer.host_id(),
                        &NetMsg::ForwardDesToProxy(des_to_proxy),
                        Reliability::Reliable,
                    );
                }
            }
            NoitaOutbound::RemoteMessage {
                reliable,
                destination,
                message,
            } => {
                let destination = destination.convert::<OmniPeerId>();
                let reliability = Reliability::from_reliability_bool(reliable);
                match destination {
                    Destination::Peers(peers) => {
                        if !peers.is_empty() {
                            if peers.len() == 1 {
                                self.send(peers[0], &NetMsg::RemoteMsg(message), reliability)
                            } else {
                                for peer in peers {
                                    self.send(
                                        peer,
                                        &NetMsg::RemoteMsg(message.clone()),
                                        reliability,
                                    )
                                }
                            }
                        }
                    }
                    Destination::Peer(peer) => {
                        self.send(peer, &NetMsg::RemoteMsg(message), reliability)
                    }
                    Destination::Host => self.send(
                        self.peer.host_id(),
                        &NetMsg::RemoteMsg(message),
                        reliability,
                    ),
                    Destination::Broadcast => {
                        self.broadcast(&NetMsg::RemoteMsg(message), reliability)
                    }
                }
            }
        }
    }

    pub fn start(self: Arc<NetManager>, player_path: PathBuf) -> JoinHandle<()> {
        info!("Starting netmanager");
        thread::spawn(move || {
            let result = self.clone().start_inner(player_path, None);
            if let Err(err) = result {
                error!("Error in netmanager: {}", err);
                *self.error.lock().unwrap() = Some(err);
            }
            self.stopped.store(true, Ordering::Relaxed);
        })
    }

    fn resend_game_settings(&self) {
        let settings = self.settings.lock().unwrap().clone();
        // Keep the advertised Steam lobby in sync with this exact StartGame.
        // Editing or cancelling next-run settings only sends a guest preview.
        self.update_lobby_data(LobbyExtraData {
            name: self.init_settings.my_nickname.get().to_owned(),
            game_mode: Some(settings.game_mode.unwrap_or(DefaultSettings::default().game_mode)),
        });
        self.broadcast(
            &NetMsg::StartGame {
                settings,
                init: false,
            },
            Reliability::Reliable,
        );
    }

    fn is_host(&self) -> bool {
        self.peer.is_host()
    }

    pub(crate) fn handle_message_to_proxy(&self, msg: &[u8], state: &mut NetInnerState) {
        let msg = String::from_utf8_lossy(msg);
        let mut msg = msg.split_ascii_whitespace();
        let key = msg.next();
        match key {
            // This branch is local TCP only. It is not a peer RPC.
            Some("foxy_motion_sample") => state.motion_log.record(msg, Instant::now()),
            Some("foxy_link_query") if !self.is_host() => state.link_log.request_hud(msg),
            Some("foxy_resync") if !self.is_host() && msg.next()==Some("restart") => {
                self.rebind_game(state);
            }
            Some("world_seed_loaded") if self.is_host() => {
                let actual = msg.next().and_then(|s| s.parse::<u32>().ok()).filter(|s| *s > 0);
                if let Some(seed) = actual.map(u64::from) {
                    let mut settings = self.settings.lock().unwrap();
                    let world_num = settings.world_num;
                    if state.connected_run.is_some_and(|(_, run)| run == world_num) && seed != settings.seed {
                        info!("Using actual loaded host seed {seed}, not provisional {}", settings.seed);
                        settings.seed = seed;
                        state.connected_run = Some((seed, world_num));
                        let offer = settings.clone();
                        drop(settings);
                        state.record_run(seed, world_num);
                        let generation = self.session.lock().unwrap().generation();
                        self.broadcast(
                            &NetMsg::initial_world(offer, generation),
                            Reliability::Reliable,
                        );
                    }
                }
            }
            Some("seed_guard_mismatch") if !self.is_host() => {
                // Lua accepts this report only from the actual host's RPC.
                let local = msg.next().and_then(|s| s.parse::<u32>().ok()).filter(|s| *s > 0);
                let actual = msg.next().and_then(|s| s.parse::<u32>().ok()).filter(|s| *s > 0);
                if let (Some(local), Some(actual)) = (local.map(u64::from), actual.map(u64::from))
                    && local != actual && !state.run_transition && state.connected_run.is_some()
                {
                    let mut settings = self.settings.lock().unwrap();
                    if settings.seed != actual {
                        let advertised = (settings.seed, settings.world_num);
                        state.guest_seed_correction = Some((advertised, actual));
                        settings.seed = actual;
                    }
                    warn!("Host reports seed {actual}; restart Noita to apply it (lobby kept)");
                    state.world.reset();
                    state.des.reset();
                    state.flags.clear();

                    state.seed_reload = true;
                }
            }
            Some("game_over") => {
                if self.is_host() && !state.run_transition {
                    if let Some(source) = game_over_request(msg) {
                        self.end_run(state, source);
                    } else {
                        warn!("Rejected unscoped or malformed game over");
                    }
                }
            }
            Some("cam_pos") => {
                let x: Option<i32> = msg.next().and_then(|s| s.parse().ok());
                let y: Option<i32> = msg.next().and_then(|s| s.parse().ok());
                if let (Some(x), Some(y)) = (x, y) {
                    self.camera_pos.0.store(x, Ordering::Relaxed);
                    self.camera_pos.1.store(y, Ordering::Relaxed);
                }
                let x: Option<i32> = msg.next().and_then(|s| s.parse().ok());
                let y: Option<i32> = msg.next().and_then(|s| s.parse().ok());
                let b: bool = msg
                    .next()
                    .map(|s| s.parse().ok() == Some(1))
                    .unwrap_or(false);
                let d: bool = msg
                    .next()
                    .map(|s| s.parse().ok() == Some(1))
                    .unwrap_or(false);
                if let (Some(x), Some(y)) = (x, y) {
                    self.player_pos.0.store(x, Ordering::Relaxed);
                    self.player_pos.1.store(y, Ordering::Relaxed);
                    let now = Instant::now();
                    state.world.track_body(x, y, now);
                    if state.last_position_sent.is_none_or(|last| now.duration_since(last) >= Duration::from_millis(66)) {
                        state.last_position_sent = Some(now);
                        self.broadcast(&NetMsg::PlayerPosition(x, y, b, d), Reliability::Unreliable);
                    }
                    self.send(
                        self.peer.my_id(),
                        &NetMsg::PlayerPosition(x, y, b, d),
                        Reliability::Reliable,
                    );
                }
                let x: Option<u8> = msg.next().and_then(|s| s.parse().ok());
                self.push_to_talk.store(x == Some(1), Ordering::Relaxed);
                let dead = msg.next().and_then(|s| s.parse().ok()) == Some(1);
                self.is_dead.store(dead, Ordering::Relaxed);
                let polied = msg.next().and_then(|s| s.parse().ok()) == Some(1);
                self.is_polied.store(polied, Ordering::Relaxed);
                let cess = msg.next().and_then(|s| s.parse().ok()) == Some(1);
                self.is_cess.store(cess, Ordering::Relaxed);
            }
            Some(operation @ ("biome_loaded" | "reset_world")) => {
                if let Some(generation) = msg.next().and_then(|s| s.parse::<u16>().ok())
                    && (generation > 0 || operation == "biome_loaded")
                    && msg.next().is_none()
                {
                    self.enter_biome(state, generation, operation == "reset_world");
                }
            }
            Some("material_list") => {
                state.world.materials.clear();
                let mut colors = FxHashMap::default();
                while let (
                    Some(i),
                    Some(d),
                    Some(h),
                    Some(cell_type),
                    Some(liquid_sand),
                    Some(liquid_static),
                    Some(wang_color),
                ) = (
                    msg.next().and_then(|s| s.parse().ok()),
                    msg.next().and_then(|s| s.parse().ok()),
                    msg.next().and_then(|s| s.parse().ok()),
                    msg.next(),
                    msg.next().map(|s| s == "1"),
                    msg.next().map(|s| s == "1"),
                    msg.next()
                        .and_then(|s| u32::from_str_radix(&s.to_lowercase(), 16).ok()),
                ) {
                    state.world.materials.insert(
                        i,
                        (
                            d,
                            h,
                            CellType::new(cell_type, liquid_static, liquid_sand),
                            wang_color,
                        ),
                    );
                    colors.insert(i, wang_color);
                }
                if self.is_host() {
                    if !self.no_chunkmap_to_players.load(Ordering::Relaxed) && !colors.is_empty() {
                        self.broadcast(&NetMsg::MatData(colors.clone()), Reliability::Reliable);
                    }
                    self.chunk_map.lock().unwrap().colors(colors);
                }
                let c = msg.count();
                if c != 0 {
                    error!("bad materials data {}", c);
                }
            }
            Some("cut_through_world") => {
                let x: Option<i32> = msg.next().and_then(|s| s.parse().ok());
                let y_min: Option<i32> = msg.next().and_then(|s| s.parse().ok());
                let y_max: Option<i32> = msg.next().and_then(|s| s.parse().ok());
                let radius: Option<i32> = msg.next().and_then(|s| s.parse().ok());
                let (Some(x), Some(y_min), Some(y_max), Some(radius)) = (x, y_min, y_max, radius)
                else {
                    error!("Missing arguments in cut_through_world message");
                    return;
                };

                state.world.cut_through_world(x, y_min, y_max, radius);
            }
            Some("cut_through_world_line") => {
                if state.world.read_drill_line(msg).is_none() {
                    error!("Invalid cut_through_world_line arguments");
                }
            }
            Some("cut_through_world_circle") => {
                let x: Option<i32> = msg.next().and_then(|s| s.parse().ok());
                let y: Option<i32> = msg.next().and_then(|s| s.parse().ok());
                let r: Option<i32> = msg.next().and_then(|s| s.parse().ok());
                let mat: Option<u16> = msg.next().and_then(|s| s.parse().ok());
                let chance: u64 = msg
                    .next()
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(100);
                let (Some(x), Some(y), Some(r)) = (x, y, r) else {
                    error!("Missing arguments in cut_through_world_circle message");
                    return;
                };
                state
                    .world
                    .cut_through_world_circle(x, y, r, mat, chance.min(100) as u8);
            }
            Some("cut_through_world_explosion") => {
                let x: Option<i32> = msg.next().and_then(|s| s.parse().ok());
                let y: Option<i32> = msg.next().and_then(|s| s.parse().ok());
                let r: Option<u64> = msg.next().and_then(|s| s.parse().ok());
                let d: Option<u32> = msg.next().and_then(|s| s.parse().ok());
                let ray: Option<u64> = msg.next().and_then(|s| s.parse().ok());
                let hole: Option<bool> = msg.next().and_then(|s| s.parse().ok());
                let liquid: Option<bool> = msg.next().and_then(|s| s.parse().ok());
                let mat: Option<u16> = msg.next().and_then(|s| s.parse().ok());
                let prob: Option<u64> = msg.next().and_then(|s| s.parse().ok());
                let (
                    Some(x),
                    Some(y),
                    Some(r),
                    Some(d),
                    Some(ray),
                    Some(hole),
                    Some(liquid),
                    Some(mat),
                    Some(prob),
                ) = (x, y, r, d, ray, hole, liquid, mat, prob)
                else {
                    error!("Missing arguments in cut_through_world_expl message");
                    return;
                };
                state.explosion_data.push(ExplosionData::new(
                    x,
                    y,
                    r,
                    d,
                    ray,
                    hole,
                    liquid,
                    mat,
                    prob.min(100) as u8,
                ));
            }
            Some("flush_exp") => {
                state
                    .world
                    .cut_through_world_explosion(std::mem::take(&mut state.explosion_data));
            }
            Some("flush") => self.peer.flush(),
            key => {
                error!("Unknown msg from mod: {:?}", key)
            }
        }
    }

    fn handle_bin_message_to_proxy(&self, msg: &[u8], state: &mut NetInnerState) {
        let Some((&key, data)) = msg.split_first() else { return; };
        match key {
            0 => state.world.read_area(data),
            1 => state.world.read_end(data),
            2 => {
                state.world.material_order(data);
                state.try_ms_write(&material_digest(data));
            }
            key => {
                error!("Unknown bin msg from mod: {:?}", key)
            }
        }
    }

    fn reset_voice(&self, state: &mut NetInnerState) {
        self.push_to_talk.store(false, Ordering::Relaxed);
        if let Some(audio) = &mut state.audio {
            audio.reset();
        }
    }

    fn end_run(&self, state: &mut NetInnerState, source: EndSource) {
        if !self.is_host() || state.run_transition {
            return;
        }
        let save = &self.init_settings.save_state;
        let result = match source {
            EndSource::HostButton => save.reset(),
            EndSource::LocalGame(seed, run, generation) => {
                let attached = {
                    let settings = self.settings.lock().unwrap();
                    (settings.seed, settings.world_num)
                };
                if state.ms.is_none() || state.seed_reload || state.awaiting_host_offer
                    || state.connected_run != Some((seed, run)) || attached != (seed, run)
                    || self.session.lock().unwrap().generation() != generation
                {
                    warn!("Ignoring game over from another world or during attachment");
                    return;
                }
                save.first_capture_needed(seed, run, generation).and_then(|needed| {
                    if needed {
                        // A first run may only have a Seed on disk. Use the
                        // normal disconnect path for complete owner frames.
                        state.world.capture_active(None);
                        if !state.world.chunk_storage.is_empty() {
                            state.persist_group()?;
                        }
                    }
                    save.end_attached(seed, run, generation)
                })
            }
        };
        if let Err(error) = result {
            save.report(Err(error));
            return;
        }
        if source == EndSource::HostButton {
            state.try_ms_write(&ws_encode_proxy("end_run", self.peer.my_id().to_string()));
        }
        self.reset_voice(state);
        state.run_transition = state.ms.is_some();
        state.offered_generation = 0;
        self.session.lock().unwrap().new_run(Instant::now());
        self.retire_local_run();
        {
            let mut settings = self.pending_settings.lock().unwrap();
            settings.seed = if settings.use_constant_seed {
                normalize_fixed_seed(settings.seed)
            } else {
                random_world_seed()
            };
            info!("New seed: {}", settings.seed);
            settings.progress =
                crate::mod_manager::get_progress(self.init_settings.paths.noita_save.as_deref())
                    .unwrap_or_default();
            if settings.world_num == u16::MAX {
                settings.world_num = 0
            } else {
                settings.world_num += 1
            }
            *self.settings.lock().unwrap() = settings.clone();
            state.world.reset_for_run(settings.world_num);
            state.des.reset();
            state.flags.clear();

            self.dirty.store(false, Ordering::Relaxed);
        }
        self.resend_game_settings();
        // StartGame and the clearing preview are sent in the same reliable
        // order as the fresh applied settings.
        self.broadcast(&self.game_settings_preview_packet(), Reliability::Reliable);
    }
}

#[derive(Clone, Copy)]
pub struct ExplosionData {
    x: i32,
    y: i32,
    r: u64,
    d: u32,
    ray: u64,
    hole: bool,
    liquid: bool,
    mat: Pixel,
    prob: u8,
}
impl ExplosionData {
    #[allow(clippy::too_many_arguments)]
    fn new(
        x: i32,
        y: i32,
        r: u64,
        d: u32,
        ray: u64,
        hole: bool,
        liquid: bool,
        mat: u16,
        prob: u8,
    ) -> ExplosionData {
        ExplosionData {
            x,
            y,
            r,
            d,
            ray,
            hole,
            liquid,
            mat: Pixel {
                flags: PixelFlags::Normal,
                material: mat,
            },
            prob,
        }
    }
}

pub enum CellType {
    Solid,
    Liquid(LiquidType),
    Gas,
    Fire,
    Invalid,
}
impl CellType {
    fn new(s: &str, stat: bool, sand: bool) -> Self {
        match s {
            "solid" => Self::Solid,
            "liquid" if stat => Self::Liquid(LiquidType::Static),
            "liquid" if sand => Self::Liquid(LiquidType::Sand),
            "liquid" => Self::Liquid(LiquidType::Liquid),
            "gas" => Self::Gas,
            "fire" => Self::Fire,
            _ => Self::Invalid,
        }
    }
    fn can_remove(&self, hole: bool, liquid: bool) -> bool {
        match self {
            Self::Liquid(LiquidType::Sand) | Self::Liquid(LiquidType::Static) | Self::Solid
                if hole =>
            {
                true
            }
            Self::Liquid(LiquidType::Liquid) if liquid => true,
            _ => false,
        }
    }
}
pub enum LiquidType {
    Static,
    Liquid,
    Sand,
}

impl SaveStateEntry for FxHashSet<String> {
    const FILENAME: &'static str = "flags";
}

impl NetInnerState {
    fn persist_group(&self) -> io::Result<()> {
        self.world.save_state.store(
            &self.flags,
            &self.des.entity_storage,
            &self.world.chunk_storage,
        )
    }
    fn record_run(&self, seed: u64, run: u16) {
        let save = &self.world.save_state;
        save.mark_game_started();
        let result = save.begin(seed, run).and_then(|write_now| {
            if write_now {
                self.persist_group()
            } else {
                Ok(())
            }
        });
        save.report(result);
    }
}
impl Drop for NetInnerState {
    fn drop(&mut self) {
        if self.world.is_host {
            if !std::thread::panicking() {
                self.world.capture_active(None);
                self.world.save_state.report(self.persist_group());
            }
            self.world.save_state.finish();
        }
    }
}

#[cfg(test)]
mod seed_guard_tests {
    use super::{
        GameSettings, RunInfo, RunSequence, SaveState, WorldOffer::*, normalize_fixed_seed,
        prepare_host_run_seed, random_world_seed, valid_world_seed, world_offer,
    };

    #[test]
    fn local_end_is_scoped_and_unversioned_messages_do_not_advance_the_world() {
        use super::{game_over_request, EndSource};
        for msg in ["", "1", "2 1234", "2 1234 3", "2 0 3 0", "2 1234 65536 2",
                    "2 1234 3 -1", "2 1234 3 0 extra"] {
            assert!(game_over_request(msg.split_ascii_whitespace()).is_none());
        }
        assert_eq!(
            game_over_request("2 4294967295 13 2".split_ascii_whitespace()),
            Some(EndSource::LocalGame(4294967295, 13, 2)),
        );
    }

    #[test]
    fn random_and_fixed_seeds_fit_noita_and_lua_without_loss() {
        for _ in 0..4096 {
            let seed = random_world_seed();
            assert!(valid_world_seed(seed));
            assert_eq!(seed as f64 as u64, seed);
        }
        let max = u64::from(u32::MAX);
        assert!(valid_world_seed(max));
        assert!(!valid_world_seed(max + 1));
        assert_eq!(normalize_fixed_seed(0), 1);
        assert_eq!(normalize_fixed_seed(4224680469), 4224680469);
        assert_eq!(normalize_fixed_seed(u64::MAX), max);
    }

    #[test]
    fn legacy_checkpoint_is_not_sent_as_oversized_seed_and_valid_resume_is_exact() {
        let path = std::env::temp_dir().join(format!("ew-host-run-seed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let save = SaveState::new(&path);
        let mut settings = GameSettings::default();
        prepare_host_run_seed(&mut settings, &save);
        assert!(valid_world_seed(settings.seed));

        save.mark_game_started();
        let legacy = 13791279756363212742;
        save.save_atomic(&RunInfo { seed: legacy });
        save.save_atomic(&RunSequence { seed: legacy, world_num: 7 });
        prepare_host_run_seed(&mut settings, &save);
        assert!(valid_world_seed(settings.seed));
        assert_eq!(settings.world_num, 7);
        // No guessed seed may overwrite a checkpoint until game handshake.
        assert_eq!(save.load::<RunInfo>().unwrap().seed, legacy);

        let actual = 4224680469;
        save.save_atomic(&RunInfo { seed: actual });
        save.save_atomic(&RunSequence { seed: actual, world_num: 7 });
        prepare_host_run_seed(&mut settings, &save);
        assert_eq!((settings.seed, settings.world_num), (actual, 7));
        assert_eq!(world_offer(true, true, (actual, 7), (actual, 7)), Keep);
        assert_eq!(world_offer(true, true, (actual, 7), (actual - 1, 7)), Reload);

        settings.use_constant_seed = true;
        settings.seed = 20;
        prepare_host_run_seed(&mut settings, &save);
        assert_eq!(settings.seed, 20);
        std::fs::remove_dir_all(&path).unwrap();
    }

    #[test]
    fn reconnect_never_applies_a_different_live_world() {
        let old = (3068144630, 4);
        let new = (3445710974, 0);
        assert_eq!(world_offer(true, true, old, new), Reload);
        assert_eq!(world_offer(true, true, old, (old.0, 5)), Reload);
        assert_eq!(world_offer(true, true, old, old), Keep);
        assert_eq!(world_offer(false, true, old, new), Apply);
        assert_eq!(world_offer(true, false, old, (new.0, 5)), Apply);
    }
}

#[cfg(test)]
mod contract;
