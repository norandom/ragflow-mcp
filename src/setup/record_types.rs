//! Ported from mmhmem, `src/setup/record_types.rs` of that project
//! (Apache-2.0; task 2.7): the validated value types of the install record
//! (design.md §6).
//!
//! Every string the record can hold goes through one of these types, so the
//! record can only contain hashes, release tags, timestamps, config key
//! names and paths (criterion 6.2: the record holds no key and no content of
//! the settings file). Their parse errors are fixed messages that never
//! repeat the rejected text.
//!
//! This crate has no calendar library, so [`UtcTimestamp`] reads the clock of
//! [`std::time::SystemTime`] and converts the seconds to a date itself.

use std::fmt::{self, Write as _};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Fixed error for a value that does not have the expected shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidValue(&'static str);

impl fmt::Display for InvalidValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for InvalidValue {}

/// The SHA-256 of `bytes`, as 64 lowercase hex characters.
fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest.iter() {
        // Writing to a `String` cannot fail.
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Seconds in a day.
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;

/// A lowercase hex SHA-256 digest (64 characters).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Sha256Hex(String);

impl Sha256Hex {
    /// The digest of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        Self(sha256_hex(bytes))
    }

    /// The digest as 64 lowercase hex characters.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Sha256Hex {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        let ok = s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        ok.then_some(Self(s))
            .ok_or(InvalidValue("not a SHA-256 hash"))
    }
}

impl From<Sha256Hex> for String {
    fn from(v: Sha256Hex) -> Self {
        v.0
    }
}

impl fmt::Display for Sha256Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A release tag such as `v0.4.0` or `v0.4.0-rc.1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ReleaseTag(String);

impl ReleaseTag {
    /// The tag text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ReleaseTag {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        let rest = s.strip_prefix('v').unwrap_or("");
        let ok = s.len() <= 64
            && rest.starts_with(|c: char| c.is_ascii_digit())
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'));
        ok.then_some(Self(s))
            .ok_or(InvalidValue("not a release tag"))
    }
}

impl From<ReleaseTag> for String {
    fn from(v: ReleaseTag) -> Self {
        v.0
    }
}

/// A UTC time in the form `2026-12-16T09:31:12Z`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct UtcTimestamp(String);

impl UtcTimestamp {
    /// The current time. A clock before 1970 gives the epoch.
    pub fn now() -> Self {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        Self::from_unix_seconds(secs)
    }

    /// The time that is `secs` seconds after 1970-01-01T00:00:00Z, cut to
    /// whole seconds.
    pub fn from_unix_seconds(secs: u64) -> Self {
        let (year, month, day) = civil_from_days((secs / SECONDS_PER_DAY) as i64);
        let clock = secs % SECONDS_PER_DAY;
        Self(format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
            clock / 3_600,
            clock / 60 % 60,
            clock % 60
        ))
    }

    /// The timestamp text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The same time usable as a folder name on every OS (`:` becomes `-`),
    /// e.g. `2026-12-16T09-30-00Z`.
    pub fn folder_name(&self) -> String {
        self.0.replace(':', "-")
    }
}

/// The date of the day that is `days` days after 1970-01-01 in the proleptic
/// Gregorian calendar: the year, the month (1 to 12) and the day (1 to 31).
/// The arithmetic is Howard Hinnant's `civil_from_days`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = (shifted - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (year + i64::from(month <= 2), month, day)
}

impl TryFrom<String> for UtcTimestamp {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        let b = s.as_bytes();
        let shape = b"0000-00-00T00:00:00Z";
        let ok = b.len() == shape.len()
            && b.iter().zip(shape).all(|(c, want)| match want {
                b'0' => c.is_ascii_digit(),
                other => c == other,
            });
        ok.then_some(Self(s))
            .ok_or(InvalidValue("not a UTC timestamp"))
    }
}

impl From<UtcTimestamp> for String {
    fn from(v: UtcTimestamp) -> Self {
        v.0
    }
}

/// One key name in a JSON pointer or TOML key path (e.g. `mcpServers`).
///
/// At most 128 characters and no control characters. It names a key; the
/// record never stores the value under that key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct KeySegment(String);

impl KeySegment {
    /// The key name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for KeySegment {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        let ok = !s.is_empty() && s.chars().count() <= 128 && !s.chars().any(char::is_control);
        ok.then_some(Self(s))
            .ok_or(InvalidValue("not a config key name"))
    }
}

impl TryFrom<&str> for KeySegment {
    type Error = InvalidValue;
    fn try_from(s: &str) -> Result<Self, InvalidValue> {
        Self::try_from(s.to_owned())
    }
}

impl From<KeySegment> for String {
    fn from(v: KeySegment) -> Self {
        v.0
    }
}

/// Build a key path from string literals (fails on an invalid segment).
pub fn key_path(segments: &[&str]) -> Result<Vec<KeySegment>, InvalidValue> {
    segments.iter().map(|s| KeySegment::try_from(*s)).collect()
}

/// A backup path relative to the record folder, `/`-separated and inside
/// `backups/` (e.g. `backups/2026-12-16T09-30-00Z/config.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BackupPath(String);

