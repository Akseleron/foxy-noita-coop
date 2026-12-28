//! Adapter between the transport, the versioned session and the game bridge.
//! Never call gameplay handlers while holding the session mutex: they can send replies.
use super::*;
use omni::OmniNetworkEvent as Transport;
use protocol::Fault;
use session::Event;

fn note_failure(
    slot: &mut Option<(OmniPeerId, ProtocolNotice)>,
    host: OmniPeerId,
    id: OmniPeerId,
    reason: Fault,
) {
    // A second fault on a guest stream cannot hide a host recovery action.
    if id != host && slot.is_some_and(|(previous, _)| previous == host) {
        return;
    }
    let notice = match reason {
        Fault::Version | Fault::Features => ProtocolNotice::Incompatible,
        _ if id == host => ProtocolNotice::HostPaused,
        _ => ProtocolNotice::PeerPaused,
    };
    *slot = Some((id, notice));
}

fn may_rebind(is_host: bool, attached: bool, switching_run: bool, seed_reload: bool) -> bool {
    !is_host && !(attached && switching_run) && !seed_reload
}

impl NetManager {
    pub(super) fn clear_protocol_notice(&self, id: OmniPeerId) {
        let mut notice = self.protocol_notice.lock().unwrap();
        if notice.is_some_and(|(failed, _)| failed == id) {
            *notice = None;
        }
    }

    pub(super) fn admit_game(&self, state: &mut NetInnerState) {
        if state.ms.is_none() {
            // Publish readiness before the GUI can auto-launch on a fresh
            // world offer. The half-second pressure poll follows later.
            let now = Instant::now();
            let ready = self.session.lock().unwrap().can_attach_at(now);
            self.recovering.store(!ready, Ordering::Relaxed);
            state.next_pressure_report = now;
        }
        self.accept_local.store(true, Ordering::SeqCst);
    }

    pub(crate) fn set_motion_rate(&self, rate: MotionRate) {
        self.motion_interval_ms
            .store(rate.interval_ms(), Ordering::Relaxed);
        info!("Local ordinary position rate changed to {rate:?}");
    }

    pub(super) fn enqueue(&self, dest: Option<OmniPeerId>, msg: &NetMsg, reliability: Reliability) {
        let now = Instant::now();
        let wire = protocol::encode(msg);
        let reliable = reliability == Reliability::Reliable
            || !msg.allow_best_effort()
            || (wire.len() > protocol::FRAGMENT
                && !matches!(msg, NetMsg::AudioData(..) | NetMsg::PlayerFrame { .. }));
        self.session
            .lock()
            .unwrap()
            .queue(dest, wire, msg.traffic_kind(), reliable, now);
    }

    pub(crate) fn visible_players(&self) -> Vec<OmniPeerId> {
        // Hosts can also remove unconfirmed joins. A guest only sees the
        // sessions that completed admission, including temporarily paused ones.
        let mut ids = self.session.lock().unwrap().participants(true);
        ids.push(self.peer.my_id());
        ids
    }

    pub(super) fn apply_moderation(&self, state: &mut NetInnerState) {
        if !self.is_host() {
            return;
        }
        let kicks = std::mem::take(&mut *self.kick_list.lock().unwrap());
        let bans = self.ban_list.lock().unwrap().clone();
        let revoked = self.session.lock().unwrap().moderate(
            &kicks,
            &bans,
            self.no_more_players.load(Ordering::Relaxed),
            Instant::now(),
        );
        for (id, announced) in revoked {
            info!("Host revoked peer {id}");
            if announced {
                self.peer_departed(state, id);
            }
            self.peer.remove_direct(id);
        }
    }

