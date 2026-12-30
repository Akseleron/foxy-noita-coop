use super::{omni::OmniPeerId, world::WorldNetMessage};
use crate::net::world::world_model::{ChunkCoord, ChunkData};
use crate::{GameSettings, player_cosmetics::PlayerPngDesc};
use bitcode::{Decode, Encode};
use rustc_hash::FxHashMap;
mod pose;

pub(crate) type Destination = shared::Destination<OmniPeerId>;

pub(crate) struct MessageRequest<T> {
    pub(crate) reliability: tangled::Reliability,
    pub(crate) dst: Destination,
    pub(crate) msg: T,
}

#[derive(Debug, Decode, Encode, Clone)]
pub(crate) enum NetMsg {
    Welcome,
    RequestMods,
    Mods { mods: Vec<String> },
    EndRun,
    Kick,
    PeerDisconnected { id: OmniPeerId },
    StartGame { settings: GameSettings, init: bool },
    ModRaw { data: Vec<u8> },
    ModCompressed { data: Vec<u8> },
    WorldMessage(WorldNetMessage),
    PlayerColor(PlayerPngDesc, bool, Option<OmniPeerId>, String),
    RemoteMsg(shared::RemoteMessage),
    ForwardDesToProxy(shared::des::DesToProxy),
    ForwardProxyToDes(shared::des::ProxyToDes),
    NoitaDisconnected,
    Flags(String),
    RespondFlagNormal(String, bool),
    RespondFlagSlow(usize, bool),
    RespondFlagMoon(i32, i32, bool),
    PlayerPosition(i32, i32, bool, bool),
    RespondFlagStevari(i32, i32, OmniPeerId),
    AudioData(Vec<Vec<u8>>, bool, i32, i32, f32),
    MapData(FxHashMap<ChunkCoord, ChunkData>),
    MatData(FxHashMap<u16, u32>),
    // Keep this at the end: stock v1.6.8 ignores the unknown discriminant.
    GameSettingsPreview { settings: Option<GameSettings> },
    // Appended optional advisory: preserve earlier discriminants and never gate connections.
    IntegrityV1 {
        proof: String,
    },
    MapCredit {
        view: u64,
        count: u8,
    },
    MapWindow {
        view: u64,
        tiles: FxHashMap<ChunkCoord, ChunkData>,
    },
    /// The dedicated bridge route only carries the value of the fixed skin
    /// asset handler. It never interprets arbitrary Lua RPC keys.
    SkinAsset {
        data: Vec<u8>,
    },
    /// A complete player_update, never a caller-selected Lua RPC.
    PlayerFrame {
        data: Vec<u8>,
    },
    /// Ordered per-sender NG+ boundary. Never initiates a local transition.
    Biome {
        generation: u16,
        next_live: u64,
    },
    /// A cold join needs the expected vanilla map before opening the local
    /// bridge. Keep the original StartGame encoding for ordinary maps.
    ResumeGame {
        settings: GameSettings,
        generation: u16,
    },
    /// A signed reference only. Never transport executables or arbitrary URLs.
    ReleaseOffer { signed: Vec<u8> },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RealtimeClass {
    Voice,
    Position,
    Camera,
    Interest,
    Player,
    // Keep Lua and the remaining snapshot classes contiguous for the
    // opt-in counter comparing against the old shared cursor.
    Lua,
    Health,
    Wallet,
    Fps,
    Effects,
    Stains,
    Mutations,
}

impl RealtimeClass {
    pub(super) const COUNT: usize = Self::Mutations as usize + 1;
    // Internal labels only. Match on the local tag before compression, so
    // sending a snapshot to many peers never needs a decode per recipient.
    pub(super) const SNAPSHOTS: [(Self, &'static str); 6] = [
        (Self::Health, "snapshot_health"),
        (Self::Wallet, "snapshot_wallet"),
        (Self::Fps, "snapshot_fps"),
        (Self::Effects, "snapshot_effects"),
        (Self::Stains, "snapshot_stains"),
        (Self::Mutations, "snapshot_mutations"),
    ];

    /// core/net.lua writes an optional 1-element array before the two
    /// existing hash keys. Bitser encodes a small integer as n+27. This
    /// hint selects a replay cursor and local refresh slot for best-effort
    /// ModRaw. It never authorizes or dispatches a message.
    fn mod_raw(data: &[u8]) -> Self {
        match data {
            [240, 28, 28, 29, ..] => Self::Health,
            [240, 28, 29, 29, ..] => Self::Wallet,
            [240, 28, 30, 29, ..] => Self::Fps,
            [240, 28, 31, 29, ..] => Self::Effects,
            [240, 28, 32, 29, ..] => Self::Stains,
            [240, 28, 33, 29, ..] => Self::Mutations,
            _ => Self::Lua,
        }
    }

    pub(super) fn lua_topic(self) -> Option<&'static str> {
        Some(match self {
            Self::Lua => "other",
            Self::Health => "health",
            Self::Wallet => "wallet",
            Self::Fps => "fps",
            Self::Effects => "effects",
            Self::Stains => "stains",
            Self::Mutations => "mutations",
            _ => return None,
        })
    }
}

impl NetMsg {
    pub(super) fn initial_world(settings: GameSettings, generation: u16) -> Self {
        if generation == 0 {
            Self::StartGame {
                settings,
                init: true,
            }
        } else {
            Self::ResumeGame {
                settings,
                generation,
            }
        }
    }