impl BackupPath {
    /// The relative form of `backup` (an absolute path returned by
    /// [`crate::setup::fsx::backup`]) when it lies under `record_dir/backups/`.
    pub fn from_absolute(record_dir: &Path, backup: &Path) -> Result<Self, InvalidValue> {
        let rel = backup
            .strip_prefix(record_dir)
            .map_err(|_| InvalidValue("the backup is not inside the record folder"))?;
        let mut parts = Vec::new();
        for c in rel.components() {
            match c {
                Component::Normal(p) => parts.push(
                    p.to_str()
                        .ok_or(InvalidValue("the backup path is not valid text"))?
                        .to_owned(),
                ),
                _ => return Err(InvalidValue("not a backup path")),
            }
        }
        Self::try_from(parts.join("/"))
    }

    /// The relative path text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The absolute path of the backup under `record_dir`.
    pub fn resolve(&self, record_dir: &Path) -> PathBuf {
        self.0
            .split('/')
            .fold(record_dir.to_path_buf(), |p, s| p.join(s))
    }
}

impl TryFrom<String> for BackupPath {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        let mut parts = s.split('/');
        let ok = parts.next() == Some("backups")
            && s.split('/').count() >= 3
            && parts
                .all(|p| !p.is_empty() && p != "." && p != ".." && !p.contains(['\\', ':', '\0']));
        ok.then_some(Self(s))
            .ok_or(InvalidValue("not a backup path"))
    }
}

impl From<BackupPath> for String {
    fn from(v: BackupPath) -> Self {
        v.0
    }
}

