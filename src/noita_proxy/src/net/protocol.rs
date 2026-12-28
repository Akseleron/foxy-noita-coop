//! Foxy proxy-to-proxy envelope. The Noita ABI and the inner v4.17 message
//! catalogue are independent contracts. All fixed-width fields here are LE.
use super::{decompress_bounded, messages::NetMsg};

const MAGIC: &[u8; 4] = b"FEW5";
pub(super) mod compact;
mod fixed;
// Revision 6 requires the 5.4.2 gold fixes on both sides. A v5 peer
// could apply the world before its gameplay file mismatch was visible.
const REVISION: u8 = 6;
pub(super) const HEADER: usize = 56;
pub(super) const MAX_BODY: usize = 16 * 1024 * 1024;
pub(super) const FRAGMENT: usize = 24 * 1024;
pub(super) const VISUAL_FRAGMENT: usize = 1536;
pub(super) const MAX_SKIN: usize = 1024 * 1024;
const MAX_VISUAL: usize = 2 * 1024 * 1024;
pub(super) const MAX_FRAME: usize = HEADER + 8 + FRAGMENT;
const EPOCH: u16 = 1;
const ORDERED_ACK: u16 = 2;
const FRAGMENTS: u16 = 4;
const BATCHES: u16 = 8;
const HOST_HANDOFF: u16 = 16;
const MAP_CREDIT: u16 = 32;
const VISUAL_STREAM: u16 = 64;
const HOST_ROSTER: u16 = 128;
const REBIND: u16 = 256;
const PLAYER_FRAME: u16 = 512;
const COMPACT: u16 = 1024;
const ITEM_CLAIMS: u16 = 2048;
const AIMED_CASTS: u16 = 4096;
const TERRAIN_CHECK: u16 = 8192;
const BIOME_BOUNDARY: u16 = 16384;
const RESUME_MAP: u16 = 32768;
pub(super) const REQUIRED: u16 = EPOCH
    | ORDERED_ACK
    | FRAGMENTS
    | BATCHES
    | HOST_HANDOFF
    | MAP_CREDIT
    | VISUAL_STREAM
    | HOST_ROSTER
    | REBIND
    | PLAYER_FRAME
    | COMPACT
    | ITEM_CLAIMS
    | AIMED_CASTS
    | TERRAIN_CHECK
    | BIOME_BOUNDARY
    | RESUME_MAP;
