// Compiled by both consumers. The lockfiles intentionally differ in the baseline.
use shared::{
    Destination, NoitaInbound as In, NoitaOutbound as Out, PeerId, RemoteMessage, WorldPos,
    des::{DesToProxy, ProxyToDes, RemoteDes},
    message_socket::MessageSocket,
};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::Duration,
};

fn capture(socket: &mut TcpStream, name: &str, result: &mut String) {
    let mut prefix = [0; 4];
    socket.read_exact(&mut prefix).unwrap();
    let mut frame = vec![0; u32::from_le_bytes(prefix) as usize];
    socket.read_exact(&mut frame).unwrap();
    let bytes = prefix
        .iter()
        .chain(&frame)
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    result.push_str(&format!("{name}\t{}\t{bytes}\n", frame.len() + 4));
    // Exercise read_exact across a fragmented prefix and body on the real reader.
    for byte in prefix.iter().chain(&frame) {
        socket.write_all(&[*byte]).unwrap();
    }
}

#[test]
fn bridge_wire_golden() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let mut output = String::new();
    let peer = PeerId(0x0807060504030201);
    let mut bridge = MessageSocket::<In, In>::connect(&addr).unwrap();
    let (mut socket, _) = listener.accept().unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    for (name, value) in [
        ("RawMessage", In::RawMessage(b"\x02seed 42".to_vec())),
        ("Ready", In::Ready { my_peer_id: peer }),
        (
            "ProxyToDes",
            In::ProxyToDes(ProxyToDes::RemoveEntities(peer)),
        ),
        (
            "RemoteMessageIn",
            In::RemoteMessage {
                source: peer,
                message: RemoteMessage::RemoteDes(RemoteDes::Reset),
            },
        ),
    ] {
        bridge.write(&value).unwrap();
        bridge.flush().unwrap();
        capture(&mut socket, name, &mut output);
        let back = bridge.read().unwrap();
        assert_eq!(
            std::mem::discriminant(&value),
            std::mem::discriminant(&back)
        );
    }
    let mut bridge = MessageSocket::<Out, Out>::connect(&addr).unwrap();
    let (mut socket, _) = listener.accept().unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    for (name, value) in [
        (
            "Raw",
            Out::Raw(b"\x06\xf0\x1b\x1c\xc3key\xc7welcome".to_vec()),
        ),
        (
            "DesToProxy",
            Out::DesToProxy(DesToProxy::RequestAuthority {
                pos: WorldPos { x: -3, y: 9 },
            }),
        ),
        (
            "RemoteMessageOut",
            Out::RemoteMessage {
                reliable: true,
                destination: Destination::Peer(peer),
                message: RemoteMessage::RemoteDes(RemoteDes::Reset),
            },
        ),
    ] {
        bridge.write(&value).unwrap();
        bridge.flush().unwrap();
        capture(&mut socket, name, &mut output);
        let back = bridge.read().unwrap();
        assert_eq!(
            std::mem::discriminant(&value),
            std::mem::discriminant(&back)
        );
    }
    if let Some(dir) = std::env::var_os("FOXY_CAPTURE_WIRE") {
        std::fs::write(
            std::path::Path::new(&dir).join(format!("bridge-{}.tsv", env!("CARGO_PKG_NAME"))),
            &output,
        )
        .unwrap();
    } else {
        assert_eq!(output, include_str!("bridge-v417.tsv"));
    }
}

#[test]
fn bridge_eof_and_invalid_length_are_terminal() {
    for frame in [
        0u32.to_le_bytes(),
        (shared::message_socket::MAX_MESSAGE_LEN + 1).to_le_bytes(),
        42u32.to_le_bytes(),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut bridge =
            MessageSocket::<In, Out>::connect(&listener.local_addr().unwrap()).unwrap();
        let (mut socket, _) = listener.accept().unwrap();
        socket.write_all(&frame).unwrap();
        drop(socket);
        assert!(bridge.read().is_err());
        assert!(bridge.read().is_err());
    }
}

