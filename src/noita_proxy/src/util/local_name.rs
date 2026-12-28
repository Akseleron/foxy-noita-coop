//! Wait for the owner's persona only if no explicit nickname was set.
//! The network thread reads Steam's local cache once per second while
//! unresolved. A late value is committed once, including across reconnects.
use super::steam_helper::SteamState;
use std::sync::OnceLock;

pub struct LocalName {
    initial: String,
    lookup: Option<Box<dyn Fn() -> String + Send + Sync>>,
    resolved: OnceLock<String>,
}

fn persona(value: String) -> Option<String> {
    let name = value.trim();
    (!name.is_empty() && !name.eq_ignore_ascii_case("[unknown]") && !name.contains('\u{fffd}'))
        .then_some(value)
}

impl LocalName {
    pub(crate) fn new(alias: Option<&str>, steam: Option<&SteamState>, fallback: String) -> Self {
        let client = steam.map(|s| s.client.clone());
        Self::choose(alias, fallback, client.map(|c| move || c.friends().name()))
    }

    fn choose(
        alias: Option<&str>,
        fallback: String,
        lookup: Option<impl Fn() -> String + Send + Sync + 'static>,
    ) -> Self {
        let mut result = Self {
            initial: fallback,
            lookup: None,
            resolved: OnceLock::new(),
        };
        if let Some(name) = alias.filter(|name| !name.trim().is_empty()) {
            result.initial = name.to_owned();
        } else if let Some(read) = lookup {
            if let Some(name) = persona(read()) {
                result.initial = name;
            } else {
                result.lookup = Some(Box::new(read));
            }
        }
        result
    }

    pub(crate) fn get(&self) -> &str {
        self.resolved.get().unwrap_or(&self.initial)
    }

    pub(crate) fn pending(&self) -> bool {
        self.lookup.is_some() && self.resolved.get().is_none()
    }

    pub(crate) fn refresh(&self) -> Option<&str> {
        if self.resolved.get().is_some() {
            return None;
        }
        let name = persona((self.lookup.as_ref()?)())?;
        self.resolved.set(name).ok()?;
        Some(self.get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn late_steam_persona_replaces_fallback_once_and_survives_reconnect() {
        let names = Mutex::new(["", "[unknown]", "\u{fffd}", "Лиса Game"].into_iter());
        let name = LocalName::choose(
            Some("  "),
            "Player".into(),
            Some(move || names.lock().unwrap().next().unwrap().to_owned()),
        );
        assert_eq!(name.get(), "Player");
        assert!(name.pending());
        assert_eq!(name.refresh(), None);
        assert_eq!(name.refresh(), None);
        assert_eq!(name.refresh(), Some("Лиса Game"));
        assert!(!name.pending());
        assert_eq!(name.refresh(), None);
        assert_eq!(name.get(), "Лиса Game");
    }

    #[test]
    fn alias_does_not_read_or_expose_persona_and_direct_mode_does_not_poll() {
        let alias = LocalName::choose(
            Some("Ёж_Тест42"),
            "Player".into(),
            Some(|| -> String { panic!("explicit alias must never fetch the real persona") }),
        );
        assert!(!alias.pending());
        assert_eq!(alias.get(), "Ёж_Тест42");
        assert_eq!(alias.refresh(), None);
        let direct = LocalName::new(None, None, "Player".into());
        assert_eq!(direct.get(), "Player");
        assert!(!direct.pending());
        let cached = LocalName::choose(None, "Player".into(), Some(|| "Лиса".to_owned()));
        assert_eq!(cached.get(), "Лиса");
        assert!(!cached.pending());
    }
}
