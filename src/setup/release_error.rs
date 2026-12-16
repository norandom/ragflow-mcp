//! The refusals of the release chain, ported from mmhmem
//! (`src/setup/release_error.rs` of that project, Apache-2.0; task 6.3).
//!
//! Spec: `.kiro/specs/agent-setup`, the table "Error handling" of
//! `design.md`. Every message is a plain sentence that says what failed and
//! that nothing was changed (criterion 3.5). Server response bodies are never
//! part of a message: errors from `self_update` are reduced to their kind, the
//! HTTP status and the URL the request went to.

use std::fmt;

use crate::setup::release::{SUMS_NAME, SUMS_SIG_NAME};

/// Why a release could not be looked up, checked or installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseError {
    /// No release is published for this operating system and processor.
    Unsupported {
        /// The operating system or target that has no release.
        os: String,
        /// The processor type.
        arch: String,
    },
    /// This build has no release signing key, so no download can be checked.
    NoTrustedKeys,
    /// The newest release is not a stable `vMAJOR.MINOR.PATCH` release.
    NotStable {
        /// The tag that was found (validated; never server text otherwise).
        tag: String,
    },
    /// The release could not be found or read.
    Lookup {
        /// What went wrong.
        reason: String,
    },
    /// The release does not list a file it must have.
    MissingAsset {
        /// The file name.
        name: String,
    },
    /// A file of the release could not be downloaded.
    Download {
        /// The file name.
        name: String,
        /// What went wrong.
        reason: String,
    },
    /// `SHA256SUMS.sig` does not verify `SHA256SUMS` with a trusted key.
    BadSumsSignature,
    /// `SHA256SUMS` has no usable entry for a file.
    NoSumsEntry {
        /// The file name.
        name: String,
    },
    /// A downloaded file does not match its `SHA256SUMS` entry.
    HashMismatch {
        /// The file name.
        name: String,
        /// The SHA-256 listed in `SHA256SUMS`.
        expected: String,
        /// The SHA-256 of the downloaded file.
        actual: String,
    },
    /// The archive's embedded signature is missing or not from a trusted key.
    BadArchiveSignature {
        /// The archive name.
        name: String,
        /// What the signature check reported.
        reason: String,
    },
    /// The verified program could not be unpacked or put in place.
    Install {
        /// What went wrong.
        reason: String,
    },
}

impl fmt::Display for ReleaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const UNCHANGED: &str = "Nothing was changed.";
        match self {
            Self::Unsupported { os, arch } => write!(
                f,
                "There is no ragflow-claude-mcp release for this computer ({os}, {arch}). \
                 {UNCHANGED}"
            ),
            Self::NoTrustedKeys => write!(
                f,
                "This ragflow-claude-mcp program has no release signing key built in, so it \
                 cannot check a download. Nothing was downloaded."
            ),
            Self::NotStable { tag } => write!(
                f,
                "The newest release ({tag}) is not a stable release, so it is not installed. \
                 {UNCHANGED}"
            ),
            Self::Lookup { reason } => write!(
                f,
                "Could not look up the ragflow-claude-mcp release: {reason}. {UNCHANGED}"
            ),
            Self::MissingAsset { name } => write!(
                f,
                "The release has no file named {name}, so it cannot be checked. {UNCHANGED}"
            ),
            Self::Download { name, reason } => {
                write!(f, "Could not download {name}: {reason}. {UNCHANGED}")
            }
            Self::BadSumsSignature => write!(
                f,
                "{SUMS_SIG_NAME} is not a valid signature of {SUMS_NAME} by the \
                 ragflow-claude-mcp release key, so the checksum list cannot be trusted. \
                 {UNCHANGED}"
            ),
            Self::NoSumsEntry { name } => {
                write!(
                    f,
                    "{SUMS_NAME} has no usable checksum for {name}. {UNCHANGED}"
                )
            }
            Self::HashMismatch {
                name,
                expected,
                actual,
            } => write!(
                f,
                "The download {name} does not match {SUMS_NAME}: expected SHA-256 {expected}, \
                 got {actual}. {UNCHANGED}"
            ),
            Self::BadArchiveSignature { name, reason } => write!(
                f,
                "The download {name} is not signed by the ragflow-claude-mcp release key \
                 ({reason}). {UNCHANGED}"
            ),
            Self::Install { reason } => {
                write!(
                    f,
                    "Could not install the checked program: {reason}. {UNCHANGED}"
                )
            }
        }
    }
}

impl std::error::Error for ReleaseError {}

