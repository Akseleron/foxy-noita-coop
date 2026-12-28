//! One observation shared by local diagnostics and the connection page.
//! No traffic is generated, no packet contents or user IDs are logged.
use super::{
    NetManager, OmniPeerId, PeerHealth,
    steam_networking::ConnectionStatusReport,
};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const LOG_INTERVAL: Duration = Duration::from_secs(5);
const MAX_UI_AGE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct Monitor {
    requested: AtomicBool,
    latest: Mutex<Option<Arc<Snapshot>>>,
}

impl Monitor {
    /// The UI never waits for a transport or an SDK call. An old RTT must not
    /// be mistaken for a live reading if the network thread has stopped.
    pub(crate) fn request(&self, now: Instant) -> Option<Arc<Snapshot>> {
        self.requested.store(true, Ordering::Relaxed);
        self.latest
            .try_lock()
            .ok()?
            .as_ref()
            .filter(|s| s.current(now))
            .cloned()
    }
}

pub(crate) struct Snapshot {
    pub when: Instant,
    pub is_host: bool,
    pub host: OmniPeerId,
    pub peers: Vec<PeerHealth>,
    pub direct: HashMap<OmniPeerId, tangled::DirectPath>,
    pub steam: Option<ConnectionStatusReport>,
}

impl Snapshot {
    fn capture(
        manager: &NetManager,
        when: Instant,
        steam: Option<ConnectionStatusReport>,
    ) -> Option<Self> {
        // Match the session's actual owner, not a proposed Steam migration.
        // Release the session before polling either transport.
        let (host, peers) = {
            let session = manager.session.try_lock().ok()?;
            (session.host_id(), session.health(when))
        };
        let mut direct = HashMap::new();
        if steam.is_none() {
            for row in &peers {
                if let Some(path) = manager.peer.direct_path(row.id) {
                    direct.insert(row.id, path);
                }
            }
        }
        Some(Self {
            when,
            is_host: manager.peer.is_host(),
            host,
            peers,
            direct,
            steam,
        })
    }

    pub(crate) fn current(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.when) <= MAX_UI_AGE
    }

    pub(crate) fn connection(&self) -> Option<&PeerHealth> {
        if self.is_host {
            return None;
        }
        self.peers.iter().find(|r| r.id == self.host)
    }

    pub(crate) fn metrics(&self, row: &PeerHealth) -> Metrics {
        if !online(row) {
            return Metrics::default();
        }
        if let Some(report) = &self.steam {
            if let Some(info) = report.connected(row.id) {
                return Metrics::steam(
                    info.ping(),
                    info.connection_quality_local(),
                    info.connection_quality_remote(),
                );
            }
        } else if let Some(path) = self.direct.get(&row.id) {
            return Metrics {
                rtt: Some(path.rtt),
                packets: Some((path.lost_packets, path.sent_packets)),
                ..Default::default()
            };
        }
        Metrics::default()
    }
}

pub(crate) fn online(row: &PeerHealth) -> bool {
    row.ready && !row.stats.failed && !row.stats.recovering
}

#[derive(Default)]
pub(crate) struct Metrics {
    pub rtt: Option<Duration>,
    /// Steam estimates in-order delivery, not QUIC packet loss.
    pub quality_local: Option<f32>,
    pub quality_remote: Option<f32>,
    /// QUIC cumulative (lost, sent) on the current hop.
    pub packets: Option<(u64, u64)>,
}

impl Metrics {
    fn steam(ping: i32, local: f32, remote: f32) -> Self {
        let valid = |x: f32| (0.0..=1.0).contains(&x).then_some(x);
        Self {
            rtt: u64::try_from(ping).ok().map(Duration::from_millis),
            quality_local: valid(local),
            quality_remote: valid(remote),
            packets: None,
        }
    }
}

impl Snapshot {
    /// Round trip of the current guest's host hop. Do not expose a
    /// previous RTT when a path has fallen silent or health is unknown.
    fn hud_report(&self, query: u32) -> Option<String> {
        let row = self.connection()?;
        if row.since_frame? > MAX_UI_AGE {
            return None;
        }
        let rtt = self.metrics(row).rtt?.as_micros().div_ceil(1000);
        if rtt > 60_000 {
            return None;
        }
        let transport = if self.steam.is_some() {
            "steam"
        } else {
            "quic"
        };
        Some(format!("{query}:{transport}:{rtt}"))
    }
}

