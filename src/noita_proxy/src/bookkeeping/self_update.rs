//! Host advertises an authenticated version. No peer can push a filename,
//! arbitrary URL or executable. Consent lasts only for this room.
mod cache;
mod delta;
mod fetch;
mod github;
#[cfg(test)]
mod http_tests;
mod index;
mod stage;
use crate::{
    lang::tr,
    net::{NetManager, messages::NetMsg},
    release_manifest::{Release, current},
    releases::Version,
};
use eframe::egui::{self, Ui};
use fetch::Progress;
use poll_promise::Promise;
use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering::Relaxed},
    time::Duration,
};

fn volume(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{:.1} KiB", bytes as f64 / 1024.),
        _ => format!("{:.2} MiB", bytes as f64 / 1048576.),
    }
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Check(Arc<Progress>, Promise<Result<Option<Release>, String>>),
    Current,
    Download(Release, Arc<Progress>, Promise<Result<(), String>>),
    Failed,
}

#[derive(Default)]
pub struct SelfUpdateManager {
    pub request_update: bool,
    home: Option<PathBuf>,
    stage: Stage,
    consent: bool,
    channel: Option<bool>,
    full: bool,
    last: Option<(u64, u64, u64)>,
    error: Option<String>,
    offered: Option<Release>,
    // The launcher still has the last verified pending bundle while a
    // newer offer is downloading, and also if its replacement fails.
    prepared: Option<Release>,
    advertise: bool,
    last_advertised: Option<std::time::Instant>,
    recipients: std::collections::HashSet<crate::net::omni::OmniPeerId>,
}