    pub(super) fn receive_transport(self: &Arc<Self>, state: &mut NetInnerState) -> bool {
        let batch = self.peer.recv();
        let full = batch.len() >= ingress::TRANSPORT_TURN;
        for event in batch {
            let now = Instant::now();
            let events = match event {
                Transport::PeerConnected(id) => {
                    if id != self.peer.my_id() {
                        let mut session = self.session.lock().unwrap();
                        session.bind_host(self.peer.host_id());
                        let admitted = if matches!(&self.peer, omni::PeerVariant::Tangled(_)) {
                            session.connected_direct(id, now)
                        } else {
                            session.connected(id, now)
                        };
                        drop(session);
                        if !admitted && self.is_host() {
                            self.peer.remove_direct(id);
                        }
                    }
                    continue;
                }
                Transport::PeerSuspended(id) => {
                    self.session.lock().unwrap().suspend(id);
                    continue;
                }
                Transport::PeerDisconnected(id) => {
                    let was_connected = self.session.lock().unwrap().disconnected(id);
                    if was_connected || id == self.peer.host_id() {
                        self.peer_departed(state, id);
                    }
                    continue;
                }
                Transport::LocalLobbyReconnecting => {
                    self.reset_voice(state);
                    self.session.lock().unwrap().pause();
                    self.accept_local.store(false, Ordering::SeqCst);
                    self.recovering.store(true, Ordering::Relaxed);
                    state.try_ws_write_option("foxy_recovering", true);
                    continue;
                }
                Transport::LocalLobbyLost => {
                    self.back_out.store(true, Ordering::Relaxed);
                    return false;
                }
                Transport::Message { src, data } => {
                    self.session.lock().unwrap().receive(src, &data, now)
                }
            };
            for event in events {
                self.dispatch(state, event);
                if self.back_out.load(Ordering::Relaxed) {
                    return false;
                }
            }
        }
        full
    }

    pub(super) fn poll_transport(self: &Arc<Self>, state: &mut NetInnerState) {
        let floor = Duration::from_millis(self.motion_interval_ms.load(Ordering::Relaxed).into());
        let events = {
            let mut session = self.session.lock().unwrap();
            let now = Instant::now();
            if matches!(&self.peer, omni::PeerVariant::Tangled(_)) {
                session.probe_direct(now, |id| self.peer.direct_path(id));
            }
            session.poll_with_spacing(now, floor, |id, frame, reliability, wait| {
                self.peer.send_frame(id, frame, reliability, wait)
            })
        };
        for event in events {
            self.dispatch(state, event);
        }
    }

    fn dispatch(self: &Arc<Self>, state: &mut NetInnerState, event: Event) {
        // A world offer or skin may leave in this very poll, before the
        // periodic report. Only sample an authenticated game stream once
        // per transition. The SDK query runs outside the session mutex.
        if let Event::Connected(id) | Event::Resumed(id) = &event
            && let omni::PeerVariant::Steam(peer) = &self.peer
        {
            let path = peer.initial_path(*id);
            self.session.lock().unwrap().prime_steam(*id, path);
        }
        match event {
            Event::Withdrawn(id) => self.peer_departed(state, id),
            Event::Removed => {
                self.accept_local.store(false, Ordering::SeqCst);
                state.try_ws_write_option("foxy_recovering", true);
                self.back_out.store(true, Ordering::Relaxed);
            }
            Event::Connected(id) => {
                self.clear_protocol_notice(id);
                self.peer_joined(state, id);
            }
            Event::Resumed(id) => {
                self.clear_protocol_notice(id);
                info!("Verified stream resumed with {id}");
                if id == self.peer.host_id() && !state.awaiting_host_offer && !state.run_transition
                {
                    self.admit_game(state);
                }
            }
            Event::NewRun => {
                state.offered_generation = 0;
                self.reset_voice(state);
                self.retire_local_run();
                state.guest_seed_correction = None;
                self.clone()
                    .handle_net_msg(state, self.peer.host_id(), NetMsg::EndRun);
            }
            Event::Message(id, message) => {
                self.clone().handle_net_msg(state, id, message);
            }
            Event::Failed(id, reason) => {
                let host = self.peer.host_id();
                note_failure(&mut self.protocol_notice.lock().unwrap(), host, id, reason);
                if !self.is_host() && id == host {
                    if matches!(reason, Fault::History | Fault::Capacity) && self.rebind_game(state)
                    {
                        return;
                    }
                    self.accept_local.store(false, Ordering::SeqCst);
                    state.try_ws_write_option("foxy_recovering", true);
                    state.awaiting_host_offer = true;
                }
                error!("Stopped unsafe stream for {id} ({reason:?})");
            }
        }
    }

