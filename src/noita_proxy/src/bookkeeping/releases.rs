//! A network version is advertised in the lobby. The separate EW API
//! version is the interface expected by the native bridge.
use std::fmt::Display;

/// Keep the two first-party origins together. A line-delimited record
/// also makes both literals unambiguous in stripped executable audits.
pub(crate) fn github_origins() -> (&'static str, &'static str) {
    const ORIGINS: &str = "
https://github.com/Akseleron/foxy-noita-coop
https://api.github.com/repos/Akseleron/foxy-noita-coop/releases
";
    ORIGINS.trim().split_once('\n').expect("two GitHub origins")
}

#[cfg(test)]
#[test]
fn the_public_project_and_release_api_use_the_same_owner_and_repository() {
    let (project, releases) = github_origins();
    assert_eq!(project, "https://github.com/Akseleron/foxy-noita-coop");
    let slug = project.strip_prefix("https://github.com/").unwrap();
    assert_eq!(
        releases,
        format!("https://api.github.com/repos/{slug}/releases")
    );
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    pub fn parse_from_mod(version: &str) -> Option<Self> {
        let strip_suffix = version.strip_prefix("return \"")?.strip_suffix('"')?;
        Self::parse_from_string(strip_suffix)
    }
    pub fn parse_from_display(version: &str) -> Option<Self> {
        Self::parse_from_string(version.strip_prefix('v')?)
    }
    fn parse_from_string(version: &str) -> Option<Self> {
        fn field(value: &str) -> Option<u32> {
            if value.len() > 1 && value.starts_with('0')
                || !value.bytes().all(|n| n.is_ascii_digit())
            {
                return None;
            }
            value.parse().ok()
        }
        let mut nums = version.split('.');
        let major = field(nums.next()?)?;
        let minor = field(nums.next()?)?;
        let patch = field(nums.next()?)?;
        if nums.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }
    /// Lobby compatibility is separate from the bundled EW Lua API version.
    pub fn network() -> Self {
        let [major, minor, patch] = crate::release_manifest::current().game.0;
        Self {
            major: major.into(),
            minor: minor.into(),
            patch: patch.into(),
        }
    }
    pub fn current() -> Self {
        Self::parse_from_string(env!("CARGO_PKG_VERSION")).expect("can always parse crate version")
    }
}

impl Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "v{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_release_identity() {
        let version = Version::network();
        assert_eq!(version.to_string(), "v5.4.2");
        assert_eq!(Version::parse_from_display("v5.4.2"), Some(version));
        assert_ne!(Version::parse_from_display("v5.4.0"), Some(version));
        for v in [
            "v5.0",
            "v5.4.0.1",
            "v05.4.0",
            "v5.0.+0",
            "v5.4.0 ",
            "v5..0",
            "5.4.0",
            "v4294967296.0.0",
        ] {
            assert!(Version::parse_from_display(v).is_none(), "{v}");
        }
        assert_eq!(
            Version::parse_from_mod(include_str!(
                "../../../../Noita/mods/quant.ew/files/version.lua"
            )),
            Some(Version::current())
        );
        let marker = format!("Foxy Noita Co-op {version}");
        for file in [
            include_str!("../../../../Noita/mods/quant.ew/init.lua"),
            include_str!("../../../../Noita/mods/quant.ew/mod.xml"),
        ] {
            assert!(file.contains(&marker));
        }
        let raw = format!(r#""{}""#, &version.to_string()[1..]);
        for file in [
            include_str!(
                "../../../../Noita/mods/quant.ew/files/system/foxy_version/integrity_bridge.lua"
            ),
            include_str!(
                "../../../../Noita/mods/quant.ew/files/system/foxy_version/foxy_version.lua"
            ),
        ] {
            assert!(file.contains(&raw));
        }
    }

    #[test]
    fn project_release_markers_match_the_bundled_manifest() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Noita/mods/quant.ew");
        let manifest = include_str!("../../../../Noita/mods/quant.ew/FOXY-INTEGRITY.sha256");
        for marker in [
            "files/version.lua",
            "init.lua",
            "mod.xml",
            "files/system/foxy_version/integrity_bridge.lua",
            "files/system/foxy_version/foxy_version.lua",
        ] {
            let bytes = std::fs::read(root.join(marker)).unwrap();
            let entry = format!("{}  {marker}", crate::integrity::sha256(&bytes));
            assert!(manifest.lines().any(|line| line == entry), "{marker}");
        }
    }
}
