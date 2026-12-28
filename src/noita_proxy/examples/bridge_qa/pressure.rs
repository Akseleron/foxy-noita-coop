//! Exercise proxy service under a continuously replenished *local* TCP queue.
//! Material digests intentionally add CPU work without saturating WAN traffic.
use super::{Client, In, Out};
use ring::digest::{SHA256, digest};
use std::time::{Duration, Instant};

const COUNT: usize = 8192;
const BYTES: usize = 16384;
const ACTIONS: usize = 64;
const ACTION: &[u8] = b"fair/";

fn drain(
    host: &mut Client,
    expected: &[ring::digest::Digest],
    received: &mut usize,
    actions: &mut Vec<u64>,
    guest: u64,
    start: Instant,
) {
    while let Some(frame) = host.socket.try_read().expect("connected") {
        let In::RawMessage(raw) = frame else { continue };
        if let Some(data) = raw.strip_prefix(&[3, 2]) {
            assert_eq!(data, expected[*received].as_ref(), "digest order");
            *received += 1;
        } else if raw.first() == Some(&1) {
            assert_eq!(&raw[1..9], guest.to_le_bytes());
            let data = raw[9..].strip_prefix(ACTION).expect("unexpected action");
            let index = u32::from_le_bytes(data[..4].try_into().unwrap());
            assert_eq!(index as usize, actions.len(), "action order");
            let sent = u64::from_le_bytes(data[4..].try_into().unwrap());
            actions.push(start.elapsed().as_micros() as u64 - sent);
        }
    }
}

pub(super) fn run(clients: &mut [Client]) {
    let (hosts, guests) = clients.split_at_mut(1);
    let host = &mut hosts[0];
    let guest = &mut guests[0];
    let id = guest.id.0;
    let mut payload = vec![b'M'; BYTES + 2];
    payload[..2].copy_from_slice(&[3, 2]);
    let expected: Vec<_> = (0..COUNT as u32)
        .map(|i| {
            payload[2..6].copy_from_slice(&i.to_le_bytes());
            digest(&SHA256, &payload[2..])
        })
        .collect();
    let mut frame = Out::Raw(payload);
    let mut received = 0;
    let mut actions = Vec::new();
    let start = Instant::now();
    std::thread::scope(|s| {
        s.spawn(move || {
            for i in 0..ACTIONS as u32 {
                let mut raw = vec![14];
                raw.extend_from_slice(b"0000000000000000");
                raw.extend_from_slice(ACTION);
                raw.extend_from_slice(&i.to_le_bytes());
                raw.extend_from_slice(&(start.elapsed().as_micros() as u64).to_le_bytes());
                guest.send(Out::Raw(raw));
                std::thread::sleep(Duration::from_millis(4));
            }
        });
        for i in 0..COUNT as u32 {
            let Out::Raw(raw) = &mut frame else {
                unreachable!()
            };
            raw[2..6].copy_from_slice(&i.to_le_bytes());
            host.socket.write(&frame).unwrap();
            if i % 4 == 3 {
                drain(host, &expected, &mut received, &mut actions, id, start);
            }
        }
        host.socket.flush().unwrap();
        let submitted_ms = start.elapsed().as_millis();
        let mut complete = None;
        loop {
            drain(host, &expected, &mut received, &mut actions, id, start);
            if received == COUNT && actions.len() == ACTIONS {
                let settled = complete.get_or_insert_with(Instant::now);
                if settled.elapsed() >= Duration::from_millis(125) {
                    break;
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "local={received}, actions={}",
                actions.len()
            );
            std::thread::sleep(Duration::from_micros(500));
        }
        let drained_ms = complete.unwrap().duration_since(start).as_millis();
        actions.sort_unstable();
        let pct = |p: usize| actions[(p * ACTIONS).div_ceil(100) - 1];
        println!(
            "BRIDGE local={} local_bytes={} actions={} submit_ms={} drain_ms={} p50_us={} p95_us={} p99_us={} max_us={}",
            received,
            received * BYTES,
            actions.len(),
            submitted_ms,
            drained_ms,
            pct(50),
            pct(95),
            pct(99),
            pct(100)
        );
    });
}
