//! A typed, headless TCP test client. No game or Steam APIs are invoked.
//! Use tools/proxy-qa.py to start the actual CLI proxies on loopback.
use shared::{
    Destination, NoitaInbound as In, NoitaOutbound as Out, PeerId, RemoteMessage, des::RemoteDes,
    message_socket::MessageSocket,
};
use std::{
    net::SocketAddr,
    thread::sleep,
    time::{Duration, Instant},
};

#[path = "bridge_qa/biome.rs"]
mod biome;
#[path = "bridge_qa/link.rs"]
mod link;
#[path = "bridge_qa/pressure.rs"]
mod pressure;
#[path = "../src/net/simulation/motion_vectors.rs"]
mod vectors;

struct Client {
    socket: MessageSocket<In, Out>,
    id: PeerId,
    seed: String,
    world: u16,
    members: std::collections::BTreeSet<u64>,
}
impl Client {
    fn open(port: u16) -> Self {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let mut client = Self {
            socket: MessageSocket::connect(&addr).expect("proxy listener"),
            id: PeerId(0),
            seed: String::new(),
            world: 0,
            members: Default::default(),
        };
        loop {
            match client.next("Ready") {
                In::Ready { my_peer_id } => {
                    client.id = my_peer_id;
                    break;
                }
                In::RawMessage(raw) if raw.first() == Some(&2) => {
                    let line = String::from_utf8_lossy(&raw[1..]);
                    if let Some(value) = line.strip_prefix("seed ") {
                        client.seed = value.into();
                    }
                    if let Some(value) = line.strip_prefix("proxy_opt_num world_num ") {
                        client.world = value.parse().unwrap();
                    }
                }
                _ => {}
            }
        }
        assert!(!client.seed.is_empty());
        println!(
            "TCP {port} Ready for peer {} in world {} seed {}",
            client.id.0, client.world, client.seed
        );
        client
    }

    fn next(&mut self, label: &str) -> In {
        let deadline = Instant::now() + Duration::from_secs(18);
        while Instant::now() < deadline {
            if let Some(frame) = self.socket.try_read().expect("bridge is open") {
                if let In::RawMessage(raw) = &frame
                    && let Some(hex) = raw.strip_prefix(b"\x02join ")
                {
                    let id = u64::from_str_radix(std::str::from_utf8(hex).unwrap(), 16).unwrap();
                    self.members.insert(id);
                }
                return frame;
            }
            sleep(Duration::from_millis(5));
        }
        panic!("Timed out waiting for {label} on peer {}", self.id.0);
    }
    fn send(&mut self, value: Out) {
        self.socket.write(&value).unwrap();
        self.socket.flush().unwrap();
    }
    fn expect_mod(&mut self, sender: PeerId, expected: &[u8]) {
        self.expect_route(1, sender, expected);
    }
    fn expect_route(&mut self, route: u8, sender: PeerId, expected: &[u8]) {
        let until = Instant::now() + Duration::from_secs(18);
        loop {
            assert!(
                Instant::now() < until,
                "missing {} byte action from {} on {}",
                expected.len(),
                sender.0,
                self.id.0
            );
            if let In::RawMessage(raw) = self.next("mod message") {
                if raw.starts_with(b"\x02end_run ") {
                    panic!("unexpected epoch transition");
                }
                if !matches!(raw.first(), Some(1 | 4 | 5)) {
                    continue;
                }
                assert_eq!(raw[0], route, "unexpected bridge message type");
                assert_eq!(&raw[1..9], &sender.0.to_le_bytes());
                assert_eq!(raw.len(), expected.len() + 9);
                assert!(&raw[9..] == expected, "mod bytes differ");
                break;
            }
        }
    }
}
const WELCOME: &[u8] = b"\xf0\x1b\x1c\xc3key\xc7welcome";