    pub(super) fn is_world_offer(&self) -> bool {
        matches!(self, Self::StartGame { .. } | Self::ResumeGame { .. })
    }

    pub(super) fn visual_only(&self) -> bool {
        matches!(
            self,
            Self::SkinAsset { .. } | Self::MapWindow { .. } | Self::MatData(_) | Self::MapData(_)
        )
    }

    /// Transport identity is checked before this per-role policy. The local
    /// host loopback follows the same rules as a packet from the host.
    pub(crate) fn allowed_route(&self, source: OmniPeerId, host: OmniPeerId, local: OmniPeerId) -> bool {
        use WorldNetMessage as W;
        match self {
            Self::ReleaseOffer { .. } => source == host && local != host,
            Self::Kick
            | Self::EndRun
            | Self::PeerDisconnected { .. }
            | Self::StartGame { .. }
            | Self::ResumeGame { .. }
            | Self::GameSettingsPreview { .. }
            | Self::ForwardProxyToDes(_)
            | Self::RespondFlagNormal(..)
            | Self::RespondFlagSlow(..)
            | Self::RespondFlagMoon(..)
            | Self::RespondFlagStevari(..)
            | Self::MapData(_)
            | Self::MapWindow { .. }
            | Self::MatData(_)
            | Self::WorldMessage(
                W::GotAuthority { .. }
                | W::GetChunk { .. }
                | W::AuthorityAlreadyTaken { .. }
                | W::RequestReturn { .. }
                | W::OwnerChanged { .. }
                | W::ListenAuthorityRelinquished { .. },
            ) => source == host,
            Self::MapCredit { .. } => local == host && source != host,
            Self::Flags(_)
            | Self::ForwardDesToProxy(_)
            | Self::WorldMessage(
                W::RequestAuthority { .. }
                | W::UpdateStorage { .. }
                | W::RelinquishAuthority { .. }
                | W::ChangePriority { .. }
                | W::ReturnChunk { .. },
            ) => local == host,
            // v4.17 direct handoff commands have no host-issued ticket.
            Self::WorldMessage(
                W::GetAuthorityFrom { .. }
                | W::RequestAuthorityTransfer { .. }
                | W::TransferOk { .. }
                | W::TransferFailed { .. }
                | W::NotifyNewAuthority { .. },
            ) => false,
            Self::PlayerColor(_, claims_host, pong, _) => {
                *claims_host == (source == host) && pong.is_none_or(|target| target == source)
            }
            _ => true,
        }
    }

    pub(super) fn realtime_class(&self) -> Option<RealtimeClass> {
        use shared::{RemoteMessage::RemoteDes as Des, des::RemoteDes::*};
        Some(match self {
            Self::AudioData(..) => RealtimeClass::Voice,
            Self::PlayerPosition(..) => RealtimeClass::Position,
            Self::RemoteMsg(Des(CameraPos(_))) => RealtimeClass::Camera,
            Self::RemoteMsg(Des(InterestRequest(_))) => RealtimeClass::Interest,
            Self::PlayerFrame { .. } => RealtimeClass::Player,
            Self::ModRaw { data } => RealtimeClass::mod_raw(data),
            _ => return None,
        })
    }

