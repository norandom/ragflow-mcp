//! Ported from mmhmem, `src/services/update_check.rs` of that project
//! (Apache-2.0; task 8.3): the update notice (spec
//! `.kiro/specs/agent-setup`, criterion 8.9 and component 13 of `design.md`).
//!
//! At the start of the server, one line goes to the log when a newer stable
//! release is known:
//!
//! ```text
//! ragflow-claude-mcp 0.5.2 is available (installed: 0.5.1). To update, run in a terminal: ragflow-claude-mcp update
//! ```
//!
//! It is only a note: nothing installs itself, and the update itself stays
//! `ragflow-claude-mcp update`, which checks signature and checksum.
//!
//! - The server never waits on the network. A plain thread named
//!   `ragflow-update-check` ([`start`]) looks the newest release up with 10
//!   seconds and logs the line at INFO; the process exits without waiting
//!   for the thread.
//! - The lookup runs when the cache is missing, lies in the future or is
//!   older than 24 hours ([`needs_refresh`]), so at most once in 24 hours.
//!   The cache is `update-check.json` in the folder of the install record
//!   ([`cache_path`]): `checked_at` in Unix seconds and the newest stable
//!   tag seen ([`UpdateCache`]), replaced atomically. A failed lookup keeps
//!   the last known tag and still records the attempt, so an offline machine
//!   retries once a day, not at every server start ([`refresh`]).
//! - The lookup runs only when an install record exists and
//!   `RAGFLOW_NO_UPDATE_CHECK` is not set to anything but empty, `0` or
//!   `false` ([`should_start`]).
//! - Only stable `vMAJOR.MINOR.PATCH` tags count; a pre-release is never
//!   announced ([`notice`]).
//! - Nothing here is an error for a user: a cache that cannot be read or
//!   written, or a lookup that fails, is silent, with one line at DEBUG at
//!   most, and the server goes on. The notice names versions only.
//!
//! The process environment is read in [`start_from_process`] only; every
//! other function takes its inputs as arguments.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tracing::{debug, info};

use crate::setup::fsx::{self, FsError};
use crate::setup::record::InstallRecord;
use crate::setup::record_store::{LocationInput, RecordError, RecordStore};
use crate::setup::record_types::ReleaseTag;
use crate::setup::release::ReleaseSource;
use crate::setup::release_latest::latest_release_within;
use crate::setup::release_target::Target;

/// The environment opt-out: `RAGFLOW_NO_UPDATE_CHECK` turns the notice off
/// when it is set to anything but an empty value, `0` or `false`.
pub const ENV_NO_UPDATE_CHECK: &str = "RAGFLOW_NO_UPDATE_CHECK";
/// The cache file name inside the folder of the install record.
pub const CACHE_FILE: &str = "update-check.json";
/// How long a cached answer stays fresh.
pub const REFRESH_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// The timeout of each request of the lookup in the background thread.
pub const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);
/// The name of the thread of the lookup.
const THREAD_NAME: &str = "ragflow-update-check";

/// The content of the cache file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCache {
    /// When the last lookup was attempted: seconds since 1970-01-01T00:00:00Z.
    pub checked_at: u64,
    /// The newest stable tag seen, e.g. `v0.4.0`; `None` until a lookup found
    /// one (`null` in the file).
    pub newest_tag: Option<ReleaseTag>,
}

/// Whether `no_update_check` (the value of [`ENV_NO_UPDATE_CHECK`]) leaves
/// the notice on: it is not set, or set to an empty value, `0` or `false`
/// (in any case, with or without blanks around it). Anything else turns the
/// notice off.
pub fn enabled(no_update_check: Option<&str>) -> bool {
    let off = no_update_check.is_some_and(|value| {
        let value = value.trim();
        !value.is_empty() && value != "0" && !value.eq_ignore_ascii_case("false")
    });
    !off
}

/// Whether the server looks a release up at this start. Both must hold
/// (criterion 8.9): an install record exists (`record` is `Ok(Some(_))`: no
/// record, or one that cannot be read, means no lookup) and
/// `RAGFLOW_NO_UPDATE_CHECK` does not turn the notice off ([`enabled`]).
pub fn should_start(
    record: &Result<Option<InstallRecord>, RecordError>,
    no_update_check: Option<&str>,
) -> bool {
    matches!(record, Ok(Some(_))) && enabled(no_update_check)
}

/// The cache file inside `folder`, the folder of the install record.
pub fn cache_path(folder: &Path) -> PathBuf {
    folder.join(CACHE_FILE)
}