pub(super) const SUPPORT: u16 = REQUIRED;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(super) enum Kind {
    Hello = 0,
    Welcome = 1,
    Reliable = 2,
    Realtime = 3,
    Ack = 4,
    Resync = 5,
    Reject = 6,
    Gap = 7,
    Batch = 8,
    Visual = 9,
    Roster = 10,
    Removed = 11,
    RosterAck = 12,
    Rebind = 13,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Run {
    pub session: u64,
    pub epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Header {
    pub kind: Kind,
    pub features: u16,
    pub run: Run,
    pub sender: u64,
    pub target: u64,
    pub sequence: u64,
    pub ack: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    Version,
    Features,
    Malformed,
    History,
    Capacity,
}

impl Kind {
    fn read(byte: u8) -> Result<Self, Fault> {
        Ok(match byte {
            0 => Kind::Hello,
            1 => Kind::Welcome,
            2 => Kind::Reliable,
            3 => Kind::Realtime,
            4 => Kind::Ack,
            5 => Kind::Resync,
            6 => Kind::Reject,
            7 => Kind::Gap,
            8 => Kind::Batch,
            9 => Kind::Visual,
            10 => Kind::Roster,
            11 => Kind::Removed,
            12 => Kind::RosterAck,
            13 => Kind::Rebind,
            _ => return Err(Fault::Malformed),
        })
    }
}

impl Header {
    pub(super) fn write(self, payload: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(HEADER + payload.len());
        bytes.extend_from_slice(MAGIC);
        bytes.push(REVISION);
        bytes.push(self.kind as u8);
        bytes.extend_from_slice(&self.features.to_le_bytes());
        for v in [
            self.run.session,
            self.run.epoch,
            self.sender,
            self.target,
            self.sequence,
            self.ack,
        ] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        bytes.extend_from_slice(payload);
        bytes
    }

    /// One negative response to an initial FEW5/2 through /5 greeting. No legacy
    /// record enters the application parser or becomes session state.
    pub(super) fn reject_legacy_greeting(bytes: &[u8], local: u64, run: Run) -> Option<Self> {
        if bytes.len() != HEADER || bytes[5] != Kind::Hello as u8 {
            return None;
        }
        let revision = bytes[4];
        if !matches!(revision, 2..=5) {
            return None;
        }
        let (old, _) = Self::parse_revision(bytes, revision).ok()?;
        if old.sender == local || old.target != 0 || old.sequence != 1 || old.ack != 0 {
            return None;
        }
        // Only a primary host/guest pair can be in this initial state.
        // Echo the host's session solely inside the refusal.
        let echo = match (run == Run::default(), old.run == Run::default()) {
            (false, true) => run,
            (true, false) => old.run,
            _ => return None,
        };
        Some(Self {
            kind: Kind::Reject,
            features: SUPPORT,
            run: echo,
            sender: local,
            target: old.sender,
            sequence: 0,
            ack: 0,
        })
    }

    pub(super) fn parse(bytes: &[u8]) -> Result<(Self, &[u8]), Fault> {
        Self::parse_revision(bytes, REVISION)
    }

    fn parse_revision(bytes: &[u8], revision: u8) -> Result<(Self, &[u8]), Fault> {
        if bytes.get(..4) != Some(&MAGIC[..]) || bytes.get(4) != Some(&revision) {
            return Err(Fault::Version);
        }
        if !(HEADER..=MAX_FRAME).contains(&bytes.len()) {
            return Err(Fault::Malformed);
        }
        let kind = Kind::read(bytes[5])?;
        let features = u16::from_le_bytes([bytes[6], bytes[7]]);
        if features & REQUIRED != REQUIRED {
            return Err(Fault::Features);
        }
        let read = |start: usize| u64::from_le_bytes(bytes[start..start + 8].try_into().unwrap());
        let header = Self {
            kind,
            features,
            run: Run {
                session: read(8),
                epoch: read(16),
            },
            sender: read(24),
            target: read(32),
            sequence: read(40),
            ack: read(48),
        };
        header.validate(&bytes[HEADER..])
    }

    fn validate(self, body: &[u8]) -> Result<(Self, &[u8]), Fault> {
        let header = self;
        let kind = self.kind;
        let valid = match kind {
            Kind::Reliable => header.sequence != 0 && body.len() > 8,
            Kind::Visual => header.sequence != 0 && (9..=8 + VISUAL_FRAGMENT).contains(&body.len()),
            Kind::Realtime | Kind::Batch => header.sequence != 0 && !body.is_empty(),
            Kind::Roster => {
                header.sequence != 0
                    && (16..=250 * 16).contains(&body.len())
                    && body.len() % 16 == 0
            }
            Kind::Hello | Kind::Welcome | Kind::RosterAck | Kind::Rebind => {
                header.sequence != 0 && body.is_empty()
            }
            _ => body.is_empty() && header.sequence == 0,
        };
        if !valid
            || header.sender == 0
            || (kind != Kind::Hello && header.target == 0)
            || ((header.run.session == 0 || header.run.epoch == 0)
                && !(kind == Kind::Hello && header.run == Run::default()))
        {
            return Err(Fault::Malformed);
        }
        Ok((header, body))
    }
}

pub(super) fn encode(msg: &NetMsg) -> Vec<u8> {
    if let NetMsg::PlayerFrame { data } = msg
        && let Some(packed) = fixed::pack(data)
    {
        return packed;
    }
    lz4_flex::compress_prepend_size(&bitcode::encode(msg))
}

pub(super) fn decode(body: &[u8]) -> Result<NetMsg, Fault> {
    if body.len() > MAX_BODY {
        return Err(Fault::Capacity);
    }
    if body.get(3) == Some(&fixed::TAG) {
        return fixed::unpack(body);
    }
    let raw = decompress_bounded(body).ok_or(Fault::Malformed)?;
    decode_record(&raw)
}

// Shared with core/player_frame.lua. An extended frame contains one
// fixed-purpose bitser value; Lua validates its types before use.
pub(super) fn player_frame_valid(data: &[u8]) -> bool {
    match data.first() {
        Some(0) => (2..=MAX_BODY).contains(&data.len()),
        Some(&flags @ 0x80..=0x8f) => {
            data.len() == 104
                && flags & 3 != 2
                && (flags & 1 != 0 || data[1..3] == [0, 0])
                && (flags & 4 != 0 || data[3] == 0)
                && data[80] <= 1
        }
        _ => false,
    }
}

fn decode_record(raw: &[u8]) -> Result<NetMsg, Fault> {
    let msg = bitcode::decode::<NetMsg>(raw).map_err(|_| Fault::Malformed)?;
    use super::world::map::{PER_PACKET, WINDOW};
    let valid = match &msg {
        NetMsg::WorldMessage(world) => world.valid(),
        NetMsg::ResumeGame { generation, .. } => *generation != 0,
        NetMsg::ReleaseOffer { signed } => (1..=crate::release_manifest::LIMIT).contains(&signed.len()),
        NetMsg::PlayerFrame { data } => player_frame_valid(data),
        NetMsg::SkinAsset { data } => (1..=MAX_SKIN).contains(&data.len()),
        NetMsg::MapCredit { view, count } => *view != 0 && (1..=WINDOW).contains(count),
        NetMsg::MapWindow { view, tiles } => {
            *view != 0
                && (1..=PER_PACKET).contains(&tiles.len())
                && tiles
                    .iter()
                    .all(|(coord, data)| coord.valid() && data.valid())
        }
        _ => true,
    };
    if !valid {
        return Err(Fault::Malformed);
    }
    Ok(msg)
}

// One assembly each for causal traffic and optional visual data. A single
// sequence space validates admission, with only contiguous fragments per class.
#[derive(Default)]
pub(super) struct Assembly {
    bytes: Vec<u8>,
    expected: usize,
}

impl Assembly {
    pub(super) fn batch(&self, bytes: &[u8]) -> Result<Vec<NetMsg>, Fault> {
        if !self.bytes.is_empty() || bytes.len() > MAX_BATCH + 32 {
            return Err(Fault::Malformed);
        }
        let (size, block) =
            lz4_flex::block::uncompressed_size(bytes).map_err(|_| Fault::Malformed)?;
        if !(1..=MAX_BATCH).contains(&size) {
            return Err(Fault::Malformed);
        }
        let mut scratch = [0; MAX_BATCH];
        let raw = &mut scratch[..size];
        let written = lz4_flex::block::decompress_into(block, raw).map_err(|_| Fault::Malformed)?;
        if written != size || !(2..=MAX_RECORDS).contains(&raw[0]) {
            return Err(Fault::Malformed);
        }
        let mut tail = &raw[1..];
        let mut result = Vec::with_capacity(raw[0] as usize);
        for _ in 0..raw[0] {
            let (len, rest) = tail.split_at_checked(2).ok_or(Fault::Malformed)?;
            let len = u16::from_le_bytes(len.try_into().unwrap()) as usize;
            let (record, rest) = rest.split_at_checked(len).ok_or(Fault::Malformed)?;
            result.push(decode_record(record)?);
            tail = rest;
        }
        if !tail.is_empty() {
            return Err(Fault::Malformed);
        }
        Ok(result)
    }

    pub(super) fn accept(&mut self, bytes: &[u8]) -> Result<Option<NetMsg>, Fault> {
        self.part(bytes, false)
    }

    pub(super) fn visual(&mut self, bytes: &[u8]) -> Result<Option<NetMsg>, Fault> {
        self.part(bytes, true)
    }

    fn part(&mut self, bytes: &[u8], visual: bool) -> Result<Option<NetMsg>, Fault> {
        let (max_size, part_limit) = if visual {
            (MAX_VISUAL, VISUAL_FRAGMENT)
        } else {
            (MAX_BODY, FRAGMENT)
        };
        if bytes.len() <= 8 || bytes.len() > 8 + part_limit {
            return Err(Fault::Malformed);
        }
        let total = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        let part = &bytes[8..];
        if total > max_size
            || offset != self.bytes.len()
            || (offset != 0 && total != self.expected)
            || offset + part.len() > total
        {
            return Err(Fault::Malformed);
        }
        let complete = |data: &[u8]| {
            if visual {
                let (size, _) =
                    lz4_flex::block::uncompressed_size(data).map_err(|_| Fault::Malformed)?;
                if size > MAX_VISUAL {
                    return Err(Fault::Capacity);
                }
            }
            let msg = decode(data)?;
            if visual && !msg.visual_only() {
                return Err(Fault::Malformed);
            }
            Ok(Some(msg))
        };
        if offset == 0 && part.len() == total {
            return complete(part);
        }
        self.expected = total;
        self.bytes.extend_from_slice(part);
        if self.bytes.len() < total {
            return Ok(None);
        }
        self.expected = 0;
        complete(&std::mem::take(&mut self.bytes))
    }
}

// Batch a short contiguous prefix under load. A single LZ4 block amortizes the
// envelope and repeated fields. No action may cross or bypass a batch.
const MAX_BATCH: usize = 1024;
const MAX_RECORDS: u8 = 64;
pub(super) fn batch<'a>(records: impl Iterator<Item = &'a [u8]>) -> Option<(Vec<u8>, usize)> {
    // Bound stack use and avoid allocating one Vec for every tiny event.
    let mut raw = [0; MAX_BATCH];
    let mut used = 1;
    for record in records.take(MAX_RECORDS as usize) {
        let (size, block) = lz4_flex::block::uncompressed_size(record).ok()?;
        if size == 0 || size > MAX_BATCH.saturating_sub(used + 2) {
            break;
        }
        raw[used..used + 2].copy_from_slice(&(size as u16).to_le_bytes());
        used += 2;
        if lz4_flex::block::decompress_into(block, &mut raw[used..used + size]).ok()? != size {
            return None;
        }
        raw[0] += 1;
        used += size;
    }
    (raw[0] >= 2).then(|| {
        (
            lz4_flex::compress_prepend_size(&raw[..used]),
            raw[0] as usize,
        )
    })
}

#[cfg(test)]
pub(super) fn fragment(data: &[u8], offset: usize) -> Vec<u8> {
    fragment_limited(data, offset, FRAGMENT)
}

pub(super) fn fragment_limited(data: &[u8], offset: usize, limit: usize) -> Vec<u8> {
    let part = &data[offset..data.len().min(offset + limit)];
    let mut payload = Vec::with_capacity(8 + part.len());
    payload.extend_from_slice(&(data.len() as u32).to_le_bytes());
    payload.extend_from_slice(&(offset as u32).to_le_bytes());
    payload.extend_from_slice(part);
    payload
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn header_is_explicit_and_versioned() {
        let header = Header {
            kind: Kind::Hello,
            features: SUPPORT,
            run: Run {
                session: 1,
                epoch: 2,
            },
            sender: 3,
            target: 4,
            sequence: 5,
            ack: 6,
        };
        let raw = header.write(&[]);
        assert_eq!(raw.len(), 56);
        assert_eq!(&raw[..8], b"FEW5\x06\x00\xff\xff");
        let mut old = raw.clone();
        old[7] = 0x7f;
        assert!(Header::parse(&old).is_err());
        for (i, word) in raw[8..].chunks_exact(8).enumerate() {
            assert_eq!(word, ((i + 1) as u64).to_le_bytes());
        }
        assert_eq!(Header::parse(&raw).unwrap().0, header);
        for n in 0..raw.len() {
            assert!(Header::parse(&raw[..n]).is_err());
        }
        assert_eq!(
            Header::parse(&encode(&NetMsg::Welcome)),
            Err(Fault::Version)
        );
        let mut other = raw.clone();
        other[4] = 1; // 5.0.0 has neither the heart-only preset nor host update offers
        assert_eq!(Header::parse(&other), Err(Fault::Version));
        other[4] = 2; // would treat a consumed projectile as an ordinary live removal
        assert_eq!(Header::parse(&other), Err(Fault::Version));
        other[4] = 3; // no generation on die kicks
        assert_eq!(Header::parse(&other), Err(Fault::Version));
        other[4] = 4; // old update offers and gameplay files
        assert_eq!(Header::parse(&other), Err(Fault::Version));
        other[4] = 5; // 5.4.0 can duplicate currency when replaying distant deaths
        assert_eq!(Header::parse(&other), Err(Fault::Version));
        other[4] = REVISION + 1;
        assert_eq!(Header::parse(&other), Err(Fault::Version));
        other = raw.clone();
        other[6] = 1;
        assert_eq!(Header::parse(&other), Err(Fault::Features));
        other = raw.clone();
        other[7] = 3;
        assert_eq!(Header::parse(&other), Err(Fault::Features));
        other[7] = 1;
        assert_eq!(Header::parse(&other), Err(Fault::Features));
        assert_eq!(REQUIRED, u16::MAX);
    }
    #[test]
    fn packed_prefix_is_exact_bounded_and_round_trips() {
        let one = encode(&NetMsg::Welcome);
        let too_big = u32::MAX.to_le_bytes();
        assert!(batch([one.as_slice(), &too_big].into_iter()).is_none());
        let (body, count) = batch(std::iter::repeat(one.as_slice())).unwrap();
        assert_eq!(count, MAX_RECORDS as usize);
        let raw = lz4_flex::decompress_size_prepended(&one).unwrap();
        let mut expected = vec![MAX_RECORDS];
        for _ in 0..MAX_RECORDS {
            expected.extend_from_slice(&(raw.len() as u16).to_le_bytes());
            expected.extend_from_slice(&raw);
        }
        assert_eq!(body, lz4_flex::compress_prepend_size(&expected));
        let assembly = Assembly::default();
        assert_eq!(assembly.batch(&body).unwrap().len(), count);
        for n in 0..body.len() {
            assert!(assembly.batch(&body[..n]).is_err());
        }
        let mut mismatch = body;
        mismatch[0] ^= 1;
        assert!(assembly.batch(&mismatch).is_err());
        let a = lz4_flex::compress_prepend_size(&[1; 500]);
        let b = lz4_flex::compress_prepend_size(&[2; MAX_BATCH - 500 - 5]);
        let (full, n) = batch([a.as_slice(), &b, &one].into_iter()).unwrap();
        assert_eq!(n, 2);
        assert_eq!(
            lz4_flex::decompress_size_prepended(&full).unwrap().len(),
            MAX_BATCH
        );
    }

    #[test]
    fn contiguous_fragments_only_and_decompressed_size_is_exact() {
        let data = vec![42; 100_000];
        let bytes = encode(&NetMsg::ModRaw { data: data.clone() });
        let mut partial = Assembly::default();
        let first = fragment(&bytes, 0);
        assert!(partial.accept(&first[..19]).unwrap().is_none());
        assert_eq!(partial.accept(&first).unwrap_err(), Fault::Malformed);
        assert!(
            matches!(partial.accept(&fragment(&bytes,11)),Ok(Some(NetMsg::ModRaw{data:d})) if d==data)
        );
        let mut mismatch = bytes;
        mismatch[0] = mismatch[0].wrapping_add(1);
        assert!(decode(&mismatch).is_err());
        let mut bogus = first;
        bogus[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(partial.accept(&bogus).unwrap_err(), Fault::Malformed);
    }
}