    pub(crate) fn allow_best_effort(&self) -> bool {
        self.realtime_class().is_some()
    }

    pub(crate) fn traffic_kind(&self) -> &'static str {
        use shared::{
            RemoteMessage,
            des::{DesToProxy, RemoteDes, UpdateOrUpload},
        };
        if let Self::ModRaw { data } = self {
            let topic = RealtimeClass::mod_raw(data);
            if let Some(&(_, label)) = RealtimeClass::SNAPSHOTS
                .iter()
                .find(|&&(class, _)| class == topic)
            {
                return label;
            }
        }
        match self {
            Self::NoitaDisconnected => "game_closed",
            Self::ReleaseOffer { .. } => "release_offer",
            Self::Biome { .. } => "biome",
            Self::SkinAsset { .. } => "skin_asset",
            Self::PlayerFrame { data } if matches!(data.first(), Some(0x80..=0x87)) => {
                "player_motion"
            }
            Self::PlayerFrame { .. } => "player_change",
            Self::WorldMessage(WorldNetMessage::ChunkPacket { .. }) => "terrain_delta",
            Self::WorldMessage(WorldNetMessage::ListenUpdate { .. }) => "terrain_transfer",
            Self::WorldMessage(_) => "terrain_control_snapshot",
            Self::ForwardDesToProxy(DesToProxy::UpdatePosition(UpdateOrUpload::Update(_))) => "entity_checkpoint",
            Self::ForwardDesToProxy(DesToProxy::UpdatePositions(updates)) if updates.iter().all(|u|matches!(u,UpdateOrUpload::Update(_))) => "entity_checkpoint",
            Self::ForwardDesToProxy(_) | Self::ForwardProxyToDes(_) => "entity_authority",
            Self::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(updates))) => {
                pose::class(updates).unwrap_or("entity_event")
            }
            Self::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityInit(_))) => "entity_spawn",
            Self::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::Projectiles(_))) => "projectiles",
            Self::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::CameraPos(_))) => "camera",
            Self::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::InterestRequest(_))) => "interest",
            Self::RemoteMsg(_) => "entity_event",
            Self::ModRaw { data }
                if data[..data.len().min(256)]
                    .windows(b"foxy.ew.skin.v1.".len())
                    .any(|p| p == b"foxy.ew.skin.v1.")
                    || data[data.len().saturating_sub(256)..]
                        .windows(b"foxy.ew.skin.v1.".len())
                        .any(|p| p == b"foxy.ew.skin.v1.") =>
            {
                "cosmetic_lua"
            }
            Self::ModRaw { .. } | Self::ModCompressed { .. } => "lua_rpc",
            Self::MapData(_) | Self::MapWindow { .. } | Self::MatData(_) => "map",
            Self::PlayerPosition(..) => "coordinates",
            Self::AudioData(..) => "voice",
            _ => "lobby_or_flags",
        }
    }

    /// Compact only adjacent messages with provably composable state. No
    /// lifecycle, authority, damage, firing or Lua event may be overtaken.
    pub(crate) fn coalesce_with(self, next: Self) -> Option<Self> {
        use shared::{RemoteMessage, des::{DesToProxy, RemoteDes, UpdateOrUpload}};
        match (self, next) {
            (Self::MapData(mut previous), Self::MapData(newer)) => {
                if previous.len() > 4 || newer.len() > 4 { return None; }
                previous.extend(newer);
                (previous.len() <= 4).then_some(Self::MapData(previous))
            }
            (Self::WorldMessage(WorldNetMessage::ChunkPacket { chunkpacket: a }),
             Self::WorldMessage(WorldNetMessage::ChunkPacket { chunkpacket: b })) => {
                if a.len() + b.len() > 256 { return None; }
                let mut out = Vec::new();
                let mut indexes = FxHashMap::default();
                for (delta, priority) in a.into_iter().chain(b) {
                    if let Some(&i) = indexes.get(&delta.chunk_coord) {
                        let (old, p): &mut (super::world::world_model::ChunkDelta, u8) = &mut out[i];
                        // Different priority may trigger an authority-state transition.
                        if *p != priority { return None; }
                        *old = old.compose(&delta)?;
                    } else {
                        indexes.insert(delta.chunk_coord, out.len());
                        out.push((delta, priority));
                    }
                }
                Some(Self::WorldMessage(WorldNetMessage::ChunkPacket { chunkpacket: out }))
            }
            (Self::ForwardDesToProxy(a), Self::ForwardDesToProxy(b)) => {
                fn snapshots(msg: DesToProxy) -> Option<Vec<UpdateOrUpload>> {
                    match msg {
                        DesToProxy::UpdatePosition(u @ UpdateOrUpload::Update(_)) => Some(vec![u]),
                        DesToProxy::UpdatePositions(u) if u.iter().all(|m| matches!(m, UpdateOrUpload::Update(_))) => Some(u),
                        _ => None,
                    }
                }
                let (a,b) = (snapshots(a)?,snapshots(b)?);
                if a.len() + b.len() > 1024 { return None; }
                let mut out = Vec::new();
                let mut indices = FxHashMap::default();
                for u in a.into_iter().chain(b) {
                    let UpdateOrUpload::Update(ref data) = u else { return None; };
                    if let Some(&i) = indices.get(&data.gid) { out[i]=u; }
                    else { indices.insert(data.gid,out.len());out.push(u); }
                }
                Some(Self::ForwardDesToProxy(DesToProxy::UpdatePositions(out)))
            }
            (Self::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(a))),
             Self::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(b)))) => {
                let events = pose::merge(a, b)?;
                Some(Self::RemoteMsg(RemoteMessage::RemoteDes(RemoteDes::EntityUpdate(events))))
            }
            _ => None,
        }
    }

    /// These records reference state owned by the map. Wallet receipts,
    /// inventory and other player RPCs intentionally survive the transition.
    pub(super) fn refers_to_biome(&self) -> bool {
        matches!(
            self,
            Self::WorldMessage(_)
                | Self::RemoteMsg(_)
                | Self::ForwardDesToProxy(_)
                | Self::ForwardProxyToDes(_)
                | Self::Flags(_)
                | Self::RespondFlagNormal(..)
                | Self::RespondFlagSlow(..)
                | Self::RespondFlagMoon(..)
                | Self::RespondFlagStevari(..)
                | Self::MapCredit { .. }
                | Self::MapWindow { .. }
                | Self::PlayerPosition(..)
                | Self::PlayerFrame { .. }
        )
    }

    // At an explicit host-authorized run boundary only, old game state is
    // obsolete. Lobby/control packets must retain their original ordering.
    pub(crate) fn is_run_payload(&self) -> bool {
        matches!(
            self,
            Self::Biome { .. }
                | Self::ModRaw { .. }
                | Self::ModCompressed { .. }
                | Self::WorldMessage(_)
                | Self::RemoteMsg(_)
                | Self::ForwardDesToProxy(_)
                | Self::ForwardProxyToDes(_)
                | Self::NoitaDisconnected
                | Self::Flags(_)
                | Self::RespondFlagNormal(..)
                | Self::RespondFlagSlow(..)
                | Self::RespondFlagMoon(..)
                | Self::RespondFlagStevari(..)
                | Self::PlayerPosition(..)
                | Self::AudioData(..)
                | Self::MapData(_)
                | Self::MatData(_)
                | Self::SkinAsset { .. }
                | Self::PlayerFrame { .. }
                | Self::MapCredit { .. }
                | Self::MapWindow { .. }
        )
    }
}