impl Drop for SelfUpdateManager {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl SelfUpdateManager {
    pub fn new() -> Self {
        let mut this = Self::default();
        if let Some(home) = std::env::var_os("FOXY_EW_UPDATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.ends_with(crate::release_manifest::ROOT))
        {
            if let Ok(Some(r)) = Release::read(&home.join("pending"))
                && r.newer()
            {
                this.prepared = Some(r);
            }
            this.home = Some(home);
        }
        this
    }

    pub(crate) fn leave(&mut self) {
        self.cancel();
        self.advertise = false;
        self.last_advertised = None;
        self.offered = None;
        self.recipients.clear();
        self.consent = false;
        self.request_update = false;
        self.stage = Stage::Idle;
        self.error = None;
        self.full = false;
        self.channel = None;
    }

    fn preview(&self) -> bool {
        self.channel.unwrap_or(current().test)
    }

    pub fn display_version(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!(
                "Foxy Noita Co-op v{}{} · EW API {}",
                current().version,
                if current().test { "-test" } else { "" },
                Version::current()
            ));
            if ui.small_button(tr("foxy_bundle_help")).clicked() {
                self.request_update = true;
            }
            if self.prepared.is_some() {
                ui.label(tr("fox-download-ready"));
            }
        });
    }

    pub(crate) fn cancel(&self) {
        if let Stage::Download(_, progress, _) | Stage::Check(progress, _) = &self.stage {
            progress.cancel.store(true, Relaxed);
        }
    }

    fn newer(&self, release: &Release) -> bool {
        release.newer()
            && self
                .prepared
                .as_ref()
                .is_none_or(|r| release.order() > r.order())
    }

    fn next_offer(&self) -> Option<&Release> {
        self.offered
            .as_ref()
            .filter(|r| self.newer(r) && (!r.test || self.preview()))
    }

    fn automatic_offer(&self, guest: bool, playing: bool) -> Option<&Release> {
        if guest && self.consent && !playing && matches!(self.stage, Stage::Idle | Stage::Current) {
            self.next_offer()
        } else {
            None
        }
    }

    fn receive_offer(&mut self, release: Release) {
        if self.newer(&release)
            && self
                .offered
                .as_ref()
                .is_none_or(|r| release.order() > r.order())
        {
            self.offered = Some(release);
            if matches!(self.stage, Stage::Current | Stage::Failed) {
                self.stage = Stage::Idle;
            }
        }
    }

    fn check(&mut self) {
        let preview = self.preview();
        let progress = Arc::new(Progress::default());
        self.last = None;
        self.error = None;
        self.stage = Stage::Check(
            progress.clone(),
            Promise::spawn_thread("foxy-channel", move || {
                fetch::latest(preview, &progress).map_err(|e| e.to_string())
            }),
        );
    }

    fn begin(&mut self, release: Release, progress: Arc<Progress>) {
        let Some(home) = self.home.clone() else {
            return;
        };
        if !self.newer(&release) || (release.test && !self.preview()) {
            return;
        }
        self.error = None;
        self.last = None;
        let full = self.full;
        let observer = progress.clone();
        let info = release.clone();
        self.stage = Stage::Download(
            release,
            observer,
            Promise::spawn_thread("foxy-download", move || {
                fetch::download(&home, &info, &progress, full).map_err(|e| e.to_string())?;
                tracing::info!(
                    "Signed Foxy Noita Co-op {} staged, received {} payload bytes, {} metadata bytes",
                    info.tag(),
                    progress.done.load(Relaxed),
                    progress.metadata.load(Relaxed)
                );
                Ok(())
            }),
        );
    }

    fn complete(&mut self, verified: Option<Release>, cancelled: bool, group: bool) {
        self.advertise = false;
        self.recipients.clear();
        self.last_advertised = None;
        if cancelled {
            self.consent = false;
        }
        self.stage = if let Some(r) = verified {
            // Only download() success confirms our platform's ZIP and the
            // atomic pending pointer. A late cancellation must not invite peers.
            self.prepared = Some(r);
            self.advertise = group && !cancelled;
            Stage::Idle
        } else if cancelled {
            Stage::Idle
        } else {
            Stage::Failed
        };
    }

    pub(crate) fn tick(&mut self, ctx: &egui::Context, room: Option<&NetManager>, playing: bool) {
        if playing {
            self.cancel();
        }
        let host = room.filter(|m| m.peer.is_host());
        if let Some(m) = room.filter(|m| !m.peer.is_host())
            && let Ok(mut slot) = m.release_offer.try_lock()
            && let Some(r) = slot.take()
        {
            self.receive_offer(r);
        }
        if let Stage::Check(progress, job) = &self.stage {
            if let Some(result) = job.ready().cloned() {
                if playing || progress.cancel.load(Relaxed) {
                    self.stage = Stage::Idle;
                } else {
                    match result {
                        Err(e) => {
                            tracing::warn!("Update check failed: {e}");
                            self.error = Some(e);
                            self.stage = Stage::Failed;
                        }
                        Ok(Some(r)) if self.newer(&r) => {
                            let progress = progress.clone();
                            self.receive_offer(r.clone());
                            self.begin(r, progress);
                        }
                        Ok(_) => {
                            let metadata = progress.metadata.load(Relaxed);
                            tracing::info!("Foxy update current: metadata={} payload=0", metadata);
                            self.last = Some((0, metadata, 0));
                            self.stage = Stage::Current;
                        }
                    }
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(150));
            }
        }
        if let Stage::Download(r, progress, job) = &self.stage {
            if let Some(result) = job.ready() {
                let verified = result.is_ok().then(|| r.clone());
                let cancelled = progress.cancel.load(Relaxed);
                if let Err(e) = result
                    && !cancelled
                {
                    tracing::warn!("Update deferred: {e}");
                    self.error = Some(e.clone());
                }
                self.last = Some((
                    progress.done.load(Relaxed),
                    progress.metadata.load(Relaxed),
                    progress.components.load(Relaxed),
                ));
                self.complete(verified, cancelled, host.is_some() && !playing);
            } else {
                ctx.request_repaint_after(Duration::from_millis(150));
            }
        }
        if let Some(m) = host
            && self.advertise
            && let Some(r) = &self.prepared
            && !playing
            && self
                .last_advertised
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
        {
            self.last_advertised = Some(std::time::Instant::now());
            if let Some(peers) = m.connection_health() {
                self.recipients
                    .retain(|id| peers.iter().any(|p| p.ready && p.id == *id));
                for peer in peers {
                    if peer.ready && self.recipients.insert(peer.id) {
                        m.send(
                            peer.id,
                            &NetMsg::ReleaseOffer {
                                signed: r.signed.clone(),
                            },
                            tangled::Reliability::Reliable,
                        );
                    }
                }
            }
        }
        let guest = room.is_some() && host.is_none();
        if let Some(offer) = self.automatic_offer(guest, playing).cloned() {
            self.begin(offer, Arc::new(Progress::default()));
        }
    }

    pub(crate) fn badge(&self) -> String {
        let mut label = tr("fox-updates");
        if self.offered.is_some() || self.prepared.is_some() {
            label.push_str(" •");
        }
        label
    }

    pub(crate) fn panel(&mut self, ui: &mut Ui, host: Option<bool>, playing: bool) {
        let busy = matches!(self.stage, Stage::Check(..) | Stage::Download(..));
        ui.heading(format!(
            "Foxy Noita Co-op v{}{}",
            current().version,
            if current().test { "-test" } else { "" }
        ));
        ui.label(tr("fox-update-explain"));
        ui.add_space(6.);
        if self.home.is_none() {
            ui.label(tr("fox-update-launcher"));
            return;
        }
        ui.add_enabled_ui(!busy && !playing, |ui| {
            let mut preview = self.preview();
            if ui
                .checkbox(&mut preview, tr("fox-update-preview"))
                .changed()
            {
                self.channel = Some(preview);
                self.stage = Stage::Idle;
                self.error = None;
                self.consent = false;
            }
            ui.checkbox(&mut self.full, tr("fox-update-full"));
        });
        let newer_offer = self.next_offer().is_some();
        let displayed = match &self.stage {
            Stage::Download(r, ..) => Some(r),
            _ => self.next_offer(),
        };
        if let Some(r) = displayed {
            ui.strong(format!("{} {}", tr("fox-update-offer"), r.tag()));
        }
        if host == Some(false) {
            ui.checkbox(&mut self.consent, tr("fox-update-allow"));
        }
        if playing {
            ui.colored_label(egui::Color32::YELLOW, tr("fox-update-busy"));
        }
        match &self.stage {
            Stage::Check(p, _) | Stage::Download(_, p, _) => {
                if p.planned.load(Relaxed) {
                    let done = p.done.load(Relaxed);
                    let total = p.total.load(Relaxed);
                    let label = format!(
                        "{} {} / {} · {} {}",
                        tr("fox-update-received"),
                        volume(done),
                        volume(total),
                        tr("fox-update-parts"),
                        p.components.load(Relaxed)
                    );
                    let ratio = if total == 0 {
                        1.0
                    } else {
                        (done as f32 / total as f32).min(1.0)
                    };
                    ui.add(egui::ProgressBar::new(ratio).text(label));
                    if done >= total {
                        ui.label(tr("fox-update-verify"));
                    }
                } else {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("fox-update-check"));
                    });
                }
                if ui.button(tr("fox-update-cancel")).clicked() {
                    self.cancel();
                }
                return;
            }
            Stage::Current => {
                ui.colored_label(egui::Color32::LIGHT_GREEN, tr("fox-update-current"));
                if self.full && self.prepared.is_none() && !newer_offer {
                    ui.label(tr("fox-update-repair"));
                }
            }
            Stage::Failed => {
                ui.colored_label(egui::Color32::LIGHT_RED, tr("fox-update-error"));
                if let Some(e) = &self.error {
                    ui.small(e);
                }
            }
            Stage::Idle => {}
        }
        if let Some((payload, metadata, count)) = self.last {
            ui.small(format!(
                "{} {} · {} {} · {} {}",
                tr("fox-update-received"),
                volume(payload),
                tr("fox-update-metadata"),
                volume(metadata),
                tr("fox-update-parts"),
                count
            ));
        }
        if !newer_offer && let Some(ready) = &self.prepared {
            ui.colored_label(
                egui::Color32::LIGHT_GREEN,
                format!("{} · {}", ready.tag(), tr("fox-download-ready")),
            );
            ui.label(tr("fox-update-restart"));
            if host == Some(true)
                && !self.advertise
                && !playing
                && ui.button(tr("fox-update-group")).clicked()
            {
                self.advertise = true;
            }
            return;
        }
        let button = if matches!(self.stage, Stage::Failed) {
            "fox-update-retry"
        } else if host == Some(true) {
            "fox-update-group"
        } else if newer_offer {
            "fox-update-take"
        } else {
            "fox-update-local"
        };
        if ui
            .add_enabled(!playing, egui::Button::new(tr(button)))
            .clicked()
        {
            if let Some(offer) = self.next_offer().cloned() {
                self.begin(offer, Arc::new(Progress::default()));
            } else {
                self.check();
            }
        }
        if host == Some(true) {
            ui.label(tr("fox-update-guests"));
        }
    }

    pub fn self_update(&mut self, ui: &mut Ui) {
        self.tick(ui.ctx(), None, false);
        self.panel(ui, None, false);
        ui.separator();
        if ui.button(tr("button_back")).clicked() {
            self.leave();
            self.request_update = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Model worker results without contacting GitHub or writing an update.
    fn candidate(patch: u16) -> Release {
        let mut r = Release::sample(include_bytes!("../../../update/example.txt")).unwrap();
        r.version = crate::release_manifest::Version([6, 0, patch]);
        r
    }

    #[test]
    fn only_a_successful_host_download_invites_the_group() {
        let mut u = SelfUpdateManager::default();
        u.complete(None, false, true);
        assert!(matches!(u.stage, Stage::Failed) && !u.advertise && u.prepared.is_none());
        u.complete(None, true, true);
        assert!(matches!(u.stage, Stage::Idle) && !u.advertise && u.prepared.is_none());
        // The worker published the local pointer just before cancellation.
        u.complete(Some(candidate(1)), true, true);
        assert!(!u.advertise && u.prepared.is_some());
        u.complete(Some(candidate(2)), false, false);
        assert!(!u.advertise);
        u.complete(Some(candidate(3)), false, true);
        assert!(u.advertise);
        u.leave();
        assert!(!u.advertise && u.prepared.as_ref().unwrap().version == candidate(3).version);
    }

    #[test]
    fn a_newer_host_offer_can_supersede_a_prepared_bundle() {
        let mut u = SelfUpdateManager::default();
        u.complete(Some(candidate(2)), false, false);
        u.receive_offer(candidate(1));
        u.receive_offer(candidate(2));
        assert!(u.next_offer().is_none());
        u.receive_offer(candidate(4));
        u.receive_offer(candidate(3));
        assert_eq!(u.next_offer().unwrap().version, candidate(4).version);
        assert!(u.automatic_offer(true, false).is_none());
        u.consent = true;
        assert!(u.automatic_offer(true, true).is_none());
        assert!(u.automatic_offer(false, false).is_none());
        assert!(u.automatic_offer(true, false).is_some());

        u.complete(None, false, false);
        assert_eq!(u.prepared.as_ref().unwrap().version, candidate(2).version);
        assert!(u.automatic_offer(true, false).is_none(), "no retry loop");
        let retry = u.next_offer().cloned().unwrap();
        u.complete(Some(retry), false, false);
        assert_eq!(u.prepared.as_ref().unwrap().version, candidate(4).version);
        assert!(u.next_offer().is_none() && !u.advertise);
        u.receive_offer(candidate(5));
        u.complete(None, true, false);
        assert!(!u.consent && u.next_offer().is_some());
        assert_eq!(u.prepared.as_ref().unwrap().version, candidate(4).version);
    }

    #[test]
    fn stable_channel_does_not_follow_test_proposals_even_with_consent() {
        let mut u = SelfUpdateManager::default();
        u.channel = Some(false);
        u.consent = true;
        u.receive_offer(candidate(4));
        assert!(u.automatic_offer(true, false).is_none());
        let mut stable = candidate(4);
        stable.test = false;
        u.receive_offer(stable);
        assert!(u.automatic_offer(true, false).is_some_and(|r| !r.test));
    }

    #[test]
    fn version_display_is_local_and_idle() {
        let mut manager = SelfUpdateManager::default();
        let _ = egui::Context::default().run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| manager.display_version(ui));
        });
        assert!(
            !manager.request_update && !manager.consent && matches!(manager.stage, Stage::Idle)
        );
        assert_eq!(
            format!("v{}", current().game),
            Version::network().to_string()
        );
    }
    #[test]
    fn offer_is_host_only_ordered_and_keeps_old_actions_in_place() {
        use crate::net::omni::OmniPeerId as Id;
        let msg = NetMsg::ReleaseOffer {
            signed: include_bytes!("../../../update/example.txt").to_vec(),
        };
        assert!(msg.allowed_route(Id(7), Id(7), Id(8)));
        assert!(!msg.allowed_route(Id(8), Id(7), Id(7)));
        assert!(!msg.allowed_route(Id(8), Id(7), Id(9)));
        assert!(!msg.allow_best_effort());
        let NetMsg::ReleaseOffer { signed } =
            bitcode::decode::<NetMsg>(&bitcode::encode(&msg)).unwrap()
        else {
            panic!()
        };
        assert!(Release::sample(&signed).is_ok());
    }
    #[test]
    fn consent_cannot_cross_lobbies() {
        let mut u = SelfUpdateManager::default();
        u.consent = true;
        u.offered = Some(Release::sample(include_bytes!("../../../update/example.txt")).unwrap());
        u.leave();
        assert!(!u.consent && u.offered.is_none());
    }
}
