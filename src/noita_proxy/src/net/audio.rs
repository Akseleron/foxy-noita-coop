//! Voice is independent of reliable gameplay. The connection owns both
//! devices. Closing a lobby drops the streams and all codec state.
use crate::{AudioSettings, net::omni::OmniPeerId};
use capture::{Capture, Transmit};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use opus::Channels;
use playback::Speaker;
use rodio::{OutputStream, OutputStreamBuilder};
use std::collections::{HashMap, hash_map::Entry};
use std::time::{Duration, Instant};
use tracing::warn;

mod capture;
mod playback;
#[cfg(test)]
mod tests;

const SAMPLE_RATE: usize = 48_000;
const FRAME_SIZE: usize = 960;
const MAX_FRAMES: usize = 4;
const FRAME_BYTES: usize = 210;
const CHANNELS: Channels = Channels::Mono;

/// Keep the stream on the network worker that owns it. CPAL manages its
/// device callback. No detached forever-sleeping microphone thread.
pub(crate) struct AudioManager {
    input: Option<(cpal::Stream, Transmit)>,
    speakers: HashMap<OmniPeerId, Speaker>,
    output: Option<OutputStream>,
}

pub(crate) fn audio_host() -> cpal::Host {
    #[cfg(target_os = "linux")]
    if let Some(host) = cpal::available_hosts()
        .into_iter()
        .find(|id| *id == cpal::HostId::Jack)
        .and_then(|id| cpal::host_from_id(id).ok())
    {
        return host;
    }
    cpal::default_host()
}

fn typed_input<T: SizedSample>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut input: Capture,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    f32: FromSample<T>,
{
    device.build_input_stream(
        config,
        move |samples: &[T], _| input.samples(samples, Instant::now()),
        |error| warn!("Microphone callback failed: {error}"),
        Some(Duration::from_millis(100)),
    )
}

fn open_input(host: &cpal::Host, selected: Option<&str>) -> eyre::Result<(cpal::Stream, Transmit)> {
    // Do not silently switch to a different microphone if a selected
    // device disappears. A missing input must not block listening.
    let device = match selected {
        Some(name) => host
            .input_devices()?
            .find(|d| d.name().is_ok_and(|n| n == name)),
        None => host.default_input_device(),
    }
    .ok_or_else(|| eyre::eyre!("No selected microphone available"))?;
    let cfg = device.default_input_config()?;
    let config = cfg.config();
    let tx = Transmit::new()?;
    let capture = Capture::new(
        config.sample_rate.0 as usize,
        config.channels as usize,
        tx.shared.clone(),
    )
    .ok_or_else(|| eyre::eyre!("Unsupported input rate or channel count"))?;
    let stream = match cfg.sample_format() {
        SampleFormat::F32 => typed_input::<f32>(&device, &config, capture),
        SampleFormat::F64 => typed_input::<f64>(&device, &config, capture),
        SampleFormat::I16 => typed_input::<i16>(&device, &config, capture),
        SampleFormat::U16 => typed_input::<u16>(&device, &config, capture),
        SampleFormat::I32 => typed_input::<i32>(&device, &config, capture),
        SampleFormat::U32 => typed_input::<u32>(&device, &config, capture),
        SampleFormat::I24 => typed_input::<cpal::I24>(&device, &config, capture),
        SampleFormat::I8 => typed_input::<i8>(&device, &config, capture),
        SampleFormat::U8 => typed_input::<u8>(&device, &config, capture),
        SampleFormat::I64 => typed_input::<i64>(&device, &config, capture),
        SampleFormat::U64 => typed_input::<u64>(&device, &config, capture),
        other => return Err(eyre::eyre!("Unsupported microphone sample format {other}")),
    }?;
    stream.play()?;
    Ok((stream, tx))
}

fn open_output(host: &cpal::Host, selected: Option<&str>) -> eyre::Result<OutputStream> {
    let mut stream = if let Some(name) = selected {
        let device = host
            .output_devices()?
            .find(|d| d.name().is_ok_and(|n| n == name))
            .ok_or_else(|| eyre::eyre!("Selected playback device unavailable"))?;
        OutputStreamBuilder::from_device(device)?.open_stream_or_fallback()?
    } else {
        OutputStreamBuilder::open_default_stream()?
    };
    stream.log_on_drop(false);
    Ok(stream)
}

impl AudioManager {
    pub fn new(audio: &AudioSettings) -> Self {
        if audio.disabled {
            return Self {
                input: None,
                output: None,
                speakers: HashMap::new(),
            };
        }
        let host = audio_host();
        let input = open_input(&host, audio.input_device.as_deref())
            .map_err(|e| warn!("Voice input unavailable: {e}"))
            .ok();
        let output = open_output(&host, audio.output_device.as_deref())
            .map_err(|e| warn!("Voice output unavailable: {e}"))
            .ok();
        Self {
            input,
            output,
            speakers: HashMap::new(),
        }
    }

    pub fn device_status(&self) -> (bool, bool) {
        (self.input.is_some(), self.output.is_some())
    }

    pub fn poll(&mut self, active: bool, pressure: u32) -> Vec<Vec<u8>> {
        let Some((_, tx)) = &mut self.input else {
            return vec![];
        };
        tx.poll(active, pressure, Instant::now())
    }

    pub fn departed(&mut self, id: OmniPeerId) {
        self.speakers.remove(&id);
    }

    pub fn reset(&mut self) {
        self.poll(false, 0);
        self.speakers.clear();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn play_audio(
        &mut self,
        audio: &AudioSettings,
        listener: (i32, i32),
        src: OmniPeerId,
        packets: &[Vec<u8>],
        global: bool,
        sound: (i32, i32),
        input: f32,
    ) {
        let Some(stream) = &self.output else {
            return;
        };
        let Some(volume) = playback::gain(audio, src, listener, sound, global, input) else {
            return;
        };
        if !playback::valid(packets) {
            return;
        }
        let speaker = match self.speakers.entry(src) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let Ok((speaker, source)) = Speaker::new() else {
                    return;
                };
                stream.mixer().add(source);
                e.insert(speaker)
            }
        };
        speaker.enqueue(packets, volume, Instant::now());
    }
}