impl From<MessageRequest<WorldNetMessage>> for MessageRequest<NetMsg> {
    fn from(value: MessageRequest<WorldNetMessage>) -> Self {
        Self {
            msg: NetMsg::WorldMessage(value.msg),
            reliability: value.reliability,
            dst: value.dst,
        }
    }
}

#[cfg(test)]
mod preview_wire_tests {
    use super::*;
    #[derive(Debug, Decode, Encode)]
    enum Stock168NetMsg {
        Welcome,
        RequestMods,
        Mods { mods: Vec<String> },
        EndRun,
        Kick,
        PeerDisconnected { id: OmniPeerId },
        StartGame { settings: GameSettings, init: bool },
        ModRaw { data: Vec<u8> },
        ModCompressed { data: Vec<u8> },
        WorldMessage(WorldNetMessage),
        PlayerColor(PlayerPngDesc, bool, Option<OmniPeerId>, String),
        RemoteMsg(shared::RemoteMessage),
        ForwardDesToProxy(shared::des::DesToProxy),
        ForwardProxyToDes(shared::des::ProxyToDes),
        NoitaDisconnected,
        Flags(String),
        RespondFlagNormal(String, bool),
        RespondFlagSlow(usize, bool),
        RespondFlagMoon(i32, i32, bool),
        PlayerPosition(i32, i32, bool, bool),
        RespondFlagStevari(i32, i32, OmniPeerId),
        AudioData(Vec<Vec<u8>>, bool, i32, i32, f32),
        MapData(FxHashMap<ChunkCoord, ChunkData>),
        MatData(FxHashMap<u16, u32>),
    }

