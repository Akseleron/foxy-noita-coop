//! Personal, shareable measurements. Keep the clipboard payload free of
//! addresses, player names, platform IDs and lines from the live log.
use super::{bytes_age, quality, state_label, tr};
use crate::net::link::{Snapshot, online};
use eframe::egui::{Color32, Grid, RichText, Ui};
use std::time::{Duration, Instant};

struct Card {
    role: String,
    status: (String, Color32),
    fields: Vec<(&'static str, String)>,
}

fn latency(rtt: Option<Duration>) -> String {
    rtt.map_or_else(
        || "—".into(),
        |d| format!("{:.1} {}", d.as_secs_f64() * 1000.0, tr("foxy-ms")),
    )
}

fn packet_loss(packets: Option<(u64, u64)>) -> String {
    match packets {
        Some((lost, sent)) if sent > 0 && lost <= sent => format!(
            "{:.1} %  ·  {lost} / {sent}",
            100.0 * lost as f64 / sent as f64
        ),
        _ => "—".into(),
    }
}

impl Card {
    fn new(snapshot: &Snapshot) -> Self {
        let role = if snapshot.is_host {
            tr("player_host")
        } else {
            tr("foxy-link-guest")
        };
        let path = if snapshot.steam.is_some() {
            "Steam"
        } else {
            "QUIC"
        };
        let role = format!("{role}  ·  {path}");
        let mut fields = Vec::new();
        let status = if snapshot.is_host {
            let peers = snapshot.peers.iter().filter(|row| online(row));
            let count = peers.clone().count();
            let worst = peers.filter_map(|row| snapshot.metrics(row).rtt).max();
            fields.push(("foxy-link-worst", latency(worst)));
            let color = match count {
                0 => Color32::LIGHT_GRAY,
                n if n == snapshot.peers.len() => Color32::LIGHT_GREEN,
                _ => Color32::YELLOW,
            };
            (
                format!(
                    "{}  {count} / {}",
                    tr("foxy-link-connected"),
                    snapshot.peers.len()
                ),
                color,
            )
        } else if let Some(host) = snapshot.connection() {
            let metrics = snapshot.metrics(host);
            fields.push(("foxy-link-rtt", latency(metrics.rtt)));
            if snapshot.steam.is_some() {
                fields.push((
                    "foxy-steam-local",
                    metrics.quality_local.map_or_else(|| "—".into(), quality),
                ));
                fields.push((
                    "foxy-steam-remote",
                    metrics.quality_remote.map_or_else(|| "—".into(), quality),
                ));
            } else {
                fields.push(("foxy-link-loss", packet_loss(metrics.packets)));
            }
            fields.push((
                "foxy-link-silence",
                host.since_frame.map_or_else(
                    || "—".into(),
                    |n| format!("{} {}", n.as_millis(), tr("foxy-ms")),
                ),
            ));
            let (key, color) = state_label(*host);
            (tr(key), color)
        } else {
            fields.push(("foxy-link-rtt", "—".into()));
            (tr("foxy-net-joining"), Color32::YELLOW)
        };
        // Include all local destinations, even when the host is relaying a
        // guest's datagrams. Unsent and awaiting-ACK bytes are disjoint.
        let mut unsent = 0;
        let mut oldest = Duration::ZERO;
        let mut flight = 0;
        for row in &snapshot.peers {
            let s = row.stats;
            unsent += s.unsent_bytes;
            oldest = oldest.max(s.unsent_age);
            flight += s.bytes.saturating_sub(s.unsent_bytes);
        }
        fields.push(("foxy-link-unsent", bytes_age(unsent, oldest)));
        fields.push(("foxy-link-flight", format!("{flight} {}", tr("foxy-bytes"))));
        Self {
            role,
            status,
            fields,
        }
    }

    fn text(&self) -> String {
        let mut lines = vec![format!("Foxy Noita Co-op · {} · {}", self.role, self.status.0)];
        for (key, value) in &self.fields {
            lines.push(format!("{}  {value}", tr(key)));
        }
        lines.join("\n")
    }
}

pub(super) fn show(
    ui: &mut Ui,
    snapshot: Option<&Snapshot>,
    sent: &mut Option<Instant>,
    now: Instant,
) -> bool {
    ui.heading(tr("foxy-link-heading"));
    let card = snapshot.map(Card::new);
    if let Some(card) = &card {
        ui.horizontal_wrapped(|ui| {
            ui.strong(&card.role);
            ui.colored_label(card.status.1, &card.status.0);
        });
        Grid::new("my-link").striped(true).show(ui, |ui| {
            for (index, (key, value)) in card.fields.iter().enumerate() {
                ui.label(tr(key));
                if index == 0 {
                    ui.label(RichText::new(value).strong().size(20.0));
                } else {
                    ui.strong(value);
                }
                ui.end_row();
            }
        });
    } else {
        ui.label(tr("foxy-link-wait"));
    }
    ui.horizontal_wrapped(|ui| {
        if let Some(card) = card {
            if ui
                .button(tr("foxy-link-copy"))
                .on_hover_text(tr("foxy-link-private"))
                .clicked()
            {
                ui.ctx().copy_text(card.text());
                *sent = Some(now);
            }
            if sent.is_some_and(|s| now.saturating_duration_since(s) < Duration::from_secs(2)) {
                ui.small(tr("foxy-link-copied"));
            }
        }
        ui.link(tr("ew-tab-proxy-log")).clicked()
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{PeerHealth, omni::OmniPeerId};
    use eframe::egui::{CentralPanel, Context, Pos2, RawInput, Rect, vec2};

    #[test]
    fn zero_traffic_does_not_imply_zero_packet_loss() {
        for unknown in [None, Some((0, 0)), Some((6, 5))] {
            assert_eq!(packet_loss(unknown), "—");
        }
        assert_eq!(packet_loss(Some((3, 10))), "30.0 %  ·  3 / 10");
        assert_eq!(latency(None), "—");
    }

    #[test]
    fn personal_summary_counts_all_local_queues_and_never_copies_peer_ids() {
        let host = OmniPeerId(7123456789);
        let mut row = PeerHealth {
            id: host,
            ready: true,
            since_frame: Some(Duration::from_millis(713)),
            stats: Default::default(),
        };
        row.stats.bytes = 1500;
        row.stats.unsent_bytes = 200;
        row.stats.unsent_age = Duration::from_millis(130);
        let mut other = row;
        other.id = OmniPeerId(7000000001);
        other.stats.unsent_age = Duration::from_millis(510);
        let mut snapshot = Snapshot {
            host,
            when: Instant::now(),
            is_host: false,
            peers: vec![other, row],
            direct: Default::default(),
            steam: None,
        };
        let guest = Card::new(&snapshot);
        let text = guest.text();
        assert_eq!(guest.fields[0], ("foxy-link-rtt", "—".into()));
        assert!(
            text.contains("713")
                && text.contains("400")
                && text.contains("510")
                && text.contains("2600")
        );
        assert!(!text.contains("7123456789") && !text.contains("7000000001"));
        snapshot.is_host = true;
        let host = Card::new(&snapshot);
        assert!(host.status.0.contains("2 / 2"));
        assert_eq!(host.fields[0], ("foxy-link-worst", "—".into()));
        assert!(!host.text().contains("713"));
        let ctx = Context::default();
        for is_host in [true, false] {
            snapshot.is_host = is_host;
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(540., 480.))),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        let width = ui.available_width();
                        assert!(!show(ui, Some(&snapshot), &mut None, Instant::now()));
                        assert!(ui.min_rect().width() <= width + 1.);
                    });
                },
            );
        }
    }
}
