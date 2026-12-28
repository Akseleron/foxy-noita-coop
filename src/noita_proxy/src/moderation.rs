//! A review belongs to one participant in one live room. No moderation
//! state or display names are written to the local player profile.
use crate::{
    net::{NetManager, omni::OmniPeerId},
    tr,
};
use eframe::egui::{Color32, Key, Ui};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Action {
    Kick,
    Ban,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Review {
    peer: OmniPeerId,
    action: Action,
    expires: Instant,
}
const REVIEW_TIME: Duration = Duration::from_secs(30);

impl Review {
    pub(crate) fn new(peer: OmniPeerId, action: Action) -> Self {
        Self {
            peer,
            action,
            expires: Instant::now() + REVIEW_TIME,
        }
    }

    fn eligible(self, now: Instant, host: bool, me: OmniPeerId, visible: &[OmniPeerId]) -> bool {
        now < self.expires && host && self.peer != me && visible.contains(&self.peer)
    }

    fn active(self, net: &NetManager) -> bool {
        self.eligible(
            Instant::now(),
            net.peer.is_host(),
            net.peer.my_id(),
            &net.visible_players(),
        )
    }
}

#[derive(Default)]
pub(crate) struct Moderation {
    names: HashMap<OmniPeerId, String>,
}

pub(crate) fn display(name: &str) -> String {
    name.chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(64)
        .collect()
}

fn queue(list: &mut Vec<OmniPeerId>, peer: OmniPeerId) {
    if !list.contains(&peer) {
        list.push(peer);
    }
}

impl Moderation {
    /// Return true when the review can be dismissed. Confirmation is
    /// physically separate from the action in the player list.
    pub(crate) fn review(&mut self, ui: &mut Ui, net: &NetManager, request: Review) -> bool {
        let id = request.peer;
        let name = net
            .nicknames
            .lock()
            .unwrap()
            .get(&id)
            .map(|s| display(s))
            .unwrap_or_default();
        let kick = request.action == Action::Kick;
        ui.add_space(8.);
        ui.heading(tr(if kick {
            "ew-review-kick"
        } else {
            "ew-review-ban"
        }));
        if !request.active(net) {
            ui.label(tr("ew-review-expired"));
            return ui.button(tr("ew-review-back")).clicked()
                || ui.input(|i| i.key_pressed(Key::Escape));
        }
        ui.group(|ui| {
            if !name.is_empty() {
                ui.strong(&name);
            }
            ui.monospace(id.to_string());
        });
        ui.label(tr(if kick { "ew-kick-info" } else { "ew-ban-info" }));
        ui.add_space(8.);
        let mut close = ui.input(|i| i.key_pressed(Key::Escape));
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("ew-review-cancel")).clicked() {
                close = true;
            }
            let confirm = eframe::egui::Button::new(tr("button_confirm"))
                .fill(Color32::from_rgb(146, 59, 48));
            if ui.add(confirm).clicked() && !close && request.active(net) {
                if kick {
                    queue(&mut net.kick_list.lock().unwrap(), id);
                } else {
                    self.names.insert(id, name);
                    queue(&mut net.ban_list.lock().unwrap(), id);
                }
                close = true;
            }
        });
        close
    }

    pub(crate) fn bans(&mut self, ui: &mut Ui, net: &NetManager) -> bool {
        if !net.peer.is_host() {
            return true;
        }
        let current = net.ban_list.lock().unwrap().clone();
        ui.heading(tr("ew-tab-bans"));
        ui.label(tr("ew-ban-info"));
        for id in current {
            ui.push_id(id, |ui| {
                ui.group(|ui| {
                    if let Some(name) = self.names.get(&id).filter(|s| !s.is_empty()) {
                        ui.strong(name);
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.monospace(id.to_string());
                        if ui.button(tr("foxy-unban")).clicked() {
                            net.ban_list.lock().unwrap().retain(|v| *v != id);
                            self.names.remove(&id);
                        }
                    });
                });
            });
        }
        net.ban_list.lock().unwrap().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_host_can_confirm_a_recent_present_guest() {
        let h = OmniPeerId(0);
        let a = OmniPeerId(2);
        let b = OmniPeerId(3);
        for action in [Action::Kick, Action::Ban] {
            let r = Review::new(a, action);
            let now = Instant::now();
            assert!(r.eligible(now, true, h, &[a, b]));
            assert!(!r.eligible(now, false, h, &[a]));
            assert!(!r.eligible(now, true, a, &[a, b]));
            assert!(!r.eligible(now, true, h, &[b]));
            assert!(!r.eligible(r.expires, true, h, &[a]));
        }
    }

    #[test]
    fn repeated_confirmations_do_not_duplicate_ids_or_display_controls() {
        let mut seen = Vec::new();
        for n in [2, 3, 2, 2, 3] {
            queue(&mut seen, OmniPeerId(n));
        }
        assert_eq!(seen, vec![OmniPeerId(2), OmniPeerId(3)]);
        assert_eq!(display("А\n\u{202e}Б\u{2067}"), "АБ");
        assert_eq!(display(&"М".repeat(115)).chars().count(), 64);
    }
}