fn round(ports: &[u16]) -> Vec<Client> {
    let mut clients: Vec<_> = ports.iter().map(|port| Client::open(*port)).collect();
    assert!(clients.len() >= 2);
    assert_eq!(clients[0].id.0, 0);
    for (i, client) in clients.iter().enumerate() {
        assert_eq!(client.world, clients[0].world);
        assert_eq!(client.seed, clients[0].seed);
        assert!(clients[..i].iter().all(|other| other.id != client.id));
    }
    // Immediately emit on the newest guest. Its first roster already
    // includes the existing members even if the mesh is still connecting.
    let newest = clients
        .iter()
        .enumerate()
        .max_by_key(|(_, c)| c.id.0)
        .unwrap()
        .0;
    broadcast(&mut clients, newest, b"first reliable action");
    if let Ok(mode) = std::env::var("FOXY_QA_LINK") {
        assert_eq!(clients.len(), 2);
        // 4.17 only announced a join to an already attached TCP client.
        // Confirm both directions on the wire before arming the UDP relay.
        broadcast(&mut clients, 0, b"reverse reliable action");
        if mode == "v417" {
            return clients;
        }
    }
    let ids: std::collections::BTreeSet<_> = clients.iter().map(|c| c.id.0).collect();
    for client in &mut clients {
        let until = Instant::now() + Duration::from_secs(18);
        while client.members.len() + 1 < ids.len() {
            assert!(
                Instant::now() < until,
                "missing admitted peers on {}",
                client.id.0
            );
            client.next("mesh admission");
        }
        let mut expected = ids.clone();
        expected.remove(&client.id.0);
        assert_eq!(client.members, expected);
    }
    clients
}

fn broadcast(clients: &mut [Client], sender: usize, data: &[u8]) {
    let id = clients[sender].id;
    clients[sender].send(Out::Raw([&[6][..], data].concat()));
    for (index, c) in clients.iter_mut().enumerate() {
        if sender != index {
            c.expect_mod(id, data);
        }
    }
}

