//! One independent Opus state per speaker. Use a single bounded source per
//! speaker instead of appending to an unbounded rodio sink on every packet.
use super::{CHANNELS, FRAME_BYTES, FRAME_SIZE, MAX_FRAMES, SAMPLE_RATE};
use crate::{AudioSettings, net::omni::OmniPeerId};
use crossbeam::queue::ArrayQueue;
use opus::Decoder;
use rodio::Source;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const PLAYOUT_FRAMES: usize = 6;
const PLAYOUT_AGE: Duration = Duration::from_millis(140);

struct Decoded {
    at: Instant,
    pcm: [f32; FRAME_SIZE],
}

pub(super) struct Speaker {
    decoder: Decoder,
    output: Arc<ArrayQueue<Decoded>>,
    last: Option<Instant>,
}

pub(super) struct VoiceSource {
    output: Weak<ArrayQueue<Decoded>>,
    current: [f32; FRAME_SIZE],
    read: usize,
}

impl Iterator for VoiceSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.read == FRAME_SIZE {
            let queue = self.output.upgrade()?;
            self.current.fill(0.0);
            self.read = 0;
            // Silence on underflow. Never block the playback thread.
            for _ in 0..PLAYOUT_FRAMES {
                let Some(next) = queue.pop() else {
                    break;
                };
                if next.at.elapsed() <= PLAYOUT_AGE {
                    self.current = next.pcm;
                    break;
                }
            }
        }
        let value = self.current[self.read];
        self.read += 1;
        Some(value)
    }
}

impl Source for VoiceSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        1
    }
    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE as u32
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

pub(super) fn valid(packets: &[Vec<u8>]) -> bool {
    (1..=MAX_FRAMES).contains(&packets.len())
        && packets.iter().all(|p| {
            (2..=FRAME_BYTES).contains(&p.len())
                && opus::packet::get_nb_samples(p, SAMPLE_RATE as u32)
                    .is_ok_and(|n| n == FRAME_SIZE)
        })
}

pub(super) fn gain(
    audio: &AudioSettings,
    src: OmniPeerId,
    listener: (i32, i32),
    sound: (i32, i32),
    global: bool,
    input: f32,
) -> Option<f32> {
    if audio.disabled || audio.mute_out || !input.is_finite() || !(0.0..=8.0).contains(&input) {
        return None;
    }
    let level = audio.volume.get(&src).copied().unwrap_or(1.0) * audio.global_output_volume * input;
    if !level.is_finite() || level <= 0.0 {
        return None;
    }
    if global {
        return Some(level);
    }
    let dx = listener.0.abs_diff(sound.0) as u64;
    let dy = listener.1.abs_diff(sound.1) as u64;
    let distance = (dx * dx).saturating_add(dy * dy);
    if distance > audio.range.saturating_pow(2) || !audio.dropoff.is_finite() {
        return None;
    }
    Some(level / (1.0 + audio.dropoff.max(0.0) * (distance as f32 / 262_144.0)))
}

impl Speaker {
    pub(super) fn new() -> opus::Result<(Self, VoiceSource)> {
        let output = Arc::new(ArrayQueue::new(PLAYOUT_FRAMES));
        let source = VoiceSource {
            output: Arc::downgrade(&output),
            current: [0.0; FRAME_SIZE],
            read: FRAME_SIZE,
        };
        let decoder = Decoder::new(SAMPLE_RATE as u32, CHANNELS)?;
        Ok((
            Self {
                decoder,
                output,
                last: None,
            },
            source,
        ))
    }
    pub(super) fn enqueue(&mut self, packets: &[Vec<u8>], volume: f32, at: Instant) {
        if self
            .last
            .is_some_and(|last| at.saturating_duration_since(last) > Duration::from_millis(500))
        {
            let _ = self.decoder.reset_state();
        }
        for packet in packets {
            let mut pcm = [0.0; FRAME_SIZE];
            if let Ok(FRAME_SIZE) = self.decoder.decode_float(packet, &mut pcm, false) {
                for x in &mut pcm {
                    *x = (*x * volume).clamp(-1.0, 1.0);
                }
                self.last = Some(at);
                self.output.force_push(Decoded { at, pcm });
            }
        }
    }

    #[cfg(test)]
    pub(super) fn depth(&self) -> usize {
        self.output.len()
    }
}
