//! Device-free tests exercise the real resampler, Opus codec, FEW5 payload,
//! and rodio source. No microphone or speakers are opened here.
use super::{
    capture::{Capture, Transmit},
    playback::{gain, valid},
    *,
};
use crate::net::{messages::NetMsg, protocol};
use opus::{Application, Encoder};
use rubato::{FftFixedIn, Resampler};
use std::f32::consts::TAU;

fn tone(n: usize, rate: usize, hz: f32) -> Vec<f32> {
    (0..n)
        .map(|i| (TAU * hz * i as f32 / rate as f32).sin() * 0.4)
        .collect()
}

fn encode(rate: usize, hz: f32, pressure: u32, channels: usize) -> Vec<Vec<Vec<u8>>> {
    let mut tx = Transmit::new().unwrap();
    let mut input = Capture::new(rate, channels, tx.shared.clone()).unwrap();
    let start = Instant::now();
    assert!(tx.poll(true, pressure, start).is_empty());
    let signal = tone(rate, rate, hz);
    let mut bursts = Vec::new();
    for (i, piece) in signal.chunks_exact(rate / 50).enumerate() {
        let now = start + Duration::from_millis(i as u64 * 20);
        let interleaved: Vec<i16> = piece
            .iter()
            .flat_map(|x| std::iter::repeat_n((*x * 32768.0) as i16, channels))
            .collect();
        // Device callbacks rarely line up exactly with the Opus framing.
        for portion in interleaved.chunks(137 * channels) {
            input.samples(portion, now);
        }
        let data = tx.poll(true, pressure, now);
        if !data.is_empty() {
            bursts.push(data);
        }
    }
    let final_batch = tx.poll(true, pressure, start + Duration::from_millis(1050));
    if !final_batch.is_empty() {
        bursts.push(final_batch);
    }
    bursts
}

#[test]
fn old_44100_block_size_breaks_opus_new_path_always_has_twenty_ms() {
    let mut old = FftFixedIn::<f32>::new(44_100, SAMPLE_RATE, FRAME_SIZE, 8, 1).unwrap();
    let mut encoder = Encoder::new(SAMPLE_RATE as u32, CHANNELS, Application::Audio).unwrap();
    let mut errors = 0;
    for _ in 0..50 {
        let v = old.process(&[vec![0.4f32; FRAME_SIZE]], None).unwrap();
        if encoder.encode_float(&v[0], &mut [0u8; 1024]).is_err() {
            errors += 1;
        }
    }
    println!("v4.17 resampler at 44100 Hz: {errors}/50 rejected Opus calls");
    assert!(errors > 0);
    for (rate, channels) in [
        (8000, 1),
        (16000, 1),
        (44100, 2),
        (48000, 1),
        (48000, 6),
        (96000, 2),
        (192000, 2),
    ] {
        let bursts = encode(rate, 330.0, 0, channels);
        assert!(bursts.iter().all(|b| valid(b)));
        assert_eq!(
            bursts.iter().map(Vec::len).sum::<usize>(),
            50,
            "{rate} Hz {channels} channels"
        );
        assert_eq!(bursts.len(), 25);
    }
}

#[test]
fn pressure_reduces_datagram_count_and_every_burst_fits_the_direct_datagram() {
    let mut previous = usize::MAX;
    for pressure in [0, 1, 2] {
        let bursts = encode(48_000, 920.0, pressure, 2);
        let mut bytes = 0;
        assert_eq!(bursts.iter().map(Vec::len).sum::<usize>(), 50);
        assert!(bursts.len() < previous);
        previous = bursts.len();
        for burst in &bursts {
            assert!(valid(burst));
            let message = NetMsg::AudioData(burst.clone(), false, -9876543, 330000, 1.0);
            let wire = protocol::encode(&message);
            assert!(message.allow_best_effort());
            assert!(wire.len() + protocol::HEADER <= 1024);
            bytes += wire.len() + protocol::HEADER;
            assert!(matches!(protocol::decode(&wire),Ok(NetMsg::AudioData(p,..)) if p==*burst));
        }
        println!(
            "pressure={pressure} packets={} FEW5 bytes={bytes}",
            bursts.len()
        );
    }
}