    /// Never restart local play in response to a guest. Rebinding requires
    /// either the admitted host stream to have failed, or a local request.
    pub(super) fn rebind_game(&self, state: &mut NetInnerState) -> bool {
        if !may_rebind(
            self.is_host(),
            state.ms.is_some(),
            state.run_transition,
            state.seed_reload,
        ) || !self
            .session
            .lock()
            .unwrap()
            .request_rebind(rand::random(), Instant::now())
        {
            return false;
        }
        self.accept_local.store(false, Ordering::SeqCst);
        self.local_connected.store(false, Ordering::Relaxed);
        self.reset_voice(state);
        self.resync_relaunch.store(true, Ordering::Relaxed);
        self.recovering.store(true, Ordering::Relaxed);
        *self.protocol_notice.lock().unwrap() = None;
        state.try_ws_write_option("foxy_recovering", true);
        if let Some(mut socket) = state.ms.take() {
            let _ = socket.flush();
        }
        state.connected_run = None;
        state.link_log.detach_game();
        state.run_transition = false;
        state.awaiting_host_offer = true;
        state.had_a_disconnect = false;
        self.retire_local_run();
        self.chunk_map.lock().unwrap().reset();
        self.integrity_peers.lock().unwrap().clear();
        let local = self.peer.my_id();
        self.sprite_cache.lock().unwrap().keep_local(local);
        self.minas.lock().unwrap().retain(|id, _| *id == local);
        self.nicknames.lock().unwrap().retain(|id, _| *id == local);
        self.players_sprite
            .lock()
            .unwrap()
            .retain(|id, _| *id == local);
        true
    }

    /// Only the local TCP bridge can report an actual vanilla NG+ change.
    /// Loading an existing NG+ save must keep its recovered checkpoint.
    pub(super) fn enter_biome(&self, state: &mut NetInnerState, generation: u16, transition: bool) {
        if state.run_transition || state.seed_reload || state.ms.is_none() {
            return;
        }
        let session = self.session.lock().unwrap();
        let prior = session.generation();
        let expected = session.expected_biome(state.offered_generation);
        drop(session);
        // A warm transition is driven by vanilla after the ordered ending
        // event. The lobby offer is for a fresh local attachment only.
        if !transition && generation != expected && !(self.is_host() && expected == 0) {
            warn!(
                "Map mismatch: Noita NG+ {generation}, expected NG+ {expected}; restart with the matching save, lobby kept"
            );
            *self.map_retry.lock().unwrap() = Some((generation, expected));
            state.seed_reload = true;
            return;
        }
        if generation < prior
            || (generation != prior
                && if transition {
                    prior.checked_add(1) != Some(generation)
                } else {
                    prior != 0
                })
        {
            warn!("Rejected unexpected local map change {prior} -> {generation}");
            return;
        }
        if generation != prior {
            if self.is_host() {
                state.world.save_state.enter_biome(generation);
            }
            if transition {
                state.world.reset();
                state.des.reset();
                state.explosion_data.clear();
                state.flags.clear();
                let retained: Vec<_> = self
                    .loopback_channel
                    .1
                    .try_iter()
                    .filter(|m| !m.refers_to_biome())
                    .collect();
                for msg in retained {
                    let _ = self.loopback_channel.0.send(msg);
                }
                if self.is_host() {
                    state.world.save_state.report(state.persist_group());
                }
            }
            self.session
                .lock()
                .unwrap()
                .enter_biome(generation, Instant::now());
            info!("Entered NG+ map {generation}, transition={transition}");
        }
        if transition {
            // Ordered after already written DES and terrain, before new data.
            state.try_ms_write(&ws_encode_proxy("biome_ready", generation));
        }
    }

    pub(super) fn retire_local_run(&self) {
        // Only loopback uses this channel. Keep lobby actions across an epoch change.
        let control: Vec<_> = self
            .loopback_channel
            .1
            .try_iter()
            .filter(|m| !m.is_run_payload() && !matches!(m, NetMsg::EndRun) && !m.is_world_offer())
            .collect();
        for msg in control {
            let _ = self.loopback_channel.0.send(msg);
        }
    }