/// Tests of the validated values (task 2.7): a value of the wrong shape is
/// refused without its text, and a time is a UTC date.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_types_reject_free_text() {
        assert!(Sha256Hex::try_from("sk-abc".to_owned()).is_err());
        assert!(Sha256Hex::try_from("A".repeat(64)).is_err());
        assert!(Sha256Hex::try_from("0".repeat(63)).is_err());
        assert!(Sha256Hex::try_from("0".repeat(64)).is_ok());
        assert!(ReleaseTag::try_from("api key here".to_owned()).is_err());
        assert!(ReleaseTag::try_from("v0.4.0-rc.1".to_owned()).is_ok());
        assert!(ReleaseTag::try_from("v0.4.0+build.5".to_owned()).is_ok());
        // The tag starts with `v`.
        assert!(ReleaseTag::try_from("0.4.0".to_owned()).is_err());
        assert!(UtcTimestamp::try_from("yesterday".to_owned()).is_err());
        assert!(UtcTimestamp::try_from("2026-12-16T09:31:12".to_owned()).is_err());
        assert!(UtcTimestamp::try_from("2026-12-16 09:31:12Z".to_owned()).is_err());
        assert!(KeySegment::try_from("a\nb").is_err());
        assert!(KeySegment::try_from("").is_err());
        assert!(key_path(&["mcpServers", "ragflow"]).is_ok());
        assert!(key_path(&["ok", "bad\nkey"]).is_err());
        assert!(BackupPath::try_from("../x".to_owned()).is_err());
        assert!(BackupPath::try_from("backups/../x".to_owned()).is_err());
        assert!(BackupPath::try_from("backups/C:/x".to_owned()).is_err());
        assert!(BackupPath::try_from("backups/run".to_owned()).is_err());
        assert!(
            BackupPath::try_from("backups/2026-12-16T09-30-00Z/config.toml".to_owned()).is_ok()
        );
        let err = Sha256Hex::try_from("sk-secret-value".to_owned()).unwrap_err();
        assert!(!err.to_string().contains("sk-secret"));
        assert_eq!(err.to_string(), "not a SHA-256 hash");
        assert_eq!(
            KeySegment::try_from("bad\nkey").unwrap_err().to_string(),
            "not a config key name"
        );
    }

    #[test]
    fn values_round_trip_through_json() {
        let hash = Sha256Hex::of(b"bytes");
        let json = serde_json::to_string(&hash).unwrap();
        assert_eq!(json, format!("\"{hash}\""));
        assert_eq!(serde_json::from_str::<Sha256Hex>(&json).unwrap(), hash);
        let tag = ReleaseTag::try_from("v0.4.0".to_owned()).unwrap();
        assert_eq!(serde_json::to_string(&tag).unwrap(), "\"v0.4.0\"");
        assert_eq!(
            serde_json::from_str::<ReleaseTag>("\"v0.4.0\"").unwrap(),
            tag
        );
        assert_eq!(String::from(tag), "v0.4.0");
        let key = KeySegment::try_from("mcpServers").unwrap();
        assert_eq!(serde_json::to_string(&key).unwrap(), "\"mcpServers\"");
        assert_eq!(key.as_str(), "mcpServers");
        let at = UtcTimestamp::try_from("2026-12-16T09:31:12Z".to_owned()).unwrap();
        assert_eq!(at.folder_name(), "2026-12-16T09-31-12Z");
        assert_eq!(String::from(at.clone()), "2026-12-16T09:31:12Z");
        // A malformed value is an error, never a panic.
        assert!(serde_json::from_str::<Sha256Hex>("64").is_err());
        assert!(serde_json::from_str::<UtcTimestamp>("null").is_err());
    }

    #[test]
    fn sha256_is_the_digest_of_the_bytes() {
        // The values of FIPS 180-2 for the empty input and for `abc`.
        assert_eq!(
            Sha256Hex::of(b"").as_str(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            Sha256Hex::of(b"abc").as_str(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            String::from(Sha256Hex::of(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            Sha256Hex::of(b"abc").to_string(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_time_is_a_utc_date() {
        let at = |secs| UtcTimestamp::from_unix_seconds(secs).as_str().to_owned();
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(86_399), "1970-01-01T23:59:59Z");
        assert_eq!(at(11_016 * 86_400), "2000-02-29T00:00:00Z");
        assert_eq!(at(19_782 * 86_400 + 86_399), "2024-02-29T23:59:59Z");
        assert_eq!(at(20_453 * 86_400 + 86_399), "2025-12-31T23:59:59Z");
        assert_eq!(
            at(20_761 * 86_400 + 9 * 3_600 + 31 * 60 + 12),
            "2026-11-04T09:31:12Z"
        );
        // 2100 is not a leap year: the day after 28 February is 1 March.
        assert_eq!(at(47_541 * 86_400), "2100-03-01T00:00:00Z");
        let now = UtcTimestamp::now();
        assert!(UtcTimestamp::try_from(now.as_str().to_owned()).is_ok());
        assert!(
            now >= UtcTimestamp::try_from("2026-01-01T00:00:00Z".to_owned()).unwrap(),
            "{now:?}"
        );
    }

    #[test]
    fn a_backup_path_is_relative_to_the_record_folder() {
        let record_dir = Path::new("/state/ragflow-mcp");
        let backup = record_dir
            .join("backups")
            .join("2026-12-16T09-30-00Z")
            .join("config.toml");
        let rel = BackupPath::from_absolute(record_dir, &backup).unwrap();
        assert_eq!(rel.as_str(), "backups/2026-12-16T09-30-00Z/config.toml");
        assert_eq!(rel.resolve(record_dir), backup);
        assert_eq!(
            String::from(rel),
            "backups/2026-12-16T09-30-00Z/config.toml"
        );
        let err = BackupPath::from_absolute(Path::new("/elsewhere"), &backup).unwrap_err();
        assert_eq!(
            err.to_string(),
            "the backup is not inside the record folder"
        );
    }
}