#[test]
fn mute_resume_invalidates_partial_audio_and_limits_callback_backlog() {
    let mut tx = Transmit::new().unwrap();
    let mut rx = Capture::new(SAMPLE_RATE, 1, tx.shared.clone()).unwrap();
    let t = Instant::now();
    let frame = tone(FRAME_SIZE, SAMPLE_RATE, 440.0);
    assert!(tx.poll(true, 0, t).is_empty());
    rx.samples(&frame, t);
    rx.samples(&frame[..FRAME_SIZE - 1], t);
    assert!(tx.poll(true, 0, t).is_empty());
    assert!(tx.poll(false, 0, t).is_empty());
    assert!(tx.poll(true, 0, t).is_empty());
    rx.samples(&frame[..1], t);
    assert!(tx.poll(true, 0, t + Duration::from_millis(30)).is_empty());
    for _ in 0..500 {
        rx.samples(&frame, t);
    }
    assert_eq!(tx.poll(true, 0, t).len(), MAX_FRAMES);
    for _ in 0..200 {
        rx.samples(&frame, t);
    }
    assert!(tx.poll(true, 0, t + Duration::from_secs(120)).is_empty());
    assert!(tx.poll(false, 0, t).is_empty());
    rx.samples(&frame, t);
    assert!(tx.poll(true, 0, t).is_empty());
    assert!(Capture::new(0, 1, tx.shared.clone()).is_none());
    assert!(Capture::new(48_000, 0, tx.shared.clone()).is_none());
}

#[test]
fn codec_state_is_per_speaker_playback_is_bounded_and_disappears_on_departure() {
    let a = encode(48_000, 220.0, 0, 1);
    let b = encode(48_000, 950.0, 0, 1);
    let (mut first, mut stream_a) = Speaker::new().unwrap();
    let (mut second, mut stream_b) = Speaker::new().unwrap();
    let (mut reference, mut only_a) = Speaker::new().unwrap();
    let mut energy = 0.0;
    let mut difference = 0.0;
    for (one, two) in a.iter().zip(&b) {
        let now = Instant::now();
        first.enqueue(one, 1.0, now);
        second.enqueue(two, 1.0, now);
        reference.enqueue(one, 1.0, now);
        for _ in 0..one.len() * FRAME_SIZE {
            let x = stream_a.next().unwrap();
            let y = stream_b.next().unwrap();
            assert_eq!(x, only_a.next().unwrap());
            energy += x * x;
            difference += (x - y).abs();
        }
    }
    assert!(energy > 2.0 && difference > 1.0);
    for burst in &a {
        first.enqueue(burst, 1.0, Instant::now());
        assert!(first.depth() <= 6);
    }
    drop(first);
    assert!(stream_a.next().is_none());
    second.enqueue(&b[0], 1.0, Instant::now() - Duration::from_secs(1));
    assert!(stream_b.by_ref().take(FRAME_SIZE).all(|x| x == 0.0));
    let (mixer, mut output) = rodio::mixer::mixer(1, 48_000);
    mixer.add(only_a);
    reference.enqueue(&a[2], 1.0, Instant::now());
    assert!(output.by_ref().take(FRAME_SIZE).any(|x| x.abs() > 0.0001));
    drop(reference);
    assert!(output.take(FRAME_SIZE * 2).count() <= FRAME_SIZE);
}

#[test]
fn malformed_voice_extreme_positions_and_mutes_are_safe() {
    let mut audio = AudioSettings::default();
    let id = OmniPeerId(7);
    let edge = (i32::MIN, i32::MIN);
    assert!(gain(&audio, id, edge, (i32::MAX, i32::MAX), false, 1.0).is_none());
    assert_eq!(gain(&audio, id, edge, (0, 0), true, 1.0), Some(1.0));
    assert!(gain(&audio, id, edge, edge, false, f32::NAN).is_none());
    assert!(gain(&audio, id, edge, edge, false, 1e20).is_none());
    audio.volume.insert(id, 0.5);
    assert_eq!(gain(&audio, id, (0, 0), (512, 0), false, 1.0), Some(0.25));
    audio.mute_out = true;
    assert!(gain(&audio, id, edge, edge, true, 1.0).is_none());
    assert!(!valid(&[]));
    assert!(!valid(&[vec![]]));
    assert!(!valid(&[vec![0; FRAME_BYTES + 1]]));
    assert!(!valid(&vec![vec![0, 1]; MAX_FRAMES + 1]));
    audio.disabled = true;
    let mut manager = AudioManager::new(&audio);
    assert_eq!(manager.device_status(), (false, false));
    assert!(manager.poll(true, 0).is_empty());
}