#[derive(Default)]
pub(super) struct LinkLog {
    hud_query: Option<u32>,
    next: Option<Instant>,
    slots: HashMap<OmniPeerId, u64>,
    issued: u64,
}

impl LinkLog {
    pub(super) fn detach_game(&mut self) {
        self.hud_query = None;
    }

    /// Only the local bridge can ask. Keep one slot, not a growing queue.
    pub(super) fn request_hud<'a>(&mut self, mut fields: impl Iterator<Item = &'a str>) {
        if let Some(token) = fields.next()
            && token.len() <= 10
            && token.bytes().all(|b| b.is_ascii_digit())
            && let Ok(query @ 1..=2_147_483_646) = token.parse::<u32>()
            && fields.next().is_none()
        {
            self.hud_query = Some(query);
        }
    }

    /// The ordinary half-second pressure tick shares one transport capture
    /// between the panel, local game and log. No new peer traffic.
    pub(super) fn tick(
        &mut self,
        manager: &NetManager,
        now: Instant,
        steam: Option<ConnectionStatusReport>,
    ) -> Option<String> {
        let query = self.hud_query.take();
        let wanted = manager.link.requested.swap(false, Ordering::Relaxed);
        let due = tracing::enabled!(target: "foxy_link", tracing::Level::INFO)
            && self.next.is_none_or(|t| now >= t);
        if !wanted && !due && query.is_none() {
            return None;
        }
        let snapshot = Snapshot::capture(manager, now, steam)?;
        let reply = query.and_then(|query| snapshot.hud_report(query));
        if due {
            self.visit(
                &snapshot,
                |line| tracing::info!(target: "foxy_link", "{line}"),
            );
        }
        if let Ok(mut slot) = manager.link.latest.try_lock() {
            *slot = Some(Arc::new(snapshot));
        }
        reply
    }

    fn visit(&mut self, snapshot: &Snapshot, mut report: impl FnMut(String)) {
        self.next = Some(snapshot.when + LOG_INTERVAL);
        // Keep stable session-local ordinals when a different guest leaves.
        // Session health comes from a BTreeMap, ordered by peer ID.
        self.slots.retain(|id, _| {
            snapshot
                .peers
                .binary_search_by_key(&id.0, |p| p.id.0)
                .is_ok()
        });
        if snapshot.is_host {
            for row in &snapshot.peers {
                let number = self.slots.entry(row.id).or_insert_with(|| {
                    self.issued += 1;
                    self.issued
                });
                report(record(snapshot, row, &format!("guest{number}")));
            }
        } else if let Some(host) = snapshot.connection() {
            report(record(snapshot, host, "host"));
        }
    }
}

fn record(snapshot: &Snapshot, row: &PeerHealth, target: &str) -> String {
    let metric = snapshot.metrics(row);
    let role = if snapshot.is_host { "host" } else { "guest" };
    let transport = if snapshot.steam.is_some() {
        "steam"
    } else {
        "quic"
    };
    let stats = row.stats;
    let state = if stats.failed {
        "failed"
    } else if stats.recovering {
        "recovering"
    } else if !row.ready {
        "joining"
    } else if stats.pressure > 0 {
        "busy"
    } else {
        "ok"
    };
    let quality = |n: Option<f32>| n.map_or_else(|| "-".into(), |x| format!("{x:.3}"));
    let number = |n: Option<u128>| n.map_or_else(|| "-".into(), |x| x.to_string());
    format!(
        "link role={role} transport={transport} target={target} rtt_us={} quality_local={} quality_remote={} lost={} sent={} bytes={} unsent={} age_ms={} silence_ms={} retries={} state={state}",
        number(metric.rtt.map(|n| n.as_micros())),
        quality(metric.quality_local),
        quality(metric.quality_remote),
        number(metric.packets.map(|(lost, _)| lost.into())),
        number(metric.packets.map(|(_, sent)| sent.into())),
        stats.bytes,
        stats.unsent_bytes,
        stats.age.as_millis(),
        number(row.since_frame.map(|t| t.as_millis())),
        stats.retransmits,
    )
}

#[cfg(test)]
mod tests;
