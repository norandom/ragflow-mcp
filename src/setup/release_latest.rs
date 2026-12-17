//! The newest stable release, ported from mmhmem
//! (`src/setup/release_latest.rs` of that project, Apache-2.0; task 6.3).
//!
//! Spec: `.kiro/specs/agent-setup`, criteria 3.1 and 3.8, and step 2 of the
//! chain of verification in component 10 of `design.md`.
//!
//! The GitHub releases API (`/repos/<owner>/<repo>/releases/latest`, through
//! `self_update`) is asked first. Only when that fails (for example the
//! unauthenticated API limit of 60 requests an hour is used up) the web
//! page `https://github.com/<owner>/<repo>/releases/latest` is requested
//! without following its redirect, and the tag is read from the `Location`
//! header (`.../releases/tag/<tag>`). That answer has no asset list, so the
//! file names a release must have are filled in from the tag. If both fail,
//! the API's error is returned. A tag that is not a stable
//! `vMAJOR.MINOR.PATCH` is refused either way: a pre-release is never
//! offered as a release.

use std::time::Duration;

use self_update::reqwest::blocking::Client;
use self_update::reqwest::header::LOCATION;
use self_update::reqwest::redirect::Policy;

use crate::setup::record::ReleaseTag;
use crate::setup::release::{
    ReleaseSource, SUMS_NAME, SUMS_SIG_NAME, TIMEOUT, configure, lookup_error, off_runtime,
};
use crate::setup::release_error::ReleaseError;
use crate::setup::release_target::Target;

/// How the newest release was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookupVia {
    /// The GitHub releases API (asset list as published).
    Api,
    /// The `releases/latest` redirect (asset list derived from the tag).
    Redirect,
}

/// The newest stable release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestRelease {
    /// Its tag, e.g. `v0.4.0`.
    pub tag: ReleaseTag,
    /// Its version, e.g. `0.4.0`.
    pub version: String,
    /// The names of its files.
    pub assets: Vec<String>,
    /// How it was found.
    pub via: LookupVia,
}

/// The newest stable release of `source` (see the module docs). Blocking;
/// see the blocking contract in `release.rs`.
pub fn latest_release(
    source: &ReleaseSource,
    target: Target,
) -> Result<LatestRelease, ReleaseError> {
    latest_release_within(source, target, TIMEOUT)
}

/// [`latest_release`] with a per-request `timeout` (the update notice of
/// `update_check.rs` looks the release up with 10 seconds).
pub fn latest_release_within(
    source: &ReleaseSource,
    target: Target,
    timeout: Duration,
) -> Result<LatestRelease, ReleaseError> {
    off_runtime(|| match from_api(source, target, timeout) {
        Ok(latest) => Ok(latest),
        Err(api) => from_redirect(source, target, timeout).map_err(|_| api),
    })
}

fn from_api(
    source: &ReleaseSource,
    target: Target,
    timeout: Duration,
) -> Result<LatestRelease, ReleaseError> {
    let releases = configure(source, target)
        .timeout(timeout)
        .build()
        .and_then(|u| u.get_latest_release())
        .map_err(|e| lookup_error(&e))?;
    let release = releases.latest().ok_or_else(|| ReleaseError::Lookup {
        reason: "no release was found".to_string(),
    })?;
    let tag = stable_tag(&format!("v{}", release.version()))?;
    Ok(LatestRelease {
        version: version_of(&tag),
        tag,
        assets: release
            .assets()
            .iter()
            .map(|a| a.name().to_string())
            .collect(),
        via: LookupVia::Api,
    })
}