/// A short reason for a transport or HTTP failure, without any response body.
pub(super) fn transport_reason(e: &self_update::Error) -> String {
    use self_update::Error as E;
    match e {
        E::NotFound { .. } => "it was not found (HTTP 404)".to_string(),
        E::Unauthorized { status, .. } => format!("the server refused access (HTTP {status})"),
        E::RateLimited { .. } => "GitHub's request limit was reached; try again later".into(),
        E::HttpStatus { status, .. } => format!("the server answered HTTP {status}"),
        E::Transport(_) => "the connection failed".to_string(),
        E::Io(io) => format!("a file error happened ({})", io.kind()),
        E::InvalidResponse { .. } | E::Json(_) => "the answer was not readable".to_string(),
        E::NoReleaseFound { .. } => "no such release was found".to_string(),
        E::SemVer(_) => "the release tag is not a version number".to_string(),
        other => kind_of(other),
    }
}

/// The error kind only (the text before the first `:` of its message).
fn kind_of(e: &self_update::Error) -> String {
    let text = e.to_string();
    let kind = text.split(':').next().unwrap_or("").trim();
    format!("unexpected error ({kind})")
}

/// Map an error of `update_extended` to a plain [`ReleaseError`].
///
/// `gate_mismatch` is the `(expected, actual)` pair recorded by the
/// pre-extraction archive gate when it refused the archive.
pub(super) fn from_update(
    e: self_update::Error,
    archive: &str,
    gate_mismatch: Option<(String, String)>,
) -> ReleaseError {
    use self_update::Error as E;
    let name = archive.to_string();
    match e {
        E::ChecksumMismatch {
            expected, computed, ..
        } => ReleaseError::HashMismatch {
            name,
            expected,
            actual: computed,
        },
        E::ArchiveVerificationRejected { .. } => match gate_mismatch {
            Some((expected, actual)) => ReleaseError::HashMismatch {
                name,
                expected,
                actual,
            },
            None => ReleaseError::Install {
                reason: "the downloaded archive was not the expected file".to_string(),
            },
        },
        E::NoSignatures(_) => ReleaseError::BadArchiveSignature {
            name,
            reason: "it carries no signature".to_string(),
        },
        E::Signature(inner) => ReleaseError::BadArchiveSignature {
            name,
            reason: inner.to_string(),
        },
        E::ChecksumSourceInvalid { .. } => ReleaseError::NoSumsEntry { name },
        E::InstallPathNotWritable { path, .. } => ReleaseError::Install {
            reason: format!("{} cannot be written", path.display()),
        },
        other => ReleaseError::Download {
            name,
            reason: transport_reason(&other),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use self_update::ArchiveKind;
    use self_update::Error as E;

    use super::*;

    /// A boxed error whose message is `text`, standing for a response body.
    fn boxed(text: &str) -> Box<dyn Error + Send + Sync> {
        std::io::Error::other(text).into()
    }

    #[test]
    fn every_text_is_the_one_of_the_design() {
        let expected = "e".repeat(64);
        let actual = "a".repeat(64);
        let hash_text = format!(
            "The download a.zip does not match SHA256SUMS: expected SHA-256 {expected}, got \
             {actual}. Nothing was changed."
        );
        let cases = [
            (
                ReleaseError::Unsupported {
                    os: "linux".to_string(),
                    arch: "aarch64".to_string(),
                },
                "There is no ragflow-claude-mcp release for this computer (linux, aarch64). \
                 Nothing was changed.",
            ),
            (
                ReleaseError::NoTrustedKeys,
                "This ragflow-claude-mcp program has no release signing key built in, so it \
                 cannot check a download. Nothing was downloaded.",
            ),
            (
                ReleaseError::NotStable {
                    tag: "v1.2.3-rc.1".to_string(),
                },
                "The newest release (v1.2.3-rc.1) is not a stable release, so it is not \
                 installed. Nothing was changed.",
            ),
            (
                ReleaseError::Lookup {
                    reason: "the server answered HTTP 500".to_string(),
                },
                "Could not look up the ragflow-claude-mcp release: the server answered HTTP \
                 500. Nothing was changed.",
            ),
            (
                ReleaseError::MissingAsset {
                    name: SUMS_SIG_NAME.to_string(),
                },
                "The release has no file named SHA256SUMS.sig, so it cannot be checked. \
                 Nothing was changed.",
            ),
            (
                ReleaseError::Download {
                    name: "a.zip".to_string(),
                    reason: "it was not found (HTTP 404)".to_string(),
                },
                "Could not download a.zip: it was not found (HTTP 404). Nothing was changed.",
            ),
            (
                ReleaseError::BadSumsSignature,
                "SHA256SUMS.sig is not a valid signature of SHA256SUMS by the \
                 ragflow-claude-mcp release key, so the checksum list cannot be trusted. \
                 Nothing was changed.",
            ),
            (
                ReleaseError::NoSumsEntry {
                    name: "a.zip".to_string(),
                },
                "SHA256SUMS has no usable checksum for a.zip. Nothing was changed.",
            ),
            (
                ReleaseError::HashMismatch {
                    name: "a.zip".to_string(),
                    expected: expected.clone(),
                    actual: actual.clone(),
                },
                hash_text.as_str(),
            ),
            (
                ReleaseError::BadArchiveSignature {
                    name: "a.zip".to_string(),
                    reason: "it carries no signature".to_string(),
                },
                "The download a.zip is not signed by the ragflow-claude-mcp release key (it \
                 carries no signature). Nothing was changed.",
            ),
            (
                ReleaseError::Install {
                    reason: "the release was not installed".to_string(),
                },
                "Could not install the checked program: the release was not installed. \
                 Nothing was changed.",
            ),
        ];
        for (error, text) in cases {
            assert_eq!(error.to_string(), text);
            assert!(error.source().is_none(), "{error}: no cause carries a body");
        }
    }

    #[test]
    fn every_refusal_but_the_missing_key_ends_with_nothing_was_changed() {
        let texts = [
            ReleaseError::Unsupported {
                os: String::new(),
                arch: String::new(),
            }
            .to_string(),
            ReleaseError::NotStable { tag: String::new() }.to_string(),
            ReleaseError::Lookup {
                reason: String::new(),
            }
            .to_string(),
            ReleaseError::MissingAsset {
                name: String::new(),
            }
            .to_string(),
            ReleaseError::Download {
                name: String::new(),
                reason: String::new(),
            }
            .to_string(),
            ReleaseError::BadSumsSignature.to_string(),
            ReleaseError::NoSumsEntry {
                name: String::new(),
            }
            .to_string(),
            ReleaseError::HashMismatch {
                name: String::new(),
                expected: String::new(),
                actual: String::new(),
            }
            .to_string(),
            ReleaseError::BadArchiveSignature {
                name: String::new(),
                reason: String::new(),
            }
            .to_string(),
            ReleaseError::Install {
                reason: String::new(),
            }
            .to_string(),
        ];
        for text in texts {
            assert!(text.ends_with("Nothing was changed."), "{text}");
        }
        assert!(
            ReleaseError::NoTrustedKeys
                .to_string()
                .ends_with("Nothing was downloaded.")
        );
    }

    #[test]
    fn a_transport_reason_names_the_kind_and_a_status_only() {
        let secret = "secret server page with a token";
        let reasons = [
            transport_reason(&E::Transport(boxed(secret))),
            transport_reason(&E::Io(std::io::Error::other(secret))),
            transport_reason(&E::Zip(boxed(secret))),
            transport_reason(&E::http_status_error(404, "https://example.test/a")),
            transport_reason(&E::http_status_error(403, "https://example.test/a")),
            transport_reason(&E::http_status_error(429, "https://example.test/a")),
            transport_reason(&E::http_status_error(500, "https://example.test/a")),
            transport_reason(&E::invalid_response(boxed(secret))),
            transport_reason(&E::Json(boxed(secret))),
            transport_reason(&E::no_release_found()),
            transport_reason(&E::SemVer(boxed(secret))),
        ];
        let expected = [
            "the connection failed",
            "a file error happened (other error)",
            "unexpected error (ZipError)",
            "it was not found (HTTP 404)",
            "the server refused access (HTTP 403)",
            "GitHub's request limit was reached; try again later",
            "the server answered HTTP 500",
            "the answer was not readable",
            "the answer was not readable",
            "no such release was found",
            "the release tag is not a version number",
        ];
        assert_eq!(reasons, expected);
        for reason in reasons {
            assert!(
                !reason.contains("secret") && !reason.contains("token"),
                "{reason}"
            );
        }
    }

    #[test]
    fn an_update_error_becomes_the_refusal_of_its_step() {
        let name = "ragflow-claude-mcp-v1.0.0-x86_64-pc-windows-msvc.zip";
        let expected = "e".repeat(64);
        let actual = "a".repeat(64);
        let mismatch = ReleaseError::HashMismatch {
            name: name.to_string(),
            expected: expected.clone(),
            actual: actual.clone(),
        };
        assert_eq!(
            from_update(E::checksum_mismatch(&expected, &actual), name, None),
            mismatch
        );
        assert_eq!(
            from_update(E::archive_verification_rejected("x"), name, None),
            ReleaseError::Install {
                reason: "the downloaded archive was not the expected file".to_string(),
            }
        );
        assert_eq!(
            from_update(
                E::archive_verification_rejected("x"),
                name,
                Some((expected.clone(), actual.clone())),
            ),
            mismatch
        );
        assert_eq!(
            from_update(E::NoSignatures(ArchiveKind::Zip), name, None),
            ReleaseError::BadArchiveSignature {
                name: name.to_string(),
                reason: "it carries no signature".to_string(),
            }
        );
        assert_eq!(
            from_update(E::Signature(boxed("bad signature")), name, None),
            ReleaseError::BadArchiveSignature {
                name: name.to_string(),
                reason: "bad signature".to_string(),
            }
        );
        // Any other failure of the download: the name and the transport reason.
        assert_eq!(
            from_update(E::Transport(boxed("secret body")), name, None),
            ReleaseError::Download {
                name: name.to_string(),
                reason: "the connection failed".to_string(),
            }
        );
    }
}
