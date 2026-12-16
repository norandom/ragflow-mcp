//! `SHA256SUMS` and its detached `SHA256SUMS.sig`, ported from mmhmem
//! (`src/setup/release_sums.rs` of that project, Apache-2.0; task 6.3):
//! download, signature check with the trusted keys (zipsign "separate" block,
//! context `SHA256SUMS`) and entry lookup.
//!
//! Spec: `.kiro/specs/agent-setup`, component 10 of `design.md`: the format
//! of the two files and steps 4 and 5 of its chain of verification
//! (criterion 3.4). `zipsign-api` is 0.3.0 here and 0.2.2 in mmhmem; the
//! functions are called by the same names.

use std::time::Duration;

use self_update::http_client::header::{ACCEPT, HeaderMap, HeaderValue};
use zipsign_api::Prehash;
use zipsign_api::verify::{collect_keys, find_match, read_signatures};

use crate::setup::record::Sha256Hex;
use crate::setup::release::SUMS_NAME;
use crate::setup::release_error::{ReleaseError, transport_reason};

/// Largest `SHA256SUMS` or `SHA256SUMS.sig` accepted (both are a few
/// hundred bytes in practice).
const MAX_SMALL_ASSET: u64 = 1024 * 1024;

/// Download a small release file (`SHA256SUMS`, `SHA256SUMS.sig`) to memory.
pub(super) fn download_small(
    url: &str,
    name: &str,
    timeout: Duration,
) -> Result<Vec<u8>, ReleaseError> {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/octet-stream"));
    let mut download = self_update::Download::from_url(url);
    download
        .timeout(timeout)
        .max_download_size(MAX_SMALL_ASSET)
        .show_download_progress(false)
        .replace_headers(headers);
    let mut body = Vec::new();
    download
        .download_to(&mut body)
        .map_err(|e| ReleaseError::Download {
            name: name.to_string(),
            reason: transport_reason(&e),
        })?;
    Ok(body)
}

/// Check that `sig` is a signature of `sums` by one of `keys` (context
/// `SHA256SUMS`). `keys` must not be empty (checked by the caller).
pub(super) fn verify_sums_signature(
    keys: &[[u8; 32]],
    sums: &[u8],
    sig: &[u8],
) -> Result<(), ReleaseError> {
    let keys =
        collect_keys(keys.iter().map(|k| Ok(*k))).map_err(|_| ReleaseError::NoTrustedKeys)?;
    let signatures = read_signatures(&mut &sig[..]).map_err(|_| ReleaseError::BadSumsSignature)?;
    let prehash = Prehash::calculate(&mut &sums[..]).map_err(|_| ReleaseError::BadSumsSignature)?;
    find_match(&keys, &signatures, &prehash, Some(SUMS_NAME.as_bytes()))
        .map(|_| ())
        .map_err(|_| ReleaseError::BadSumsSignature)
}

/// The SHA-256 that `sums` lists for `name`: lines of `<hash>  <name>` (a
/// `*` before the name, binary mode, is accepted). A missing, malformed or
/// repeated entry is refused.
pub(super) fn sums_entry(sums: &[u8], name: &str) -> Result<Sha256Hex, ReleaseError> {
    let none = || ReleaseError::NoSumsEntry {
        name: name.to_string(),
    };
    let text = std::str::from_utf8(sums).map_err(|_| none())?;
    let mut found = None;
    for line in text.lines() {
        let Some((hash, file)) = line.trim_end().split_once(char::is_whitespace) else {
            continue;
        };
        let file = file.trim_start();
        if file.strip_prefix('*').unwrap_or(file) != name {
            continue;
        }
        if found.is_some() {
            return Err(none());
        }
        found = Some(Sha256Hex::try_from(hash.to_ascii_lowercase()).map_err(|_| none())?);
    }
    found.ok_or_else(none)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_entries_are_parsed_strictly() {
        let a = "a".repeat(64);
        let b = "B".repeat(64);
        let text = format!("{a}  x.zip\n{b} *y.tar.gz\n");
        assert_eq!(sums_entry(text.as_bytes(), "x.zip").unwrap().as_str(), a);
        assert_eq!(
            sums_entry(text.as_bytes(), "y.tar.gz").unwrap().as_str(),
            "b".repeat(64)
        );
        assert!(sums_entry(text.as_bytes(), "z.zip").is_err());
        let twice = format!("{a}  x.zip\n{a}  x.zip\n");
        assert!(sums_entry(twice.as_bytes(), "x.zip").is_err());
        assert!(sums_entry(b"abc  x.zip\n", "x.zip").is_err());
    }

    #[test]
    fn a_missing_or_malformed_entry_is_refused_in_the_words_of_the_design() {
        let name = "ragflow-claude-mcp-v1.2.3-x86_64-pc-windows-msvc.zip";
        let refused = |sums: &[u8]| {
            let err = sums_entry(sums, name).unwrap_err();
            assert_eq!(
                err,
                ReleaseError::NoSumsEntry {
                    name: name.to_string()
                }
            );
            err.to_string()
        };
        let text = format!("SHA256SUMS has no usable checksum for {name}. Nothing was changed.");
        assert_eq!(refused(b""), text);
        assert_eq!(
            refused(format!("{}  other.zip\n", "a".repeat(64)).as_bytes()),
            text
        );
        // Not a hash, no file name on the line, and not UTF-8.
        assert_eq!(refused(format!("abc  {name}\n").as_bytes()), text);
        assert_eq!(refused(format!("{}\n", "a".repeat(64)).as_bytes()), text);
        assert_eq!(refused(&[0xff, 0xfe, b'\n']), text);
    }
}
