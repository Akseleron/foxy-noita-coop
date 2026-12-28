use super::*;
use Action::*;
use Step::*;
fn members() -> [SteamId; 4] {
    [10, 20, 30, 40].map(SteamId::from_raw)
}
fn lobby() -> LobbyId {
    LobbyId::from_raw(58)
}
fn update(user_changed: SteamId, change: ChatMemberStateChange) -> MemberUpdate {
    MemberUpdate {
        lobby: lobby(),
        user_changed,
        change,
    }
}
fn guest(now: Instant) -> InnerState {
    let mut s = InnerState {
        lobby_id: Some(lobby()),
        host_id: members()[0],
        members: Members::default(),
        reconnect: None,
        join_serial: 0,
        paths: PathWatch::default(),
        state: ExtraPeerState::CreatingMesh,
    };
    s.members.begin(now);
    s
}
fn ready(now: Instant) -> InnerState {
    let mut s = guest(now);
    let [host, me, peer, _] = members();
    assert_eq!(
        s.snapshot(now, me, host, None, &[me, host, peer]).unwrap(),
        [Connect(host), Connect(peer)]
    );
    assert!(s.mesh_ready(me));
    s
}
fn version() -> Option<Version> {
    Some(Version::network())
}

#[test]
fn empty_or_partial_lobby_cache_cannot_complete_mesh() {
    let now = Instant::now();
    let mut s = guest(now);
    let [host, me, peer, _] = members();
    for cached in [&[][..], &[me, peer], &[host, peer]] {
        assert!(s.snapshot(now, me, host, None, cached).unwrap().is_empty());
        assert!(!s.mesh_ready(me));
    }
    assert!(s.members.refresh_due(now));
    assert!(!s.members.refresh_due(now + Duration::from_millis(249)));
    assert!(s.members.refresh_due(now + Duration::from_millis(250)));
    assert_eq!(
        s.snapshot(now, me, host, None, &[me, peer, peer, host])
            .unwrap(),
        [Connect(host), Connect(peer)]
    );
    assert!(s.mesh_ready(me));
    assert!(!s.members.refresh_due(now + Duration::from_secs(30)));
    let mut stalled = guest(now);
    assert!(stalled.expired(now + SEND_BACKLOG_TIMEOUT));
    assert!(
        stalled
            .snapshot(now + SEND_BACKLOG_TIMEOUT, me, host, None, &members())
            .is_err()
    );
}

#[test]
fn disconnect_and_enter_in_one_callback_batch_do_not_erase_the_reason() {
    let now = Instant::now();
    let mut s = ready(now);
    let [host, me, peer, other] = members();
    assert_eq!(
        s.change(update(peer, Disconnected), me, false, now),
        Peer(Suspend(peer))
    );
    assert_eq!(s.change(update(peer, Entered), me, false, now), Ignore);
    assert_eq!(s.members.active().collect::<Vec<_>>(), [host]);
    // Do not lose the old stream or accept another member just because
    // they appeared in this partial cache.
    assert!(
        s.snapshot(now, me, host, None, &[me, host, other])
            .unwrap()
            .is_empty()
    );
    assert!(s.members.refresh_due(now));
    assert!(s.members.expire(now + Duration::from_secs(120)).is_empty());
    assert_eq!(
        s.snapshot(now + Duration::from_secs(121), me, host, None, &members())
            .unwrap(),
        [Connect(peer)]
    );
    assert!(s.members.expire(now + SEND_BACKLOG_TIMEOUT).is_empty());
    assert!(!s.members.refresh_due(now + SEND_BACKLOG_TIMEOUT));
}

