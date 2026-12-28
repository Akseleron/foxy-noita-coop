//! Local queue telemetry and optional SDK counters have different scopes.
//! In particular an unanswered probe is never counted as a dropped packet.
mod personal;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{
    lang::tr,
    net::{
        NetManager, PeerHealth,
        link::{self, Snapshot},
        omni::OmniPeerId,
        steam_networking::PerPeerStatus,
    },
    steam_helper::SteamState,
};
use eframe::egui::{Color32, Grid, ScrollArea, Ui};

#[derive(Default)]
pub(crate) struct ConnectionView {
    last_sample: Option<Instant>,
    last_poll: Option<Instant>,
    pub(crate) portraits: HashMap<OmniPeerId, image::RgbaImage>,
    peers: Vec<PeerHealth>,
    snapshot: Option<Arc<Snapshot>>,
    names: HashMap<OmniPeerId, String>,
    summary_sent: Option<Instant>,
}

impl ConnectionView {
    /// Sample local state at most twice a second. Neither drawing the roster
    /// nor a missed try_lock may stall a transport tick or clear the last view.
    pub(crate) fn sample(&mut self, manager: &NetManager) {
        let now = Instant::now();
        if self
            .last_sample
            .is_some_and(|last| now.duration_since(last) < Duration::from_millis(500))
        {
            return;
        }
        let Some(mut rows) = manager.connection_health() else {
            return;
        };
        let Ok(names) = manager.nicknames.try_lock() else {
            return;
        };
        let next_names = names
            .iter()
            .map(|(id, name)| (*id, crate::moderation::display(name)))
            .collect();
        drop(names);
        let Ok(images) = manager.minas.try_lock() else {
            return;
        };
        self.portraits.clone_from(&images);
        drop(images);
        self.names = next_names;
        rows.sort_by_key(|s| s.id.0);
        self.peers = rows;
        self.last_sample = Some(now);
    }

    pub(crate) fn name(&self, id: OmniPeerId) -> Option<&str> {
        self.names
            .get(&id)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }

    pub(crate) fn roster(
        &self,
        me: OmniPeerId,
    ) -> impl Iterator<Item = (OmniPeerId, Option<PeerHealth>)> + '_ {
        self.peers
            .iter()
            .filter(move |s| s.id != me)
            .map(|s| (s.id, Some(*s)))
            .chain(std::iter::once((me, None)))
    }

    fn refresh(&mut self, manager: &NetManager, steam: Option<&SteamState>) {
        self.sample(manager);
        let now = Instant::now();
        if self
            .last_poll
            .is_some_and(|last| now.duration_since(last) < Duration::from_millis(500))
        {
            return;
        }
        self.last_poll = Some(now);
        self.snapshot = manager.link.request(now);
        if let Some(steam) = steam
            && let Some(report) = self.snapshot.as_ref().and_then(|s| s.steam.as_ref())
        {
            for row in &report.per_peer_statuses {
                self.names
                    .entry(row.peer)
                    .or_insert_with(|| steam.get_user_name(row.peer.into()));
            }
        }
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        manager: &NetManager,
        steam: Option<&SteamState>,
        rate: &mut crate::net::MotionRate,
    ) -> bool {
        self.refresh(manager, steam);
        let now = Instant::now();
        let snapshot = self.snapshot.as_deref().filter(|s| s.current(now));
        ScrollArea::vertical()
            .id_salt("connections")
            .show(ui, |ui| {
                let open_log = personal::show(ui, snapshot, &mut self.summary_sent, now);
                ui.add_space(6.0);
                ui.heading(tr("foxy-net-heading"));
                let previous = *rate;
                motion_settings(ui, rate);
                if *rate != previous {
                    manager.set_motion_rate(*rate);
                }
                if !manager.peer.is_steam() {
                    ui.label(tr("foxy_direct_info"));
                }
                ui.label(tr("foxy-net-scope"));
                if self.peers.is_empty() {
                    ui.label(tr("foxy-net-no-peers"));
                }
                for sample in &self.peers {
                    let name = self
                        .names
                        .get(&sample.id)
                        .cloned()
                        .unwrap_or_else(|| sample.id.to_string());
                    let path = snapshot
                        .filter(|_| link::online(sample))
                        .and_then(|s| s.direct.get(&sample.id));
                    peer_card(ui, &name, *sample, path);
                }
                if let Some(report) = snapshot.and_then(|s| s.steam.as_ref()) {
                    ui.add_space(8.0);
                    ui.heading("Steam");
                    ui.label(tr("foxy-steam-scope"));
                    for row in &report.per_peer_statuses {
                        let name = self
                            .names
                            .get(&row.peer)
                            .cloned()
                            .unwrap_or_else(|| row.peer.to_string());
                        ui.push_id(("steam", row.peer.0), |ui| {
                            ui.group(|ui| {
                                ui.strong(name);
                                ui.small(format!("ID {}", row.peer));
                                steam_card(ui, &row.status);
                            });
                        });
                    }
                }
                open_log
            })
            .inner
    }
}

