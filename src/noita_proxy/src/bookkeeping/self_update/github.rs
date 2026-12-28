//! GitHub is a transport. Only the pinned Ed25519 publisher can authorise
//! a release. API JSON and redirects cannot choose an arbitrary origin.
use super::fetch::Progress;
use crate::release_manifest::{LIMIT, Release, Version};
use eyre::{Result, ensure, eyre};
use flate2::bufread::GzDecoder;
use serde::Deserialize;
use std::io::Read;
use std::time::Duration;
use url::Url;

const CATALOG: &str = "foxy-release-v2.txt";
pub(super) const API_LIMIT: u64 = 3 * 1024 * 1024;

// Keep ureq's automatic decompression disabled. Resumable assets, indexes and
// the signed catalogue must be read exactly as stored, including byte offsets.
fn gzip_response(response: &ureq::Response, api: bool) -> Result<bool> {
    // ureq's all() drops undecodable values. Count header names as well so
    // invalid bytes or duplicate fields cannot be mistaken for identity.
    let count = response
        .headers_names()
        .iter()
        .filter(|h| *h == "content-encoding")
        .count();
    match (count, response.header("Content-Encoding")) {
        (0, None) => Ok(false),
        (1, Some(e)) if e.eq_ignore_ascii_case("identity") => Ok(false),
        (1, Some(e)) if api && e.eq_ignore_ascii_case("gzip") => Ok(true),
        _ => Err(eyre!("Unexpected GitHub content encoding")),
    }
}

fn decode_api(wire: &[u8]) -> Result<Vec<u8>> {
    // Read through EOF for CRC and ISIZE validation. The BufRead decoder
    // leaves any additional members or trailing garbage in the input slice.
    let mut decoder = GzDecoder::new(wire);
    let mut json = Vec::new();
    (&mut decoder).take(API_LIMIT + 1).read_to_end(&mut json)?;
    ensure!(json.len() as u64 <= API_LIMIT, "GitHub JSON exceeds limit");
    ensure!(decoder.into_inner().is_empty(), "Trailing GitHub gzip data");
    Ok(json)
}

#[derive(Deserialize)]
struct Entry {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

fn select(raw: &[u8], preview: bool) -> Result<Option<(Version, bool, String)>> {
    let entries: Vec<Entry> = if preview {
        serde_json::from_slice(raw)?
    } else {
        vec![serde_json::from_slice(raw)?]
    };
    ensure!(entries.len() <= 30, "Unexpected number of GitHub releases");
    let mut best: Option<(Version, bool, String)> = None;
    for e in entries {
        if e.draft || (!preview && e.prerelease) {
            continue;
        }
        let Some(s) = e.tag_name.strip_prefix('v') else {
            continue;
        };
        let version = if e.prerelease {
            let Some(v) = s.strip_suffix("-test") else {
                continue;
            };
            v
        } else {
            s
        };
        let Ok(v) = version.parse::<Version>() else {
            continue;
        };
        let rank = (v, !e.prerelease);
        if best.as_ref().is_none_or(|(b, t, _)| rank > (*b, !*t)) {
            best = Some((v, e.prerelease, e.tag_name));
        }
    }
    Ok(best)
}

fn allowed_redirect(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.port_or_known_default() == Some(443)
        && matches!(
            url.host_str(),
            Some(
                "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "github-releases.githubusercontent.com"
            )
        )
}

fn make_agent(https: bool) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .https_only(https)
        .redirects(0)
        .user_agent("Foxy-Noita-Coop-Updater")
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(25))
        .timeout_write(Duration::from_secs(12))
        .build()
}

pub(super) struct Client {
    agent: ureq::Agent,
    #[cfg(test)]
    local: Option<std::net::SocketAddr>,
    #[cfg(test)]
    pub(super) responses: std::sync::Mutex<Vec<(String, u16)>>,
}