#[test]
fn wait_for_a_complete_bridge_frame_without_consuming_it() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut bridge = MessageSocket::<In, Out>::connect(&listener.local_addr().unwrap()).unwrap();
    let (mut socket, _) = listener.accept().unwrap();
    let frame = [10, 0, 0, 0, 1, 0, 1, 2, 3, 4, 5, 6, 7, 8];
    socket.write_all(&frame[..7]).unwrap();
    assert!(!bridge.wait_readable(Duration::from_millis(5)));
    socket.write_all(&frame[7..]).unwrap();
    assert!(bridge.wait_readable(Duration::from_secs(2)));
    assert!(bridge.wait_readable(Duration::ZERO));
    assert!(bridge.try_read().unwrap().is_some());
    assert!(!bridge.wait_readable(Duration::ZERO));
    drop(socket);
    assert!(bridge.wait_readable(Duration::from_secs(2)));
    assert!(bridge.try_read().is_err());
    assert!(bridge.wait_readable(Duration::from_secs(2)));
    assert!(bridge.try_read().is_err());
}

#[test]
fn bridge_shutdown_releases_a_full_inbox() {
    let (done, completion) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let bridge = MessageSocket::<In, Out>::connect(&listener.local_addr().unwrap()).unwrap();
        let (mut socket, _) = listener.accept().unwrap();
        let frame = [10, 0, 0, 0, 1, 0, 1, 2, 3, 4, 5, 6, 7, 8];
        socket.write_all(&frame.repeat(2048)).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        drop(bridge);
        done.send(()).unwrap();
    });
    completion
        .recv_timeout(Duration::from_secs(3))
        .expect("reader failed to stop");
}

#[test]
fn game_bridge_only_accepts_explicit_numeric_loopback_or_the_absent_default() {
    use shared::message_socket::bridge_address;
    use std::ffi::OsStr;
    let parse = |s: &str| bridge_address(Some(OsStr::new(s)), 21251);
    assert_eq!(
        bridge_address(None, 21251).unwrap().to_string(),
        "127.0.0.1:21251"
    );
    assert_eq!(bridge_address(None, 0).unwrap().port(), 0);
    for valid in ["127.0.0.1:0", "127.0.0.2:3543", "[::1]:65535"] {
        assert_eq!(parse(valid).unwrap().to_string(), valid);
    }
    for bad in [
        "",
        "localhost:21251",
        "127.0.0.1",
        " 127.0.0.1:1",
        "127.0.0.1:65536",
        "0.0.0.0:0",
        "[::]:0",
        "10.0.0.1:1234",
        "192.0.2.1:21251",
        "[2001:db8::1]:21251",
        "[::ffff:127.0.0.1]:1234",
    ] {
        assert_eq!(
            parse(bad).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput,
            "{bad}"
        );
    }
}

#[test]
fn shared_item_claims_match_across_both_lockfiles() {
    use shared::des::{Gid, Lid};
    let lid = Lid(0x10203040);
    let gid = Gid(0x0102_0304_0506_0708);
    let peer = PeerId(0x1122_3344_5566_7788);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut bridge = MessageSocket::<Out, Out>::connect(&listener.local_addr().unwrap()).unwrap();
    let (mut socket, _) = listener.accept().unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut output = String::new();
    for (name, msg) in [
        ("ClaimItem", RemoteDes::ClaimItem(lid, gid)),
        ("ItemDenied", RemoteDes::ItemDecision(lid, gid, None)),
        ("ItemGranted", RemoteDes::ItemDecision(lid, gid, Some(peer))),
    ] {
        bridge
            .write(&Out::RemoteMessage {
                reliable: true,
                destination: Destination::Peer(peer),
                message: RemoteMessage::RemoteDes(msg),
            })
            .unwrap();
        bridge.flush().unwrap();
        capture(&mut socket, name, &mut output);
        let Out::RemoteMessage {
            reliable: true,
            destination: Destination::Peer(target),
            message: RemoteMessage::RemoteDes(reply),
        } = bridge.read().unwrap()
        else {
            panic!("Wrong envelope")
        };
        assert_eq!(target, peer);
        match reply {
            RemoteDes::ClaimItem(l, g) => assert_eq!((name, l, g), ("ClaimItem", lid, gid)),
            RemoteDes::ItemDecision(l, g, winner) => {
                assert_eq!((l, g), (lid, gid));
                assert_eq!(winner, (name == "ItemGranted").then_some(peer));
            }
            _ => panic!("Wrong DES variant"),
        }
    }
    if let Some(dir) = std::env::var_os("FOXY_CAPTURE_WIRE") {
        std::fs::write(
            std::path::Path::new(&dir).join(format!("claims-{}.tsv", env!("CARGO_PKG_NAME"))),
            &output,
        )
        .unwrap();
    } else {
        assert_eq!(output, include_str!("claims-few5.tsv"));
    }
}