    #[test]
    fn preview_keeps_stock_packet_encoding_compatible() {
        fn encoded<T: Encode>(msg: &T) -> Vec<u8> {
            let envelope = lz4_flex::compress_prepend_size(&bitcode::encode(msg));
            lz4_flex::decompress_size_prepended(&envelope).unwrap()
        }
        let settings = GameSettings {
            share_gold: Some(true),
            ..Default::default()
        };
        let new = encoded(&NetMsg::StartGame {
            settings: settings.clone(),
            init: true,
        });
        let old = encoded(&Stock168NetMsg::StartGame {
            settings: settings.clone(),
            init: true,
        });
        assert_eq!(old, new);
        assert!(matches!(
            bitcode::decode::<Stock168NetMsg>(&new),
            Ok(Stock168NetMsg::StartGame { init: true, .. })
        ));
        assert!(matches!(
            bitcode::decode::<NetMsg>(&old),
            Ok(NetMsg::StartGame { init: true, .. })
        ));
        assert_eq!(encoded(&Stock168NetMsg::Welcome), encoded(&NetMsg::Welcome));
        assert_eq!(
            encoded(&Stock168NetMsg::MatData(FxHashMap::default())),
            encoded(&NetMsg::MatData(FxHashMap::default()))
        );
        let p = encoded(&NetMsg::GameSettingsPreview {
            settings: Some(settings.clone()),
        });
        assert!(bitcode::decode::<Stock168NetMsg>(&p).is_err());
        assert!(
            matches!(bitcode::decode::<NetMsg>(&p), Ok(NetMsg::GameSettingsPreview { settings: Some(decoded) }) if decoded == settings)
        );
        let integrity = encoded(&NetMsg::IntegrityV1 { proof: "4.15:missing".into() });
        assert!(bitcode::decode::<Stock168NetMsg>(&integrity).is_err());
        assert!(matches!(bitcode::decode::<NetMsg>(&integrity), Ok(NetMsg::IntegrityV1 { proof }) if proof=="4.15:missing"));
        let p = encoded(&NetMsg::GameSettingsPreview { settings: None });
        assert!(bitcode::decode::<Stock168NetMsg>(&p).is_err());
        assert!(matches!(
            bitcode::decode::<NetMsg>(&p),
            Ok(NetMsg::GameSettingsPreview { settings: None })
        ));
    }

    #[test]
    fn run_rule_comparison_ignores_random_seed_and_run_metadata_only() {
        let a = GameSettings {
            seed: 134,
            world_num: 5,
            progress: vec!["foo".into()],
            ..Default::default()
        };
        let mut b = GameSettings {
            seed: 879,
            ..Default::default()
        };
        assert!(a.same_run_rules(&b));
        b.share_gold = Some(true);
        assert!(!a.same_run_rules(&b));
        b.share_gold = a.share_gold;
        b.use_constant_seed = true;
        assert!(!a.same_run_rules(&b));
        let mut a_fixed = a;
        a_fixed.use_constant_seed = true;
        assert!(!a_fixed.same_run_rules(&b));
        a_fixed.seed = b.seed;
        assert!(a_fixed.same_run_rules(&b));
    }
}