fn main() {
    let ports: Vec<u16> = std::env::args()
        .skip(1)
        .map(|p| p.parse().unwrap())
        .collect();
    if let Ok(mode) = std::env::var("FOXY_QA_BIOME") {
        return biome::check(&ports, mode == "cold");
    }
    let mut clients = round(&ports);
    if let Ok(mode) = std::env::var("FOXY_QA_LINK") {
        return link::run(&mut clients, &mode);
    }
    if std::env::var_os("FOXY_QA_PRESSURE").is_some() {
        return pressure::run(&mut clients);
    }
    for client in &mut clients {
        let names = b"3:air5:water";
        client.send(Out::Raw([&[3, 2][..], names].concat()));
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            assert!(Instant::now() < deadline, "Missing local material digest");
            if let In::RawMessage(bytes) = client.next("material digest")
                && bytes.starts_with(&[3, 2])
            {
                let digest = ring::digest::digest(&ring::digest::SHA256, names);
                assert_eq!(&bytes[2..], digest.as_ref());
                break;
            }
        }
    }
    println!(
        "Verified material digest through {} local game bridges",
        clients.len()
    );
    for i in 0..clients.len() {
        broadcast(&mut clients, i, WELCOME);
    }
    let player = include_str!("../src/net/player-frame-few5.hex").trim();
    let raw: Vec<u8> = (0..player.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&player[i..i + 2], 16).unwrap())
        .collect();
    for sender in [0, clients.len() - 1] {
        let id = clients[sender].id;
        clients[sender].send(Out::Raw(raw.clone()));
        for (index, peer) in clients.iter_mut().enumerate() {
            if index != sender {
                peer.expect_route(5, id, &raw[1..]);
            }
        }
    }
    println!("PASS 104 byte player motion both directions and relay");
    for (variable, label, minimum) in [
        ("FOXY_TX_FILE", "gold", 10),
        ("FOXY_REVIVE_FILE", "finite revival", 5),
    ] {
        let Some(path) = std::env::var_os(variable) else {
            continue;
        };
        let mut count = 0;
        for entry in std::fs::read_to_string(path).unwrap().lines() {
            let (origin, hex) = entry.split_once('\t').unwrap();
            let bytes = hex
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect::<Vec<_>>();
            if matches!(origin, "A" | "G") {
                let (from, to) = if origin == "A" { (1, 0) } else { (0, 1) };
                let target = clients[to].id;
                let sender = clients[from].id;
                let mut direct = vec![14];
                direct.extend_from_slice(format!("{:016x}", target.0).as_bytes());
                direct.extend_from_slice(&bytes);
                clients[from].send(Out::Raw(direct));
                clients[to].expect_mod(sender, &bytes);
            } else {
                assert_eq!(origin, "H");
                broadcast(&mut clients, 0, &bytes);
            }
            count += 1;
        }
        // Every other guest must see this subsequent broadcast as its next
        // ModRaw message. A leaked directed request causes a test failure.
        broadcast(
            &mut clients,
            1,
            format!("after {label} transaction").as_bytes(),
        );
        assert!(count >= minimum);
        println!("PASS {count} real Lua {label} payloads across proxies");
    }
    if let Some(path) = std::env::var_os("FOXY_ASSET_FILE") {
        let asset = std::fs::read(path).unwrap();
        assert_eq!(asset[0], 46);
        assert!(asset.len() > 1536);
        let source = clients[1].id;
        clients[1].send(Out::Raw(asset.clone()));
        clients[0].expect_route(4, source, &asset[17..]);
        broadcast(&mut clients, 1, b"after addressed texture");
        println!(
            "PASS {} bytes of addressed Lua skin data with original PNG",
            asset.len() - 17
        );
    }
    // Exercise the same safe, guest-only local rebind entry as a proxy
    // whose transcript is unusable, with no synthetic network corruption.
    let old = (clients[1].id, clients[1].seed.clone(), clients[1].world);
    clients[1].send(Out::Raw(b"\x01foxy_resync restart".to_vec()));
    let until = Instant::now() + Duration::from_secs(18);
    loop {
        assert!(Instant::now() < until, "old game connection did not close");
        if clients[1].socket.try_read().is_err() {
            break;
        }
        sleep(Duration::from_millis(5));
    }
    let last = clients.len() - 1;
    if last > 1 {
        let dest = clients[last].id;
        let src = clients[0].id;
        let mut direct = vec![14];
        direct.extend_from_slice(format!("{:016x}", dest.0).as_bytes());
        direct.extend_from_slice(b"other guests stay connected");
        clients[0].send(Out::Raw(direct));
        clients[last].expect_mod(src, b"other guests stay connected");
    }
    clients[1] = Client::open(ports[1]);
    assert_eq!(
        (clients[1].id, clients[1].seed.clone(), clients[1].world),
        old
    );
    broadcast(&mut clients, 1, b"first action after rebind");
    broadcast(&mut clients, 0, b"same run, new instance");
    println!(
        "PASS old bridge closed, other peers active, same ID and seed after selective guest rebind"
    );
    let mut state = 123u32;
    let large: Vec<u8> = (0..650_000)
        .map(|_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 24) as u8
        })
        .collect();
    broadcast(&mut clients, 0, &large);
    let last = clients.len() - 1;
    let target = clients[last].id;
    let source = clients[1].id;
    clients[1].send(Out::RemoteMessage {
        reliable: true,
        destination: Destination::Peer(target),
        message: RemoteMessage::RemoteDes(RemoteDes::Reset),
    });
    loop {
        if let In::RemoteMessage {
            source: from,
            message: RemoteMessage::RemoteDes(RemoteDes::Reset),
        } = clients[last].next("direct DES reset")
        {
            assert_eq!(from, source);
            break;
        }
    }
    clients[1].send(Out::Raw(b"\x01game_over 1".to_vec()));
    broadcast(&mut clients, 1, b"guest cannot advance the run");
    let previous = clients[0].world;
    let ids: Vec<_> = clients.iter().map(|c| c.id).collect();
    // Submit old-world data and a new run in the same game write.
    for i in 0u16..96 {
        let data = [&[6][..], b"old world", &i.to_le_bytes()].concat();
        clients[0].socket.write(&Out::Raw(data)).unwrap();
    }
    clients[0].send(Out::Raw(b"\x01game_over 1".to_vec()));
    for guest in clients.iter_mut().skip(1) {
        loop {
            if let In::RawMessage(raw) = guest.next("epoch boundary") {
                if raw.starts_with(b"\x02end_run ") {
                    break;
                }
            }
        }
    }
    drop(clients);
    let mut clients = round(&ports);
    assert_eq!(clients[0].world, previous.wrapping_add(1));
    assert_eq!(ids, clients.iter().map(|c| c.id).collect::<Vec<_>>());
    broadcast(&mut clients, 0, b"new world only");
    broadcast(&mut clients, last, WELCOME);
    println!(
        "PASS CLI proxies, TCP Ready, host seed, relay, ordered 650000 byte payload, DES, epoch and local reattach"
    );
}