impl Client {
    pub fn new() -> Self {
        Self {
            agent: make_agent(true),
            #[cfg(test)]
            local: None,
            #[cfg(test)]
            responses: Default::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn fixture(addr: std::net::SocketAddr) -> Self {
        assert!(addr.ip().is_loopback());
        Self {
            agent: make_agent(false),
            local: Some(addr),
            responses: Default::default(),
        }
    }

    fn request(
        &self,
        original: Url,
        resume: Option<(u64, &str)>,
        progress: &Progress,
        api: bool,
    ) -> Result<(ureq::Response, bool)> {
        // Record only the public resource name, never a redirect or query.
        let resource = if api {
            "api".to_owned()
        } else {
            original
                .path()
                .rsplit('/')
                .next()
                .unwrap_or("asset")
                .to_owned()
        };
        let mut url = original;
        #[cfg(test)]
        if let Some(local) = self.local {
            url = Url::parse(&format!(
                "http://{local}{}",
                &url[url::Position::BeforePath..]
            ))?;
        }
        for _ in 0..4 {
            progress.idle()?;
            let mut r = self
                .agent
                .get(url.as_str())
                .set("Accept-Encoding", if api { "gzip" } else { "identity" });
            r = if api {
                r.set("Accept", "application/vnd.github+json")
                    .set("X-GitHub-Api-Version", "2022-11-28")
            } else {
                r.set("Accept", "application/octet-stream")
            };
            if let Some((at, tag)) = resume {
                r = r.set("Range", &format!("bytes={at}-")).set("If-Range", tag);
            }
            // Never log a release-asset redirect URL. It has a short-lived access token.
            let resp = match r.call() {
                Ok(response) => response,
                Err(ureq::Error::Status(_, response)) => response,
                Err(_) => return Err(eyre!("GitHub connection failed")),
            };
            tracing::info!("Foxy update GET {} status {}", resource, resp.status());
            #[cfg(test)]
            self.responses
                .lock()
                .unwrap()
                .push((resource.clone(), resp.status()));
            let gzip = gzip_response(&resp, api)?;
            match resp.status() {
                301 | 302 | 303 | 307 | 308 if !api => {
                    let mut loc = resp.all("Location").into_iter();
                    let next = Url::parse(loc.next().ok_or_else(|| eyre!("Missing redirect"))?)
                        .map_err(|_| eyre!("Bad redirect"))?;
                    ensure!(
                        loc.next().is_none() && allowed_redirect(&next),
                        "Unexpected GitHub redirect"
                    );
                    #[cfg(test)]
                    ensure!(
                        self.local.is_none(),
                        "Test endpoint cannot redirect externally"
                    );
                    url = next;
                }
                200 | 206 | 416 | 404 => {
                    ensure!(
                        !resp.content_type().starts_with("text/html"),
                        "Unexpected content type"
                    );
                    return Ok((resp, gzip));
                }
                n => return Err(eyre!("GitHub HTTP {n}")),
            }
        }
        return Err(eyre!("Too many redirects"));
    }

    pub fn asset(
        &self,
        tag: &str,
        name: &str,
        resume: Option<(u64, &str)>,
        progress: &Progress,
    ) -> Result<ureq::Response> {
        for id in [tag, name] {
            ensure!(
                !id.is_empty()
                    && !id.starts_with('.')
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')),
                "Invalid asset name"
            );
        }
        let (project, _) = crate::bookkeeping::releases::github_origins();
        let url = Url::parse(&format!("{project}/releases/download/{tag}/{name}"))?;
        Ok(self.request(url, resume, progress, false)?.0)
    }

    pub fn latest(&self, preview: bool, progress: &Progress) -> Result<Option<Release>> {
        let suffix = if preview { "?per_page=30" } else { "/latest" };
        let (_, releases) = crate::bookkeeping::releases::github_origins();
        let url = Url::parse(&format!("{releases}{suffix}"))?;
        let (response, gzip) = self.request(url, None, progress, true)?;
        if !preview && response.status() == 404 {
            return Ok(None);
        }
        let raw = bounded(response, API_LIMIT, progress)?;
        let raw = if gzip { decode_api(&raw)? } else { raw };
        progress.check()?;
        let Some((version, test, tag)) = select(&raw, preview)? else {
            return Ok(None);
        };
        let bytes = bounded(
            self.asset(&tag, CATALOG, None, progress)?,
            LIMIT as u64,
            progress,
        )?;
        #[cfg(test)]
        let release = if self.local.is_some() {
            Release::sample(&bytes)?
        } else {
            Release::parse(&bytes)?
        };
        #[cfg(not(test))]
        let release = Release::parse(&bytes)?;
        ensure!(
            release.version == version
                && release.tag() == tag
                && release.test == test
                && (preview || !release.test),
            "Release metadata does not match signed catalogue"
        );
        Ok(Some(release))
    }
}

pub(super) fn bounded(
    response: ureq::Response,
    limit: u64,
    progress: &Progress,
) -> Result<Vec<u8>> {
    ensure!(response.status() == 200, "Missing GitHub release data");
    if let Some(size) = response.header("Content-Length") {
        ensure!(
            size.parse::<u64>()? <= limit,
            "GitHub response exceeds limit"
        );
    }
    let mut raw = Vec::new();
    let read = progress
        .reader(response.into_reader())
        .take(limit + 1)
        .read_to_end(&mut raw);
    // Count the response body consumed from HTTP, never the expanded JSON.
    progress
        .metadata
        .fetch_add(raw.len() as u64, std::sync::atomic::Ordering::Relaxed);
    read?;
    ensure!((raw.len() as u64) <= limit, "GitHub response exceeds limit");
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_release_asset_hosts_are_allowed() {
        for u in [
            "http://release-assets.githubusercontent.com/a",
            "https://release-assets.githubusercontent.com.evil.example/a",
            "https://objects.githubusercontent.com@evil.example/a",
            "https://x@objects.githubusercontent.com/a",
            "https://127.0.0.1/a",
            "https://github.com/a",
            "https://objects.githubusercontent.com:8025/foo",
            "https://release-assets.githubusercontent.com/a#b",
        ] {
            assert!(!allowed_redirect(&Url::parse(u).unwrap()), "{u}");
        }
        assert!(allowed_redirect(&Url::parse("https://release-assets.githubusercontent.com/github-production-release-asset/x?token=redacted").unwrap()));
    }
    #[test]
    fn filter_drafts_channels_and_malformed_tags_before_forming_urls() {
        let data = br#"[{"tag_name":"v9.0.0-test","draft":true,"prerelease":true},
          {"tag_name":"v5.5.0-test","draft":false,"prerelease":true},
          {"tag_name":"v05.6.1","draft":false,"prerelease":false},
          {"tag_name":"v99.0.0/../aa","draft":false,"prerelease":false},
          {"tag_name":"v5.7.0-test","draft":false,"prerelease":false},
          {"tag_name":"v5.2.0","draft":false,"prerelease":false},
          {"tag_name":"v5.4.0-test","draft":false,"prerelease":true}]"#;
        assert_eq!(select(data, true).unwrap().unwrap().2, "v5.5.0-test");
        assert!(
            select(
                br#"{"tag_name":"v8.0.0-test","draft":false,"prerelease":true}"#,
                false
            )
            .unwrap()
            .is_none()
        );
        let tie=br#"[{"tag_name":"v5.5.0-test","draft":false,"prerelease":true},{"tag_name":"v5.5.0","draft":false,"prerelease":false}]"#;
        assert_eq!(select(tie, true).unwrap().unwrap().2, "v5.5.0");
    }
}
