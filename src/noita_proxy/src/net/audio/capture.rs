//! The audio callback may run while the network loop is busy. Keep only the
//! newest 80 ms, without a blocking channel or an unbounded Vec. The consumer
//! performs Opus encoding after checking the microphone gate and wall clock.
use super::{CHANNELS, FRAME_BYTES, FRAME_SIZE, MAX_FRAMES, SAMPLE_RATE};
use cpal::{FromSample, Sample};
use crossbeam::queue::ArrayQueue;
use opus::{Application, Bitrate, Encoder};
use rubato::{FftFixedInOut, Resampler};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

const MAX_AGE: Duration = Duration::from_millis(100);
struct Frame {
    epoch: u64,
    at: Instant,
    pcm: [f32; FRAME_SIZE],
}

pub(super) struct VoiceQueue {
    // Odd values open the gate. A different generation invalidates even a
    // partially filled frame if mute or push-to-talk changed during capture.
    epoch: AtomicU64,
    frames: ArrayQueue<Frame>,
}

impl VoiceQueue {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            epoch: AtomicU64::new(0),
            frames: ArrayQueue::new(MAX_FRAMES),
        })
    }
    fn gate(&self, open: bool) -> u64 {
        let epoch = self.epoch.load(Ordering::Acquire);
        if (epoch & 1 != 0) == open {
            return epoch;
        }
        let epoch = epoch.wrapping_add(1);
        self.epoch.store(epoch, Ordering::Release);
        epoch
    }
}

pub(super) struct Capture {
    shared: Arc<VoiceQueue>,
    epoch: u64,
    channels: usize,
    // At 48 kHz we only convert the input sample type and mix channels.
    filter: Option<FftFixedInOut<f32>>,
    mono: Vec<f32>,
    resampled: Vec<f32>,
    partial: [f32; FRAME_SIZE],
    filled: usize,
}

impl Capture {
    pub(super) fn new(rate: usize, channels: usize, shared: Arc<VoiceQueue>) -> Option<Self> {
        if !(8000..=192000).contains(&rate) || !(1..=32).contains(&channels) {
            return None;
        }
        let filter = if rate == SAMPLE_RATE {
            None
        } else {
            // Fixed input/output ratio. Reject exotic rates that would need
            // over 100 ms of buffering for a single integer-rate FFT block.
            let (mut n, mut d) = (rate, SAMPLE_RATE);
            while d != 0 {
                (n, d) = (d, n % d);
            }
            if n < 10 {
                return None;
            }
            Some(FftFixedInOut::new(rate, SAMPLE_RATE, rate / 50, 1).ok()?)
        };
        let input = filter.as_ref().map_or(0, Resampler::input_frames_next);
        let output = filter.as_ref().map_or(0, Resampler::output_frames_next);
        Some(Self {
            shared,
            epoch: 0,
            channels,
            filter,
            mono: Vec::with_capacity(input),
            resampled: vec![0.0; output],
            partial: [0.0; FRAME_SIZE],
            filled: 0,
        })
    }

    pub(super) fn samples<T: Sample>(&mut self, data: &[T], now: Instant)
    where
        f32: FromSample<T>,
    {
        let epoch = self.shared.epoch.load(Ordering::Acquire);
        if epoch != self.epoch {
            self.epoch = epoch;
            self.filled = 0;
            self.mono.clear();
            if let Some(filter) = self.filter.as_mut() {
                filter.reset();
            }
        }
        if epoch & 1 == 0 {
            return;
        }
        for frame in data.chunks_exact(self.channels) {
            let mut sum = 0.0;
            for &sample in frame {
                let x = f32::from_sample(sample);
                if x.is_finite() {
                    sum += x.clamp(-1.0, 1.0);
                }
            }
            let value = sum / self.channels as f32;
            let Some(filter) = self.filter.as_mut() else {
                self.accept(value, now);
                continue;
            };
            self.mono.push(value);
            if self.mono.len() < filter.input_frames_next() {
                continue;
            }
            let result = filter.process_into_buffer(
                &[&self.mono],
                std::slice::from_mut(&mut self.resampled),
                None,
            );
            self.mono.clear();
            if let Ok((_, written)) = result {
                for i in 0..written {
                    self.accept(self.resampled[i], now);
                }
            } else {
                self.filled = 0;
                filter.reset();
            }
        }
    }

    fn accept(&mut self, value: f32, at: Instant) {
        self.partial[self.filled] = value.clamp(-1.0, 1.0);
        self.filled += 1;
        if self.filled == FRAME_SIZE {
            self.filled = 0;
            self.shared.frames.force_push(Frame {
                epoch: self.epoch,
                at,
                pcm: self.partial,
            });
        }
    }
}

pub(super) struct Transmit {
    pub(super) shared: Arc<VoiceQueue>,
    encoder: Encoder,
    epoch: u64,
    bitrate: i32,
    first: Option<Instant>,
    pending: Vec<Vec<u8>>,
}

impl Transmit {
    pub(super) fn new() -> opus::Result<Self> {
        let mut encoder = Encoder::new(SAMPLE_RATE as u32, CHANNELS, Application::Voip)?;
        encoder.set_complexity(5)?;
        encoder.set_vbr(true)?;
        encoder.set_vbr_constraint(true)?;
        encoder.set_dtx(true)?;
        Ok(Self {
            shared: VoiceQueue::new(),
            encoder,
            epoch: 0,
            bitrate: 0,
            first: None,
            pending: Vec::new(),
        })
    }

    pub(super) fn poll(&mut self, open: bool, pressure: u32, now: Instant) -> Vec<Vec<u8>> {
        let epoch = self.shared.gate(open);
        if self.epoch != epoch {
            self.epoch = epoch;
            self.first = None;
            self.pending.clear();
            let _ = self.encoder.reset_state();
        }
        if !open {
            while self.shared.frames.pop().is_some() {}
            return vec![];
        }
        let (rate, group) = match pressure {
            0 => (20_000, 2),
            1 => (14_000, 3),
            _ => (10_000, 4),
        };
        if self.bitrate != rate && self.encoder.set_bitrate(Bitrate::Bits(rate)).is_ok() {
            self.bitrate = rate;
        }
        if self
            .first
            .is_some_and(|t| now.saturating_duration_since(t) > MAX_AGE)
        {
            self.pending.clear();
            self.first = None;
            let _ = self.encoder.reset_state();
        }
        // Catch up to the latest frames after a slow tick. Never allow
        // buffered audio to wait behind old work for a whole second.
        for _ in 0..MAX_FRAMES {
            let Some(frame) = self.shared.frames.pop() else {
                break;
            };
            if frame.epoch != epoch || now.saturating_duration_since(frame.at) > MAX_AGE {
                continue;
            }
            let mut bytes = [0u8; FRAME_BYTES];
            if let Ok(n) = self.encoder.encode_float(&frame.pcm, &mut bytes)
                && n > 1
            {
                if self.pending.len() == MAX_FRAMES {
                    self.pending.remove(0);
                }
                self.first.get_or_insert(frame.at);
                self.pending.push(bytes[..n].to_vec());
            }
        }
        let timeout = Duration::from_millis((group as u64 - 1) * 20 + 5);
        if self.pending.len() >= group
            || self
                .first
                .is_some_and(|t| now.saturating_duration_since(t) >= timeout)
        {
            self.first = None;
            std::mem::take(&mut self.pending)
        } else {
            vec![]
        }
    }
}