#[test]
fn stale_cache_cannot_resurrect_a_removed_member_or_drop_an_unchanged_member() {
    let now = Instant::now();
    let [host, me, peer, other] = members();
    for reason in [Kicked, Banned, Left] {
        for suspended in [false, true] {
            let mut s = ready(now);
            if suspended {
                assert_eq!(
                    s.change(update(peer, Disconnected), me, false, now),
                    Peer(Suspend(peer))
                );
                s.change(update(peer, Entered), me, false, now);
            }
            assert_eq!(
                s.change(update(peer, reason.clone()), me, false, now),
                Peer(Remove(peer))
            );
            assert_eq!(
                s.change(update(peer, reason.clone()), me, false, now),
                Ignore
            );
            assert_eq!(s.change(update(other, Entered), me, false, now), Ignore);
            assert_eq!(
                s.snapshot(now, me, host, None, &members()).unwrap(),
                [Connect(other)]
            );
            assert_eq!(s.members.active().collect::<Vec<_>>(), [host, other]);
            assert!(
                s.snapshot(now, me, host, None, &[me, host])
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(s.members.active().collect::<Vec<_>>(), [host, other]);
            assert!(s.members.expire(now + SEND_BACKLOG_TIMEOUT).is_empty());
        }
    }
}

#[test]
fn no_grace_extension_on_duplicate_or_unconfirmed_rejoin() {
    let now = Instant::now();
    let [host, me, peer, _] = members();
    let mut s = ready(now);
    assert_eq!(
        s.change(update(peer, Disconnected), me, false, now),
        Peer(Suspend(peer))
    );
    for dt in [1, 30, 119, 179, 605, 899] {
        let t = now + Duration::from_secs(dt);
        assert_eq!(s.change(update(peer, Disconnected), me, false, t), Ignore);
        s.change(update(peer, Entered), me, false, t);
        assert!(
            s.snapshot(t, me, host, None, &[host, me])
                .unwrap()
                .is_empty()
        );
        assert!(s.members.expire(t).is_empty());
    }
    assert_eq!(s.members.expire(now + MEMBER_GRACE), [Remove(peer)]);
    assert!(s.members.expire(now + MEMBER_GRACE).is_empty());
    assert!(
        s.snapshot(now + MEMBER_GRACE, me, host, None, &members())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn join_serial_survives_two_losses_and_delayed_cached_membership() {
    let now = Instant::now();
    let [host, me, peer, other] = members();
    let mut s = ready(now);
    for expected in [1, 2] {
        let t = now + Duration::from_secs(expected * 10);
        assert_eq!(
            s.change(update(me, Disconnected), me, false, t),
            Pause(vec![host, peer])
        );
        assert_eq!(s.change(update(me, Entered), me, false, t), Ignore);
        assert!(!s.mesh_ready(me));
        assert_eq!(s.next_attempt(t, false), None);
        assert_eq!(s.next_attempt(t, true), Some((lobby(), expected)));
        s.rejoined(expected - 1, Ok(lobby()), t);
        assert!(!s.members.waiting());
        assert_eq!(s.change(update(other, Kicked), me, false, t), Ignore);
        s.rejoined(expected, Ok(lobby()), t);
        assert!(s.members.refresh_due(t));
        assert!(
            s.snapshot(t, me, host, version(), &[host, other])
                .unwrap()
                .is_empty()
        );
        assert!(!s.mesh_ready(me));
        assert!(s.next_attempt(t + Duration::from_secs(7), true).is_none());
        assert_eq!(
            s.snapshot(t + Duration::from_secs(7), me, host, version(), &members())
                .unwrap(),
            [Connect(host), Connect(peer)]
        );
        assert!(s.mesh_ready(me));
    }
}

#[test]
fn original_owner_lobby_and_version_required_even_on_second_join() {
    let now = Instant::now();
    let [host, me, peer, _] = members();
    for (owner, v) in [
        (peer, version()),
        (me, version()),
        (host, None),
        (host, Version::parse_from_display("v4.1.7")),
    ] {
        let mut s = ready(now);
        s.change(update(me, Disconnected), me, false, now);
        s.next_attempt(now, true);
        s.rejoined(1, Ok(lobby()), now);
        assert!(s.snapshot(now, me, owner, v, &members()).is_err());
        assert!(!s.mesh_ready(me));
    }
    let mut s = ready(now);
    s.change(update(me, Disconnected), me, false, now);
    s.next_attempt(now, true);
    assert_eq!(s.rejoined(1, Ok(LobbyId::from_raw(99)), now), Lost);
}

#[test]
fn departures_during_boot_or_own_rejoin_are_not_snapshot_dependent() {
    let now = Instant::now();
    let [host, me, peer, other] = members();
    let mut s = guest(now);
    s.change(update(peer, Disconnected), me, false, now);
    s.change(update(other, Banned), me, false, now);
    assert_eq!(
        s.snapshot(now, me, host, None, &members()).unwrap(),
        [Connect(host)]
    );
    let mut s = ready(now);
    s.change(update(me, Disconnected), me, false, now);
    assert_eq!(
        s.change(update(peer, Kicked), me, false, now),
        Peer(Remove(peer))
    );
    s.next_attempt(now, true);
    s.rejoined(1, Ok(lobby()), now);
    assert_eq!(
        s.snapshot(now, me, host, version(), &members()).unwrap(),
        [Connect(host), Connect(other)]
    );
}

#[test]
fn changed_lobby_and_local_kick_never_request_reconnect() {
    let now = Instant::now();
    let [host, me, _, _] = members();
    let mut s = ready(now);
    let mut unrelated = update(me, Disconnected);
    unrelated.lobby = LobbyId::from_raw(7);
    assert_eq!(s.change(unrelated, me, false, now), Ignore);
    for reason in [Left, Kicked, Banned] {
        assert_eq!(s.change(update(me, reason), me, false, now), Lost);
        assert!(s.next_attempt(now, true).is_none());
    }
    assert_eq!(
        s.change(update(host, Left), me, false, now),
        Peer(Remove(host))
    );
    let mut h = guest(now);
    assert_eq!(h.change(update(host, Disconnected), host, true, now), Lost);
    assert!(h.next_attempt(now, true).is_none());
}
