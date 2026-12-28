//! Exercise the real proxy lifecycle; no engine or Steam in this test.
use super::{Client, Duration, In, Instant, Out, broadcast, sleep};

fn reject_wrong_map(port: u16) {
    let mut bad = Client::open(port);
    // A cold game from the previous map. Both the provisional seed change
    // and the transaction right behind the report must stay in this socket.
    for raw in [
        b"\x01biome_loaded 0".as_slice(),
        b"\x01world_seed_loaded 3",
        b"\x06wrong map",
    ] {
        bad.socket.write(&Out::Raw(raw.to_vec())).unwrap();
    }
    bad.socket.flush().unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        if bad.socket.try_read().is_err() {
            return;
        }
        sleep(Duration::from_millis(10));
    }
    panic!("Mismatched game stayed connected");
}

fn attach(port: u16, map: u16) -> Client {
    let mut c = Client::open(port);
    assert_eq!(c.seed, "417005");
    c.send(Out::Raw(format!("\x01biome_loaded {map}").into_bytes()));
    c
}

pub(super) fn check(ports: &[u16], cold: bool) {
    let (&last, rest) = ports.split_last().unwrap();
    if cold {
        // Test a late guest even before a local game confirms the host map.
        reject_wrong_map(last);
        reject_wrong_map(rest[0]);
    }
    let mut clients: Vec<_> = ports
        .iter()
        .map(|&port| attach(port, u16::from(cold)))
        .collect();
    if !cold {
        broadcast(&mut clients, 0, b"before crossing");
        for c in &mut clients {
            c.send(Out::Raw(b"\x01reset_world 1".to_vec()));
            loop {
                if let In::RawMessage(raw) = c.next("committed biome")
                    && raw.as_slice() == b"\x02biome_ready 1"
                {
                    break;
                }
            }
        }
        broadcast(&mut clients, 0, b"after crossing");
        let retired = clients.pop().unwrap();
        let id = retired.id;
        drop(retired);
        reject_wrong_map(last);
        let back = attach(last, 1);
        assert_eq!(id, back.id);
        clients.push(back);
    }
    for i in 0..clients.len() {
        broadcast(&mut clients, i, format!("right map {i}").as_bytes());
    }
    println!(
        "PASS NG+1 cold={cold}, mismatched bridge rejected, ordered action from each of {} clients",
        clients.len()
    );
}
