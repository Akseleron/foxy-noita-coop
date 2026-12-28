//! Two local TCP clients on one monotonic clock. Writes are offered to
//! genuine CLI proxies. No Lua runtime, physical network, or game process.
use super::{Client, In, Out, vectors::*};
use std::io::{BufWriter, Write};
use std::time::{Duration, Instant};

const ACTION: &[u8] = b"qa-checkpoint/";

fn action(index: u32) -> Vec<u8> {
    let mut bytes = ACTION.to_vec();
    bytes.extend(index.to_le_bytes());
    // Distinct, poorly compressible payloads, deterministic across runs.
    let mut n = index.wrapping_add(127);
    for _ in 0..80 {
        n = n.wrapping_mul(1664525).wrapping_add(1013904223);
        bytes.push((n >> 24) as u8);
    }
    bytes
}

pub(super) fn run(clients: &mut [Client], mode: &str) {
    assert_eq!(clients.len(), 2);
    assert!(matches!(mode, "few5" | "v417"));
    let few = mode == "few5";
    let ids = [clients[0].id, clients[1].id];
    let mut results = BufWriter::new(std::fs::File::create("arrivals.tsv").unwrap());
    writeln!(results, "receiver\tkind\tsource_ms\tsent_us\treceived_us").unwrap();
    println!("LINK READY");
    std::io::stdout().flush().unwrap();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    let [hz, seconds, stride]: [u32; 3] = line
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert!(
        matches!(hz, 5 | 20 | 50)
            && (2..=180).contains(&seconds)
            && matches!(stride, 100 | 200 | 500 | 1000)
    );
    let period = 1000 / hz;
    let motion = Motion::new(period);
    let count = seconds * 1000 / stride;
    let mut actions = [0, 0];
    let mut received = [0u32, 0];
    let mut previous = [0, 0];
    let mut sent = Vec::new();
    let start = Instant::now();
    let mut next = 0u32;
    let mut quiet = None;
    loop {
        let now = start.elapsed();
        assert!(
            now.as_secs() < u64::from(seconds) + 90,
            "Timed out waiting for ordered actions {actions:?}/{count}"
        );
        if next < seconds * 1000 && now.as_millis() >= u128::from(next) {
            let frame = motion.bytes(next, few);
            sent.push(now.as_micros());
            for c in clients.iter_mut() {
                if next.is_multiple_of(stride) {
                    c.socket
                        .write(&Out::Raw([&[6][..], &action(next)].concat()))
                        .unwrap();
                }
                if let Some(data) = frame.as_ref() {
                    let route = if few { 18 } else { 2 };
                    c.socket
                        .write(&Out::Raw([&[route][..], data].concat()))
                        .unwrap();
                }
                c.socket.flush().unwrap();
            }
            next += 20;
        }
        for (i, c) in clients.iter_mut().enumerate() {
            while let Some(message) = c.socket.try_read().unwrap_or_else(|error| {
                let _ = results.flush();
                panic!(
                    "TCP receiver {i} after {actions:?}/{count} ordered, {received:?} motion, source {next} ms: {error:?}"
                )
            }) {
                let t = start.elapsed().as_micros();
                let In::RawMessage(raw) = message else {
                    continue;
                };
                assert!(!raw.starts_with(b"\x02end_run "));
                if !matches!(raw.first(), Some(1 | 5)) {
                    continue;
                }
                assert_eq!(&raw[1..9], &ids[1 - i].0.to_le_bytes());
                let body = &raw[9..];
                let (kind, source) = if body.starts_with(ACTION) {
                    assert_eq!(raw[0], 1);
                    let seq = actions[i] * stride;
                    assert!(seq < seconds * 1000);
                    assert_eq!(
                        body,
                        action(seq),
                        "incorrect, missing, reordered or duplicate action"
                    );
                    actions[i] += 1;
                    ("action", seq)
                } else {
                    if body == super::WELCOME {
                        continue;
                    }
                    assert_eq!(raw[0], if few { 5 } else { 1 });
                    let offset = if few { NEW_CONTROLS } else { OLD_CONTROLS } + FRAME_FIELD;
                    let seq = u32::from_le_bytes(body[offset..offset + 4].try_into().unwrap());
                    assert!(seq < next && seq.is_multiple_of(period));
                    assert_eq!(body, motion.bytes(seq, few).unwrap(), "changed input bits");
                    if few && received[i] > 0 {
                        assert!(seq > previous[i], "stale input");
                    }
                    previous[i] = seq;
                    received[i] += 1;
                    ("motion", seq)
                };
                writeln!(
                    results,
                    "{i}\t{kind}\t{source}\t{}\t{t}",
                    sent[source as usize / 20]
                )
                .unwrap();
            }
        }
        if next >= seconds * 1000 && actions == [count; 2] {
            let at = *quiet.get_or_insert_with(Instant::now);
            if at.elapsed() >= Duration::from_secs(2) {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(received.iter().all(|n| *n > 0));
    results.flush().unwrap();
    println!("PASS {actions:?} ordered, {received:?} motion");
}
