use super::*;

fn fixture() -> Snapshot {
    let host = OmniPeerId(7123456789);
    let peers = [OmniPeerId(12345678), host]
        .into_iter()
        .map(|id| {
            let mut row = PeerHealth {
                id,
                ready: true,
                since_frame: Some(Duration::from_millis(710)),
                stats: Default::default(),
            };
            row.stats.bytes = 400;
            row.stats.unsent_bytes = 100;
            row.stats.retransmits = 1;
            row
        })
        .collect();
    let path = tangled::DirectPath {
        rtt: Duration::from_micros(23500),
        window_bytes: 4096,
        lost_packets: 11,
        sent_packets: 420,
        sent_bytes: 0,
        received_bytes: 0,
        sent_datagrams: 0,
        received_datagrams: 0,
        datagram_space: 0,
        counters: Default::default(),
    };
    Snapshot {
        when: Instant::now(),
        is_host: false,
        host,
        peers,
        direct: HashMap::from([(host, path)]),
        steam: None,
    }
}

#[test]
fn guest_only_logs_host_hop_and_keeps_rtt_distinct_from_silence() {
    let mut snapshot = fixture();
    let mut log = LinkLog::default();
    let mut lines = vec![];
    log.visit(&snapshot, |s| lines.push(s));
    assert_eq!(
        lines,
        [
            "link role=guest transport=quic target=host rtt_us=23500 quality_local=- quality_remote=- lost=11 sent=420 bytes=400 unsent=100 age_ms=0 silence_ms=710 retries=1 state=ok"
        ]
    );
    assert_eq!(log.next, Some(snapshot.when + Duration::from_secs(5)));
    assert!(snapshot.metrics(&snapshot.peers[0]).rtt.is_none());
    snapshot.peers[1].stats.recovering = true;
    log.visit(&snapshot, |s| {
        assert!(s.contains("rtt_us=-"));
        assert!(s.contains("lost=- sent=-"));
        assert!(s.ends_with("state=recovering"));
    });
    snapshot.peers.pop();
    log.visit(&snapshot, |_| panic!("never substitute a different guest"));
}

#[test]
fn host_ordinals_do_not_shift_or_reveal_ids_when_players_leave() {
    let mut snapshot = fixture();
    snapshot.is_host = true;
    snapshot.host = OmniPeerId(0);
    assert!(snapshot.connection().is_none());
    let mut log = LinkLog::default();
    let mut lines = vec![];
    log.visit(&snapshot, |s| lines.push(s));
    snapshot.peers.remove(0);
    log.visit(&snapshot, |s| lines.push(s));
    assert_eq!(lines.len(), 3);
    assert!(lines[0].contains("role=host transport=quic target=guest1 rtt_us=-"));
    assert!(lines[1].contains("target=guest2 rtt_us=23500"));
    assert_eq!(lines[1], lines[2]);
    assert!(
        lines
            .iter()
            .all(|l| !l.contains("7123456789") && !l.contains("12345678"))
    );
    assert_eq!(log.slots.len(), 1);
}

#[test]
fn unavailable_steam_ping_and_quality_are_not_zeros_or_packet_counts() {
    for invalid in [f32::NAN, f32::INFINITY, -1.0, 1.01] {
        let m = Metrics::steam(-1, invalid, invalid);
        assert!(m.rtt.is_none() && m.quality_local.is_none() && m.quality_remote.is_none());
    }
    let m = Metrics::steam(73, 0.875, 0.);
    assert_eq!(m.rtt, Some(Duration::from_millis(73)));
    assert_eq!(m.quality_local, Some(0.875));
    assert_eq!(m.quality_remote, Some(0.));
    assert!(m.packets.is_none());
    let mut snapshot = fixture();
    snapshot.steam = Some(ConnectionStatusReport {
        per_peer_statuses: vec![],
    });
    assert!(
        snapshot
            .metrics(snapshot.connection().unwrap())
            .rtt
            .is_none()
    );
}

#[test]
fn a_busy_or_stale_monitor_never_blocks_or_exposes_an_old_measurement() {
    let monitor = Monitor::default();
    let sample = fixture();
    let now = sample.when;
    {
        let mut locked = monitor.latest.lock().unwrap();
        *locked = Some(Arc::new(sample));
        assert!(monitor.request(now).is_none());
        assert!(monitor.requested.load(Ordering::Relaxed));
    }
    assert!(monitor.request(now).is_some());
    assert!(
        monitor
            .request(now + MAX_UI_AGE + Duration::from_millis(1))
            .is_none()
    );
}

#[test]
fn game_panel_never_invents_a_host_ping_or_discloses_peer_ids() {
    let mut snapshot = fixture();
    assert_eq!(snapshot.hud_report(29).as_deref(), Some("29:quic:24"));
    snapshot.is_host = true;
    assert_eq!(snapshot.hud_report(29), None);
    snapshot.is_host = false;
    snapshot.peers[1].since_frame = Some(MAX_UI_AGE + Duration::from_millis(1));
    assert_eq!(snapshot.hud_report(29), None);
    snapshot.peers[1].since_frame = Some(Duration::ZERO);
    snapshot.peers[1].stats.recovering = true;
    assert_eq!(snapshot.hud_report(29), None);
    snapshot.peers[1].stats.recovering = false;
    snapshot.peers[1].ready = false;
    assert_eq!(snapshot.hud_report(29), None);
    snapshot.peers[1].ready = true;
    snapshot.direct.clear();
    assert_eq!(snapshot.hud_report(29), None);
}

#[test]
fn hud_requests_are_local_bounded_and_only_the_latest_can_trigger_a_poll() {
    let mut log = LinkLog::default();
    for token in ["", "0", "1 2", "+2", "99999999999", "2147483647", "bad"] {
        log.request_hud(token.split_ascii_whitespace());
        assert_eq!(log.hud_query, None);
    }
    for i in 1..=2048 {
        log.request_hud(i.to_string().split_ascii_whitespace());
    }
    assert_eq!(log.hud_query.take(), Some(2048));
    log.request_hud("2".split_ascii_whitespace());
    log.detach_game();
    assert_eq!(log.hud_query, None);
}
