//! Mod lists are optional, peer-reported metadata. Never use them to
//! install files or override the independently checked EW manifest.
use super::{NetManager, NetMsg, OmniPeerId};
use crate::mod_manager::get_mods;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tangled::Reliability;

const COOLDOWN: Duration = Duration::from_secs(2);
const WAIT: Duration = Duration::from_secs(10);

fn valid(names: &[String]) -> bool {
    names.len() <= 2048
        && names
            .iter()
            .all(|n| !n.trim().is_empty() && n.len() <= 1024 && !n.contains(char::is_control))
        && names.iter().map(String::len).sum::<usize>() <= 64 * 1024
}

/// Read once on entering a lobby and again when Noita attaches. A network
/// request never causes a disk access, even if a guest polls repeatedly.
#[derive(Default)]
pub(super) struct LocalMods {
    names: Vec<String>,
    last_reply: HashMap<OmniPeerId, Instant>,
}

impl LocalMods {
    pub(super) fn read(saves: Option<&Path>) -> Self {
        let names = saves
            .and_then(|path| get_mods(path).ok())
            .filter(|names| valid(names))
            .unwrap_or_default();
        Self {
            names,
            ..Self::default()
        }
    }

    pub(super) fn reply(&mut self, peer: OmniPeerId, now: Instant) -> Option<NetMsg> {
        if self
            .last_reply
            .get(&peer)
            .is_some_and(|t| now.duration_since(*t) < COOLDOWN)
        {
            return None;
        }
        self.last_reply.insert(peer, now);
        Some(NetMsg::Mods {
            mods: self.names.clone(),
        })
    }

    pub(super) fn forget(&mut self, peer: OmniPeerId) {
        self.last_reply.remove(&peer);
    }
}

#[derive(Clone)]
pub(crate) struct Request {
    pub(crate) peer: OmniPeerId,
    start: Instant,
    pub(crate) names: Option<Arc<Vec<String>>>,
}

impl Request {
    pub(crate) fn refresh_ready(&self, now: Instant) -> bool {
        now.duration_since(self.start) >= COOLDOWN
    }

    pub(crate) fn waiting(&self, now: Instant) -> bool {
        self.names.is_none() && now.duration_since(self.start) < WAIT
    }
}

#[derive(Default)]
pub(crate) struct Selection(Option<Request>);

impl Selection {
    pub(crate) fn current(&self) -> Option<Request> {
        self.0.clone()
    }

    fn begin(&mut self, peer: OmniPeerId, now: Instant) -> bool {
        if self
            .0
            .as_ref()
            .is_some_and(|r| r.peer == peer && !r.refresh_ready(now))
        {
            return false;
        }
        self.0 = Some(Request {
            peer,
            start: now,
            names: None,
        });
        true
    }

    pub(super) fn receive(&mut self, source: OmniPeerId, names: Vec<String>) {
        if let Some(r) = &mut self.0
            && r.peer == source
            && r.names.is_none()
            && valid(&names)
        {
            r.names = Some(Arc::new(names));
        }
    }

    pub(super) fn forget(&mut self, peer: OmniPeerId) {
        if self.0.as_ref().is_some_and(|r| r.peer == peer) {
            self.0 = None;
        }
    }
}

impl NetManager {
    pub(crate) fn request_mods(&self, peer: OmniPeerId) {
        let send = self.active_mods.lock().unwrap().begin(peer, Instant::now());
        if send {
            self.send(peer, &NetMsg::RequestMods, Reliability::Reliable);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const A: OmniPeerId = OmniPeerId(7);
    const B: OmniPeerId = OmniPeerId(8);

    #[test]
    fn only_a_requested_peers_first_valid_reply_can_change_its_view() {
        let mut view = Selection::default();
        let now = Instant::now();
        view.receive(A, vec!["unsolicited".into()]);
        assert!(view.current().is_none());
        assert!(view.begin(A, now));
        assert!(!view.begin(A, now));
        assert!(view.begin(B, now));
        view.receive(A, vec!["late".into()]);
        view.receive(B, vec!["bad\nlabel".into()]);
        view.receive(B, vec!["a".repeat(1025)]);
        view.receive(B, vec!["z".to_owned(); 2049]);
        view.receive(B, vec!["b".repeat(1024); 65]);
        assert!(view.current().unwrap().waiting(now));
        assert!(!view.current().unwrap().waiting(now + WAIT));
        view.receive(B, vec!["Моя мантия".into()]);
        view.receive(B, vec!["replaced".into()]);
        view.forget(A);
        let b = view.current().unwrap();
        assert_eq!(b.peer, B);
        assert_eq!(b.names.unwrap().as_slice(), ["Моя мантия"]);
        assert!(view.begin(B, now + WAIT));
        view.receive(B, vec![]);
        assert!(view.current().unwrap().names.unwrap().is_empty());
        view.forget(B);
        assert!(view.current().is_none());
    }

    #[test]
    fn snapshot_is_bounded_refreshed_only_locally_and_missing_file_gets_a_reply() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("save00")).unwrap();
        let path = root.path().join("save00/mod_config.xml");
        fs::write(
            &path,
            r#"<Mods><Mod enabled="0" name="old"/><Mod enabled="1" name="quant.ew"/></Mods>"#,
        )
        .unwrap();
        let mut list = LocalMods::read(Some(root.path()));
        fs::write(&path, "broken").unwrap();
        let now = Instant::now();
        assert!(matches!(list.reply(A,now),Some(NetMsg::Mods{mods}) if mods == ["quant.ew"]));
        assert!(list.reply(A, now).is_none());
        assert!(list.reply(B, now).is_some());
        assert!(list.reply(A, now + COOLDOWN).is_some());
        list.forget(B);
        assert!(list.reply(B, now).is_some());
        for source in [None, Some(root.path())] {
            let mut list = LocalMods::read(source);
            assert!(matches!(list.reply(A,now),Some(NetMsg::Mods{mods}) if mods.is_empty()));
        }
        fs::File::create(path)
            .unwrap()
            .set_len(4 * 1024 * 1024 + 1)
            .unwrap();
        assert!(get_mods(root.path()).is_err());
    }
}