pub(crate) fn motion_settings(ui: &mut Ui, rate: &mut crate::net::MotionRate) {
    use crate::net::MotionRate::{Auto, Hz5, Hz10, Hz20};
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("foxy-motion-limit"));
        ui.selectable_value(rate, Auto, tr("foxy-motion-auto"));
        for (limit, label) in [(Hz20, "20"), (Hz10, "10"), (Hz5, "5")] {
            ui.selectable_value(rate, limit, label);
        }
    });
    ui.small(tr("foxy-motion-hint"));
}

fn bytes_age(bytes: usize, age: Duration) -> String {
    format!(
        "{bytes} {}  ·  {} {}",
        tr("foxy-bytes"),
        age.as_millis(),
        tr("foxy-ms")
    )
}

fn line(ui: &mut Ui, label: &str, value: impl ToString) {
    ui.label(tr(label));
    ui.strong(value.to_string());
    ui.end_row();
}

pub(crate) fn state_label(sample: PeerHealth) -> (&'static str, Color32) {
    let s = sample.stats;
    if s.failed {
        ("foxy-net-failed", Color32::LIGHT_RED)
    } else if s.recovering {
        ("foxy-net-recovering", Color32::YELLOW)
    } else if !sample.ready {
        ("foxy-net-joining", Color32::YELLOW)
    } else if s.pressure >= 1 {
        ("foxy-net-busy", Color32::YELLOW)
    } else {
        ("foxy-net-ok", Color32::LIGHT_GREEN)
    }
}

fn peer_card(ui: &mut Ui, name: &str, sample: PeerHealth, path: Option<&tangled::DirectPath>) {
    let s = sample.stats;
    let (state, color) = state_label(sample);
    ui.group(|ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong(name).on_hover_text(sample.id.as_hex());
            ui.small(format!("ID {}", sample.id));
            ui.colored_label(color, tr(state));
        });
        Grid::new(("session", sample.id.0))
            .striped(true)
            .show(ui, |ui| {
                line(
                    ui,
                    "foxy-net-unsent",
                    bytes_age(s.unsent_bytes, s.unsent_age),
                );
                line(
                    ui,
                    "foxy-net-flight",
                    format!(
                        "{} {}",
                        s.bytes.saturating_sub(s.unsent_bytes),
                        tr("foxy-bytes")
                    ),
                );
                line(
                    ui,
                    "foxy-net-oldest",
                    format!("{} {}", s.age.as_millis(), tr("foxy-ms")),
                );
                line(
                    ui,
                    "foxy-net-silence",
                    sample.since_frame.map_or_else(
                        || "—".into(),
                        |d| format!("{} {}", d.as_millis(), tr("foxy-ms")),
                    ),
                );
                if let Some(p) = path {
                    line(
                        ui,
                        "foxy-quic-rtt",
                        format!("{:.1} {}", p.rtt.as_secs_f64() * 1000.0, tr("foxy-ms")),
                    );
                    line(
                        ui,
                        "foxy-quic-loss",
                        format!("{} / {}", p.lost_packets, p.sent_packets),
                    );
                    line(
                        ui,
                        "foxy-quic-window",
                        format!("{} {}", p.window_bytes, tr("foxy-bytes")),
                    );
                }
                line(ui, "foxy-net-retries", s.retransmits);
                line(ui, "foxy-net-merged", s.superseded);
            });
    });
}

fn quality(fraction: f32) -> String {
    if (0.0..=1.0).contains(&fraction) {
        format!("{:.1} %", fraction * 100.0)
    } else {
        "—".into()
    }
}

fn steam_card(ui: &mut Ui, status: &PerPeerStatus) {
    match status {
        PerPeerStatus::Connected { realtimeinfo: info } => {
            Grid::new(ui.id().with("sdk")).striped(true).show(ui, |ui| {
                let latency = info.ping();
                line(
                    ui,
                    "foxy-steam-ping",
                    if latency < 0 {
                        "—".into()
                    } else {
                        format!("{latency} {}", tr("foxy-ms"))
                    },
                );
                line(
                    ui,
                    "foxy-steam-local",
                    quality(info.connection_quality_local()),
                );
                line(
                    ui,
                    "foxy-steam-remote",
                    quality(info.connection_quality_remote()),
                );
                line(
                    ui,
                    "foxy-steam-in",
                    format!("{:.0}", info.in_bytes_per_sec()),
                );
                line(
                    ui,
                    "foxy-steam-out",
                    format!("{:.0}", info.out_bytes_per_sec()),
                );
                line(ui, "foxy-steam-rate", info.send_rate_bytes_per_sec());
                line(ui, "foxy-steam-unreliable", info.pending_unreliable());
                line(ui, "foxy-steam-reliable", info.pending_reliable());
                line(ui, "foxy-steam-unacked", info.sent_unacked_reliable());
            });
        }
        PerPeerStatus::AwaitingIncoming => {
            ui.label(tr("foxy-steam-wait"));
        }
        PerPeerStatus::ConnectionPending => {
            ui.label(tr("foxy-net-joining"));
        }
        PerPeerStatus::NoFurtherInfo => {
            ui.label(tr("foxy-steam-no-data"));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unavailable_quality_is_not_packet_loss() {
        for missing in [f32::NAN, -1.0, 1.1] {
            assert_eq!(super::quality(missing), "—");
        }
        assert_eq!(super::quality(0.0), "0.0 %");
        assert_eq!(super::quality(0.875), "87.5 %");
        assert_eq!(super::quality(1.0), "100.0 %");
    }
}