/// Reads the cache at `path`: missing, unreadable or corrupt gives `None`,
/// which counts as a cache that was never written.
pub fn read_cache(path: &Path) -> Option<UpdateCache> {
    let text = fs_err::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Whether a cache is due for a lookup: it is missing, lies in the future
/// (a clock change) or is older than [`REFRESH_EVERY`]. `now` is the current
/// time in Unix seconds.
pub fn needs_refresh(cache: Option<&UpdateCache>, now: u64) -> bool {
    match cache {
        None => true,
        Some(cache) => cache.checked_at > now || now - cache.checked_at >= REFRESH_EVERY.as_secs(),
    }
}

/// Refreshes the cache at `cache` when it is due ([`needs_refresh`]): looks
/// the newest stable release up on `source` with [`LOOKUP_TIMEOUT`] and
/// replaces the cache atomically. A failed lookup keeps the previously known
/// tag and still records the attempt. Returns whether a lookup ran. A cache
/// that cannot be written is logged at DEBUG and nothing else.
pub fn refresh(source: &ReleaseSource, target: Target, cache: &Path, now: u64) -> bool {
    let old = read_cache(cache);
    if !needs_refresh(old.as_ref(), now) {
        return false;
    }
    let newest_tag = match latest_release_within(source, target, LOOKUP_TIMEOUT) {
        Ok(latest) => Some(latest.tag),
        Err(error) => {
            debug!("The update notice could not look up the newest release: {error}");
            old.and_then(|old| old.newest_tag)
        }
    };
    if let Err(error) = write_cache(
        cache,
        &UpdateCache {
            checked_at: now,
            newest_tag,
        },
    ) {
        debug!("The update notice could not write its cache: {error}");
    }
    true
}

/// The notice line when the cache at `cache` names a stable release newer
/// than `own_version` (the version of this binary, e.g. `0.4.0`); otherwise
/// `None`. A `-suffix` of `own_version` makes it a pre-release, so the
/// stable release of the same number counts as newer. Never touches the
/// network: a missing, unreadable or corrupt cache gives no line.
pub fn notice(cache: &Path, own_version: &str) -> Option<String> {
    line(read_cache(cache).as_ref(), own_version)
}

/// Starts the notice for a server when `enabled` holds (see
/// [`should_start`]): a plain thread named `ragflow-update-check` refreshes
/// the cache at `cache` when it is due and logs the line of [`notice`] for
/// the version of this binary at INFO. The thread is not joined: a server
/// that ends earlier does not wait for the lookup. A thread that cannot
/// start just means no notice this time.
pub fn start(source: ReleaseSource, target: Target, cache: PathBuf, enabled: bool) {
    if !enabled {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name(THREAD_NAME.to_string())
        .spawn(move || {
            refresh(&source, target, &cache, now_secs());
            if let Some(line) = notice(&cache, env!("CARGO_PKG_VERSION")) {
                info!("{line}");
            }
        });
    if let Err(error) = spawned {
        debug!("The update notice could not start its thread: {error}");
    }
}

/// Starts the notice for this process: the only function that reads the
/// environment and the record folder. The decision of [`should_start`] is
/// made from the install record in the record folder of this user
/// ([`RecordStore::locate`]) and [`ENV_NO_UPDATE_CHECK`]; the release is
/// looked up on GitHub for this platform. Nothing here is an error.
pub fn start_from_process() {
    // A value that is not text counts as set, so it turns the notice off.
    let no_update_check =
        std::env::var_os(ENV_NO_UPDATE_CHECK).map(|value| value.to_string_lossy().into_owned());
    let store = match RecordStore::locate(&LocationInput::from_process()) {
        Ok(store) => store,
        Err(error) => {
            debug!("No update notice: {error}");
            return;
        }
    };
    let enabled = should_start(&store.load(), no_update_check.as_deref());
    if !enabled {
        debug!(
            "No update notice: there is no usable install record, or {ENV_NO_UPDATE_CHECK} turns it off"
        );
        return;
    }
    let target = match Target::current() {
        Ok(target) => target,
        Err(error) => {
            debug!("No update notice: {error}");
            return;
        }
    };
    start(
        ReleaseSource::github(),
        target,
        cache_path(store.dir()),
        enabled,
    );
}

/// Replaces the cache at `path` with `cache`, atomically.
fn write_cache(path: &Path, cache: &UpdateCache) -> Result<(), FsError> {
    let bytes = serde_json::to_vec(cache).map_err(|_| FsError::Write {
        path: path.to_path_buf(),
        source: io::Error::other("the cache could not be encoded as JSON"),
    })?;
    fsx::write_atomic(path, &bytes)
}

/// [`notice`] for a cache that was read already.
fn line(cache: Option<&UpdateCache>, own_version: &str) -> Option<String> {
    let tag = cache?.newest_tag.as_ref()?.as_str();
    let newest = stable(tag)?;
    let (core, pre) = match own_version.split_once('-') {
        Some((core, _)) => (core, true),
        None => (own_version, false),
    };
    let own = stable(&format!("v{core}"))?;
    let newer = newest > own || (newest == own && pre);
    newer.then(|| {
        format!(
            "ragflow-claude-mcp {} is available (installed: {own_version}). \
             To update, run in a terminal: ragflow-claude-mcp update",
            version(tag)
        )
    })
}

/// The version of a stable tag: `v0.4.0` gives `0.4.0`.
fn version(tag: &str) -> &str {
    tag.strip_prefix('v').unwrap_or(tag)
}

/// `vMAJOR.MINOR.PATCH` as numbers; anything else (a pre-release, a build
/// suffix, leading zeros) gives `None`.
fn stable(tag: &str) -> Option<(u64, u64, u64)> {
    let parts: Vec<&str> = tag.strip_prefix('v')?.split('.').collect();
    let number = |part: &str| {
        let ok = !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'));
        if ok { part.parse().ok() } else { None }
    };
    match parts.as_slice() {
        [a, b, c] => Some((number(a)?, number(b)?, number(c)?)),
        _ => None,
    }
}

/// The current time in Unix seconds, read as `UtcTimestamp::now` reads the
/// clock: a clock before 1970 gives 0.
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use httpmock::prelude::*;
    use httpmock::{Mock, MockServer};

    use super::*;
    use crate::setup::record_store::UnreadableKind;
    use crate::setup::release_fixtures::{OWNER, REPO, source};

    /// Seconds in a day.
    const DAY: u64 = 24 * 60 * 60;
    /// A fixed "now" for the tests, in Unix seconds.
    const NOW: u64 = 1_800_000_000;
    /// A cache as the server writes it: `v1.0.0`, checked at `NOW`.
    const OLD: &str = r#"{"checked_at":1800000000,"newest_tag":"v1.0.0"}"#;

    /// A cache with `tag` (or none) that was last checked at `checked_at`.
    fn cache(tag: Option<&str>, checked_at: u64) -> UpdateCache {
        UpdateCache {
            checked_at,
            newest_tag: tag.map(|tag| ReleaseTag::try_from(tag.to_string()).unwrap()),
        }
    }

    /// A temporary record folder, with `text` as its cache file when given.
    fn folder(text: Option<&str>) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = cache_path(dir.path());
        if let Some(text) = text {
            std::fs::write(&path, text).unwrap();
        }
        (dir, path)
    }

    /// The names of the files in `dir`, sorted.
    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Serves the release `tag` on the releases API of `server`, as GitHub
    /// does; the mock counts the lookups. The `releases/latest` page (the
    /// fallback of the lookup) is not served, so a lookup fails when the API
    /// does.
    fn release<'a>(server: &'a MockServer, tag: &str) -> Mock<'a> {
        server.mock(|when, then| {
            when.method(GET)
                .path(format!("/repos/{OWNER}/{REPO}/releases/latest"));
            then.status(200).json_body(serde_json::json!({
                "tag_name": tag,
                "name": tag,
                "created_at": "2026-11-04T00:00:00Z",
                "body": "",
                "assets": []
            }));
        })
    }

    /// Answers every request of `server` with HTTP 500: the lookup fails on
    /// the API and on the fallback page.
    fn failing(server: &MockServer) -> Mock<'_> {
        server.mock(|when, then| {
            when.any_request();
            then.status(500).body("<html>server page</html>");
        })
    }

    /// Waits until `path` exists, for at most 20 seconds.
    fn await_file(path: &Path) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !path.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn missing_cache_is_refreshed() {
        let server = MockServer::start();
        let latest = release(&server, "v9.9.9");
        let (_dir, path) = folder(None);
        assert!(refresh(&source(&server), Target::LinuxX64, &path, NOW));
        latest.assert_calls(1);
        assert_eq!(read_cache(&path), Some(cache(Some("v9.9.9"), NOW)));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"checked_at":1800000000,"newest_tag":"v9.9.9"}"#
        );
    }

    #[test]
    fn old_cache_is_refreshed() {
        let server = MockServer::start();
        let latest = release(&server, "v9.9.9");
        let (_dir, path) = folder(Some(OLD));
        assert!(refresh(
            &source(&server),
            Target::LinuxX64,
            &path,
            NOW + DAY
        ));
        latest.assert_calls(1);
        assert_eq!(read_cache(&path), Some(cache(Some("v9.9.9"), NOW + DAY)));
    }

    #[test]
    fn fresh_cache_is_not_looked_up() {
        let server = MockServer::start();
        let latest = release(&server, "v9.9.9");
        let (_dir, path) = folder(Some(OLD));
        assert!(!refresh(
            &source(&server),
            Target::LinuxX64,
            &path,
            NOW + DAY - 1
        ));
        latest.assert_calls(0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), OLD);
    }

    #[test]
    fn failed_lookup_keeps_the_old_tag_and_records_the_attempt() {
        let server = MockServer::start();
        let failed = failing(&server);
        let (_dir, path) = folder(Some(OLD));
        assert!(refresh(
            &source(&server),
            Target::LinuxX64,
            &path,
            NOW + DAY
        ));
        assert!(failed.calls() > 0);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"checked_at":1800086400,"newest_tag":"v1.0.0"}"#
        );
    }

    #[test]
    fn failed_first_lookup_records_the_attempt_without_a_tag() {
        let server = MockServer::start();
        let failed = failing(&server);
        let (_dir, path) = folder(None);
        assert!(refresh(&source(&server), Target::LinuxX64, &path, NOW));
        assert!(failed.calls() > 0);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"checked_at":1800000000,"newest_tag":null}"#
        );
        assert_eq!(notice(&path, "0.5.1"), None);
    }

    #[test]
    fn cache_in_the_future_is_refreshed() {
        let server = MockServer::start();
        let latest = release(&server, "v9.9.9");
        assert!(needs_refresh(Some(&cache(None, NOW + 10)), NOW));
        assert!(!needs_refresh(Some(&cache(None, NOW - 10)), NOW));
        let (_dir, path) = folder(Some(r#"{"checked_at":1800000010,"newest_tag":"v1.0.0"}"#));
        assert!(refresh(&source(&server), Target::LinuxX64, &path, NOW));
        latest.assert_calls(1);
        assert_eq!(read_cache(&path), Some(cache(Some("v9.9.9"), NOW)));
    }

    #[test]
    fn cache_file_is_written_atomically() {
        let server = MockServer::start();
        let latest = release(&server, "v9.9.9");
        let (dir, path) = folder(None);
        refresh(&source(&server), Target::LinuxX64, &path, NOW);
        assert_eq!(names_in(dir.path()), vec!["update-check.json"]);
        // Replacing the file leaves no temporary file either.
        refresh(&source(&server), Target::LinuxX64, &path, NOW + DAY);
        latest.assert_calls(2);
        assert_eq!(names_in(dir.path()), vec!["update-check.json"]);
    }

    #[test]
    fn corrupt_cache_reads_as_missing_and_is_replaced() {
        let server = MockServer::start();
        let latest = release(&server, "v9.9.9");
        let (_dir, path) = folder(Some("{not json"));
        assert_eq!(read_cache(&path), None);
        assert_eq!(notice(&path, "0.5.1"), None);
        assert!(refresh(&source(&server), Target::LinuxX64, &path, NOW));
        latest.assert_calls(1);
        assert_eq!(read_cache(&path), Some(cache(Some("v9.9.9"), NOW)));
    }

    #[test]
    fn the_thread_refreshes_a_missing_cache() {
        let server = MockServer::start();
        let latest = release(&server, "v9.9.9");
        let (_dir, path) = folder(None);
        start(source(&server), Target::LinuxX64, path.clone(), true);
        // The thread is not joined: the test waits for its work instead.
        await_file(&path);
        let written = read_cache(&path).expect("the thread wrote the cache");
        assert_eq!(
            written.newest_tag.map(|tag| tag.as_str().to_string()),
            Some("v9.9.9".to_string())
        );
        assert!(written.checked_at > 0);
        latest.assert_calls(1);
    }

    #[test]
    fn the_thread_reads_a_fresh_cache_without_a_lookup() {
        let server = MockServer::start();
        let latest = release(&server, "v9.9.9");
        let text = format!(r#"{{"checked_at":{},"newest_tag":"v1.0.0"}}"#, now_secs());
        let (_dir, path) = folder(Some(&text));
        start(source(&server), Target::LinuxX64, path.clone(), true);
        // Nothing to wait for: after the thread had its time, no request may have arrived.
        std::thread::sleep(Duration::from_millis(300));
        latest.assert_calls(0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn the_thread_is_not_started_when_disabled() {
        let server = MockServer::start();
        let latest = release(&server, "v9.9.9");
        let (_dir, path) = folder(None);
        start(source(&server), Target::LinuxX64, path.clone(), false);
        std::thread::sleep(Duration::from_millis(300));
        assert!(!path.exists());
        latest.assert_calls(0);
    }

    #[test]
    fn the_line_shows_for_a_newer_version() {
        let (_dir, path) = folder(Some(r#"{"checked_at":1800000000,"newest_tag":"v0.5.2"}"#));
        assert_eq!(
            notice(&path, "0.5.1").unwrap(),
            "ragflow-claude-mcp 0.5.2 is available (installed: 0.5.1). To update, run in a terminal: ragflow-claude-mcp update"
        );
        // Ten is more than nine: the parts compare as numbers, not as text.
        let (_dir, path) = folder(Some(r#"{"checked_at":1800000000,"newest_tag":"v0.10.0"}"#));
        assert!(notice(&path, "0.9.0").is_some());
        assert_eq!(notice(&path, "0.10.0"), None);
    }

    #[test]
    fn no_line_for_the_same_version() {
        let (_dir, path) = folder(Some(r#"{"checked_at":1800000000,"newest_tag":"v0.5.1"}"#));
        assert_eq!(notice(&path, "0.5.1"), None);
    }

    #[test]
    fn no_line_for_an_older_version() {
        for tag in ["v0.5.0", "v0.4.9", "v0.1.0"] {
            let (_dir, path) = folder(Some(&format!(
                r#"{{"checked_at":1800000000,"newest_tag":"{tag}"}}"#
            )));
            assert_eq!(notice(&path, "0.5.1"), None, "{tag}");
        }
    }

    #[test]
    fn no_line_for_a_tag_that_is_not_stable() {
        for tag in ["v0.6.0-rc.1", "v0.6.0+build", "v0.6", "v01.0.0"] {
            let (_dir, path) = folder(Some(&format!(
                r#"{{"checked_at":1800000000,"newest_tag":"{tag}"}}"#
            )));
            assert_eq!(notice(&path, "0.5.1"), None, "{tag}");
        }
        // Without the `v` it is not a tag at all: the cache cannot be read.
        let (_dir, path) = folder(Some(r#"{"checked_at":1800000000,"newest_tag":"0.6.0"}"#));
        assert_eq!(notice(&path, "0.5.1"), None);
    }

    #[test]
    fn a_prerelease_build_sees_its_own_stable_release() {
        let (_dir, path) = folder(Some(r#"{"checked_at":1800000000,"newest_tag":"v0.6.0"}"#));
        assert_eq!(
            notice(&path, "0.6.0-dev").unwrap(),
            "ragflow-claude-mcp 0.6.0 is available (installed: 0.6.0-dev). To update, run in a terminal: ragflow-claude-mcp update"
        );
        let (_dir, path) = folder(Some(r#"{"checked_at":1800000000,"newest_tag":"v0.5.9"}"#));
        assert_eq!(notice(&path, "0.6.0-dev"), None);
    }

    #[test]
    fn nothing_is_looked_up_without_a_record() {
        // No record, and a record that cannot be read.
        let unreadable = RecordError::Unreadable {
            path: PathBuf::new(),
            kind: UnreadableKind::InvalidShape,
        };
        assert!(!should_start(&Ok(None), None));
        assert!(!should_start(&Err(unreadable), None));
        // With a record, the lookup is on.
        assert!(should_start(&Ok(Some(InstallRecord::new())), None));
    }

    #[test]
    fn nothing_is_looked_up_with_the_variable_set() {
        for value in ["1", "true", "yes", "00", " 1 "] {
            assert!(!enabled(Some(value)), "{value:?}");
        }
        for value in ["", "0", "false", "FALSE", "False", " 0 "] {
            assert!(enabled(Some(value)), "{value:?}");
        }
        assert!(enabled(None));
        // A record does not override the variable.
        let record = Ok(Some(InstallRecord::new()));
        assert!(!should_start(&record, Some("1")));
        assert!(should_start(&record, Some("0")));
    }
}