    pub(super) fn update_pressure(&self, state: &mut NetInnerState) {
        let now = Instant::now();
        state.next_pressure_report = now + Duration::from_millis(500);
        // Sample each Steam socket once for the pacing decision, diagnostics
        // and UI. No SDK call or connection lock under the session mutex.
        let steam = match &self.peer {
            omni::PeerVariant::Steam(peer) => Some(peer.generate_report()),
            omni::PeerVariant::Tangled(_) => None,
        };
        let stats = {
            let mut session = self.session.lock().unwrap();
            if let Some(report) = &steam {
                session.pace_steam(|id| report.path(id));
            } else {
                session.pace_direct(|id| self.peer.direct_path(id));
            }
            session.game_stats(now, state.ms.is_some())
        };
        if let Some(report) = state.link_log.tick(self, now, steam)
            && !stats.recovering
            && !state.awaiting_host_offer
            && state.connected_run.is_some()
        {
            state.try_ws_write_option("foxy_link_answer", report.as_str());
        }
        // The lab needs transport counters even when the GUI is closed.
        // Opt in via RUST_LOG=info,foxy_link=debug. No player names,
        // addresses, message bodies, or platform identifiers are logged.
        if tracing::enabled!(target: "foxy_link", tracing::Level::DEBUG)
            && !self.peer.is_steam()
            && let Some(rows) = self.connection_health()
        {
            for row in rows {
                if let Some(p) = self.peer.direct_path(row.id) {
                    tracing::debug!(target:"foxy_link", "quic peer={} rtt_us={} window={} lost={} sent={} tx={} rx={} dtx={} drx={} free={} bytes={} unsent={} age_ms={} retries={} stale={} udp={} acks={} streams={} pings={} frequency={} lost_bytes={} congestion={}",
                        row.id.0, p.rtt.as_micros(), p.window_bytes, p.lost_packets, p.sent_packets,
                        p.sent_bytes, p.received_bytes, p.sent_datagrams, p.received_datagrams,
                        p.datagram_space, row.stats.bytes, row.stats.unsent_bytes, row.stats.age.as_millis(),
                        row.stats.retransmits, row.stats.late,
                        p.counters.udp, p.counters.acks, p.counters.streams, p.counters.pings,
                        p.counters.frequency, p.counters.lost_bytes, p.counters.congestion);
                }
            }
        }
        state.try_ws_write_option(
            "foxy_net_kib",
            stats.bytes.div_ceil(1024).min(u32::MAX as usize) as u32,
        );
        state.try_ws_write_option(
            "foxy_net_oldest",
            stats.age.as_millis().min(u32::MAX as u128) as u32,
        );
        let stalled = stats.recovering || state.awaiting_host_offer;
        let pressure = if stalled { 3 } else { stats.pressure };
        state.world.allow_terrain_checks(pressure < 2);
        if pressure != state.pressure_level {
            state.pressure_level = pressure;
            state.try_ws_write_option("foxy_net_pressure", pressure);
            info!(
                "Adaptive sync pressure {pressure}, {} bytes, oldest {:?}, unsent {} bytes for {:?}, {} retries, {} merged, {} skin deferrals",
                stats.bytes,
                stats.age,
                stats.unsent_bytes,
                stats.unsent_age,
                stats.retransmits,
                stats.superseded,
                stats.skin_retries
            );
        }
        if self.recovering.swap(stalled, Ordering::Relaxed) != stalled {
            state.try_ws_write_option("foxy_recovering", stalled);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_current_host_fault_can_offer_a_local_restart() {
        let host = OmniPeerId(7);
        let other = OmniPeerId(9);
        let mut slot = None;
        note_failure(&mut slot, host, other, Fault::History);
        assert_eq!(slot, Some((other, ProtocolNotice::PeerPaused)));
        assert!(!ProtocolNotice::PeerPaused.allows_retry(other, host));
        note_failure(&mut slot, host, host, Fault::Malformed);
        note_failure(&mut slot, host, other, Fault::Version);
        assert_eq!(slot, Some((host, ProtocolNotice::HostPaused)));
        for notice in [ProtocolNotice::HostPaused, ProtocolNotice::RetryBlocked] {
            assert!(notice.allows_retry(host, host));
            assert!(!notice.allows_retry(host, other));
        }
        note_failure(&mut slot, host, host, Fault::Version);
        assert_eq!(slot, Some((host, ProtocolNotice::Incompatible)));
        assert!(!ProtocolNotice::Incompatible.allows_retry(host, host));
    }

    #[test]
    fn detached_run_transition_does_not_block_recovery() {
        assert!(may_rebind(false, false, true, false));
        assert!(may_rebind(false, true, false, false));
        assert!(!may_rebind(false, true, true, false));
        assert!(!may_rebind(false, false, false, true));
        assert!(!may_rebind(true, false, false, false));
    }
}