fn from_redirect(
    source: &ReleaseSource,
    target: Target,
    timeout: Duration,
) -> Result<LatestRelease, ReleaseError> {
    let failed = |reason: &str| ReleaseError::Lookup {
        reason: reason.to_string(),
    };
    let client = Client::builder()
        .redirect(Policy::none())
        .timeout(timeout)
        .user_agent(concat!("ragflow-claude-mcp/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| failed("the connection could not be set up"))?;
    let response = client
        .get(source.web_latest_url())
        .send()
        .map_err(|_| failed("the connection failed"))?;
    if !response.status().is_redirection() {
        return Err(failed("the release page did not name a release"));
    }
    let location = response
        .headers()
        .get(LOCATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| failed("the release page did not name a release"))?;
    let text = location
        .trim_end_matches('/')
        .rsplit_once("/releases/tag/")
        .map(|(_, tag)| tag)
        .ok_or_else(|| failed("the release page did not name a release"))?;
    let tag = stable_tag(text)?;
    Ok(LatestRelease {
        version: version_of(&tag),
        assets: vec![
            target.archive_name(&tag),
            SUMS_NAME.to_string(),
            SUMS_SIG_NAME.to_string(),
        ],
        tag,
        via: LookupVia::Redirect,
    })
}

/// `text` as a tag if it is a stable `vMAJOR.MINOR.PATCH` (no leading
/// zeros, no pre-release or build suffix).
fn stable_tag(text: &str) -> Result<ReleaseTag, ReleaseError> {
    let number = |p: &str| {
        !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && (p == "0" || !p.starts_with('0'))
    };
    let stable = text
        .strip_prefix('v')
        .map(|rest| rest.split('.').collect::<Vec<_>>())
        .is_some_and(|parts| parts.len() == 3 && parts.iter().all(|p| number(p)));
    let tag = ReleaseTag::try_from(text.to_string()).map_err(|_| ReleaseError::Lookup {
        reason: "the release tag is not a version number".to_string(),
    })?;
    if stable {
        Ok(tag)
    } else {
        Err(ReleaseError::NotStable {
            tag: tag.as_str().to_string(),
        })
    }
}

/// Whether `tag` names a stable release (criterion 3.8): three numbers after `v`,
/// and no pre-release or build suffix. The lookup gives only such tags; whatever
/// offers a release to install asks this before it does.
pub fn is_stable(tag: &ReleaseTag) -> bool {
    stable_tag(tag.as_str()).is_ok()
}

fn version_of(tag: &ReleaseTag) -> String {
    tag.as_str().trim_start_matches('v').to_string()
}

#[cfg(test)]
mod tests {
    use httpmock::prelude::*;

    use super::*;
    use crate::setup::release_fixtures::{FakeRelease, source};

    #[test]
    fn latest_release_comes_from_the_api() {
        let fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        let server = MockServer::start();
        let _mocks = fake.serve(&server);
        let latest = latest_release(&source(&server), fake.target).unwrap();
        assert_eq!(latest.tag.as_str(), "v9.9.9");
        assert_eq!(latest.version, "9.9.9");
        assert_eq!(latest.via, LookupVia::Api);
        assert!(latest.assets.contains(&"SHA256SUMS.sig".to_string()));
        assert!(latest.assets.contains(&fake.archive_name()));
    }

    #[test]
    fn latest_release_falls_back_to_the_redirect_when_the_api_fails() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/repos/o/r/releases/latest");
            then.status(403).header("x-ratelimit-remaining", "0");
        });
        server.mock(|when, then| {
            when.method(GET).path("/o/r/releases/latest");
            then.status(302).header(
                "location",
                format!("{}/o/r/releases/tag/v1.4.0", server.base_url()),
            );
        });
        let latest = latest_release(&source(&server), Target::LinuxX64).unwrap();
        assert_eq!(latest.tag.as_str(), "v1.4.0");
        assert_eq!(latest.version, "1.4.0");
        assert_eq!(latest.via, LookupVia::Redirect);
        assert_eq!(
            latest.assets,
            [
                "ragflow-claude-mcp-v1.4.0-x86_64-unknown-linux-gnu.tar.gz",
                "SHA256SUMS",
                "SHA256SUMS.sig",
            ]
        );
    }

    #[test]
    fn latest_release_errors_are_plain_when_both_lookups_fail() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.any_request();
            then.status(500).body("<html>secret server page</html>");
        });
        let err = latest_release(&source(&server), Target::LinuxX64).unwrap_err();
        assert!(matches!(err, ReleaseError::Lookup { .. }), "{err}");
        assert_eq!(
            err.to_string(),
            "Could not look up the ragflow-claude-mcp release: the server answered HTTP 500. \
             Nothing was changed."
        );
        assert!(!err.to_string().contains("secret"), "{err}");
    }

    #[test]
    fn only_stable_tags_count_as_releases() {
        assert_eq!(stable_tag("v1.2.3").unwrap().as_str(), "v1.2.3");
        assert_eq!(stable_tag("v0.10.0").unwrap().as_str(), "v0.10.0");
        assert!(is_stable(&stable_tag("v1.2.3").unwrap()));
        // A pre-release and a build are valid tags that are not stable.
        for pre in ["v1.2.3-rc.1", "v1.2.3+b", "v1.2", "v01.2.3"] {
            let err = stable_tag(pre).unwrap_err();
            assert_eq!(
                err,
                ReleaseError::NotStable {
                    tag: pre.to_string()
                }
            );
            let tag = ReleaseTag::try_from(pre.to_owned()).expect("a valid tag");
            assert!(!is_stable(&tag), "{pre}");
            assert_eq!(
                err.to_string(),
                format!(
                    "The newest release ({pre}) is not a stable release, so it is not \
                     installed. Nothing was changed."
                )
            );
        }
        // Without the `v` it is not a tag at all.
        let err = stable_tag("1.2.3").unwrap_err();
        assert!(matches!(err, ReleaseError::Lookup { .. }), "{err}");
    }

    #[test]
    fn a_pre_release_is_never_the_newest_release() {
        let server = MockServer::start();
        // The API names a pre-release and the page of the fallback fails.
        server.mock(|when, then| {
            when.method(GET).path("/repos/o/r/releases/latest");
            then.status(200).json_body(serde_json::json!({
                "tag_name": "v9.10.0-rc.1",
                "name": "v9.10.0-rc.1",
                "created_at": "2026-11-04T00:00:00Z",
                "body": "",
                "assets": [],
            }));
        });
        server.mock(|when, then| {
            when.method(GET).path("/o/r/releases/latest");
            then.status(500).body("<html>secret server page</html>");
        });
        // An asset request would be answered, so that the count below is honest.
        let assets = server.mock(|when, then| {
            when.method(GET).path_prefix("/assets/");
            then.status(200);
        });

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ragflow-claude-mcp-installed");
        std::fs::write(&path, b"OLD").unwrap();
        let err = latest_release(&source(&server), Target::WindowsX64).unwrap_err();
        assert_eq!(
            err,
            ReleaseError::NotStable {
                tag: "v9.10.0-rc.1".to_string(),
            }
        );
        assert_eq!(
            err.to_string(),
            "The newest release (v9.10.0-rc.1) is not a stable release, so it is not \
             installed. Nothing was changed."
        );
        assert_eq!(assets.calls(), 0, "nothing of a pre-release is downloaded");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"OLD",
            "the old binary stays"
        );
    }
}
