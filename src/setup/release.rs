//! Release lookup, verified download and install, ported from mmhmem
//! (`src/setup/release.rs` of that project, Apache-2.0; task 6.3).
//!
//! Spec: `.kiro/specs/agent-setup`, component 10 of `design.md` ("Release
//! assets, signing and trust"), criteria 3.1 and 3.4 to 3.6, 3.8 and 3.9. A
//! thin wrapper around `self_update`'s GitHub backend.
//!
//! # Verification order
//!
//! [`verify_and_fetch`] and [`update_binary`] share one flow (the numbered
//! chain of component 10 of the design):
//!
//! 1. **Keys.** An empty key list is refused before any request
//!    ([`ReleaseError::NoTrustedKeys`]): `self_update` silently skips the
//!    signature check when it gets no keys (`research.md` 1.5 of the spec).
//! 2. **Release.** The release is looked up by tag; it must list the
//!    target's archive, `SHA256SUMS` and `SHA256SUMS.sig`.
//! 3. **Checksum list.** `SHA256SUMS` and `SHA256SUMS.sig` are downloaded
//!    and the detached signature is verified with the same keys (context
//!    `SHA256SUMS`) before anything in the list is trusted; the archive's
//!    entry is read from the verified bytes.
//! 4. **Archive.** `self_update` downloads the archive and checks it against
//!    `SHA256SUMS` (`checksum_from_asset`), then its embedded zipsign
//!    signature (`verifying_keys`, context = the archive's file name). A
//!    pre-extraction gate then re-checks the archive against the entry from
//!    step 3, so a `SHA256SUMS` served differently to `self_update`'s own
//!    request cannot slip through.
//! 5. **Unpack and install.** Only then is the program unpacked (`.zip` for
//!    Windows, `.tar.gz` elsewhere; an archive holds the binary and
//!    `LICENSE` with no top-level folder) and moved to the install path. When
//!    that path is the running program, `self_update` replaces it in place
//!    (`self_replace`, which handles the Windows file-in-use case); on Unix
//!    the mode is set to `0755`.
//!
//! A failure at any step returns before the install path is touched, with a
//! sentence of the table "Error handling" of the design.
//!
//! # Blocking contract
//!
//! Every network function here is **blocking** (`self_update` uses
//! `reqwest::blocking`, which panics on a tokio runtime thread). They are safe
//! to call from plain sync code. When called from inside a tokio runtime they
//! run the work on a dedicated thread and block the caller until it is done;
//! async callers should still wrap the call in `tokio::task::spawn_blocking`
//! so the executor is not held.
//!
//! # Production vs. tests
//!
//! [`ReleaseSource::github`] is the only production source. The base URL
//! override ([`ReleaseSource::with_base_urls`]) exists for the offline tests
//! (`release_fixtures`), the end-to-end job and the `--release-dir` folder
//! ([`crate::setup::release_local::LocalRelease`], served on a loopback port
//! so the same checks run).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use self_update::backends::github::{Update, UpdateBuilder};

use crate::setup::download_line;
use crate::setup::record::{ReleaseTag, Sha256Hex};
use crate::setup::release_error::{ReleaseError, from_update, transport_reason};
use crate::setup::release_sums;
use crate::setup::release_target::Target;

/// The checksum list published with every release.
pub const SUMS_NAME: &str = "SHA256SUMS";
/// The detached signature of [`SUMS_NAME`].
pub const SUMS_SIG_NAME: &str = "SHA256SUMS.sig";
/// The GitHub owner of the project.
pub const GITHUB_OWNER: &str = "norandom";
/// The GitHub repository of the project.
pub const GITHUB_REPO: &str = "ragflow-mcp";
/// Per-request timeout for lookups and downloads.
pub(super) const TIMEOUT: Duration = Duration::from_secs(120);

/// Where releases come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseSource {
    owner: String,
    repo: String,
    api_base: Option<String>,
    web_base: Option<String>,
}

impl ReleaseSource {
    /// The project's GitHub releases (production).
    pub fn github() -> Self {
        Self {
            owner: GITHUB_OWNER.to_string(),
            repo: GITHUB_REPO.to_string(),
            api_base: None,
            web_base: None,
        }
    }

    /// A GitHub-compatible server at other base URLs. **Tests and the CI
    /// harness only**; `api` replaces `https://api.github.com`, `web`
    /// replaces `https://github.com` (used by the `releases/latest`
    /// redirect fallback).
    pub fn with_base_urls(owner: &str, repo: &str, api: &str, web: &str) -> Self {
        Self {
            owner: owner.to_string(),
            repo: repo.to_string(),
            api_base: Some(api.trim_end_matches('/').to_string()),
            web_base: Some(web.trim_end_matches('/').to_string()),
        }
    }

    /// The base URL of the web pages (`https://github.com` unless replaced).
    pub(super) fn web_base(&self) -> &str {
        self.web_base.as_deref().unwrap_or("https://github.com")
    }

    /// The page whose redirect names the newest release
    /// (`https://github.com/<owner>/<repo>/releases/latest`).
    pub(super) fn web_latest_url(&self) -> String {
        format!(
            "{}/{}/{}/releases/latest",
            self.web_base(),
            self.owner,
            self.repo
        )
    }
}

/// A verified program, unpacked into its own temporary folder (deleted when
/// this value is dropped).
#[derive(Debug)]
pub struct VerifiedArchive {
    /// The release tag.
    pub tag: ReleaseTag,
    /// The platform it is for.
    pub target: Target,
    /// The archive's published file name.
    pub archive_name: String,
    /// The archive's SHA-256, as listed in the verified `SHA256SUMS`.
    pub archive_sha256: Sha256Hex,
    /// The unpacked program.
    pub binary: PathBuf,
    /// The unpacked program's SHA-256.
    pub binary_sha256: Sha256Hex,
    _dir: tempfile::TempDir,
}

/// A verified program put in place by [`update_binary`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledBinary {
    /// The release tag.
    pub tag: ReleaseTag,
    /// The archive's SHA-256, as listed in the verified `SHA256SUMS`.
    pub archive_sha256: Sha256Hex,
    /// Where the program now is.
    pub path: PathBuf,
    /// Its SHA-256, re-hashed after the install (to store in the record).
    pub sha256: Sha256Hex,
}

/// Download, verify (see the module docs for the order) and unpack the
/// release `tag` for `target` into a temporary folder. Nothing outside that
/// folder is changed.
pub fn verify_and_fetch(
    source: &ReleaseSource,
    tag: &ReleaseTag,
    target: Target,
    keys: &[[u8; 32]],
) -> Result<VerifiedArchive, ReleaseError> {
    verify_and_fetch_with_progress(source, tag, target, keys, None)
}

/// [`verify_and_fetch`] with a download-progress hook.
pub fn verify_and_fetch_with_progress(
    source: &ReleaseSource,
    tag: &ReleaseTag,
    target: Target,
    keys: &[[u8; 32]],
    progress: Option<download_line::ProgressHook>,
) -> Result<VerifiedArchive, ReleaseError> {
    let keys = checked_keys(keys)?;
    let dir = tempfile::tempdir().map_err(install_io)?;
    let binary = dir.path().join(target.entry_name());
    let done = off_runtime(|| fetch_into(source, tag, target, keys, &binary, progress))?;
    Ok(VerifiedArchive {
        tag: tag.clone(),
        target,
        archive_name: target.archive_name(tag),
        archive_sha256: done.archive_sha256,
        binary,
        binary_sha256: done.binary_sha256,
        _dir: dir,
    })
}

/// Download, verify and install the release `tag` for `target` at
/// `install_path`. Pass the running program's path
/// (`std::env::current_exe()`) to update it in place; any other path is
/// replaced by a rename (tests). On any failure `install_path` is
/// unchanged. `progress`, when given, is called with the download's bytes
/// so far and total (see [`crate::setup::download_line`]).
pub fn update_binary(
    source: &ReleaseSource,
    tag: &ReleaseTag,
    target: Target,
    keys: &[[u8; 32]],
    install_path: &Path,
) -> Result<InstalledBinary, ReleaseError> {
    update_binary_with_progress(source, tag, target, keys, install_path, None)
}

/// [`update_binary`] with a download-progress hook.
pub fn update_binary_with_progress(
    source: &ReleaseSource,
    tag: &ReleaseTag,
    target: Target,
    keys: &[[u8; 32]],
    install_path: &Path,
    progress: Option<download_line::ProgressHook>,
) -> Result<InstalledBinary, ReleaseError> {
    let keys = checked_keys(keys)?;
    let done = off_runtime(|| fetch_into(source, tag, target, keys, install_path, progress))?;
    Ok(InstalledBinary {
        tag: tag.clone(),
        archive_sha256: done.archive_sha256,
        path: install_path.to_path_buf(),
        sha256: done.binary_sha256,
    })
}

/// Whether the installed program still matches the record (criterion 3.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinaryStatus {
    /// Its SHA-256 equals the recorded one.
    Match,
    /// It was changed after the install.
    Mismatch {
        /// The recorded SHA-256.
        expected: Sha256Hex,
        /// The SHA-256 of the file now.
        actual: Sha256Hex,
    },
    /// There is no file at the recorded path.
    Missing,
}

/// Re-hash the program at `installed` and compare it with `recorded`.
/// Errors other than "not found" (for example no permission) are returned.
pub fn status_hash(installed: &Path, recorded: &Sha256Hex) -> std::io::Result<BinaryStatus> {
    let bytes = match fs_err::read(installed) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BinaryStatus::Missing),
        Err(e) => return Err(e),
    };
    let actual = Sha256Hex::of(&bytes);
    Ok(if &actual == recorded {
        BinaryStatus::Match
    } else {
        BinaryStatus::Mismatch {
            expected: recorded.clone(),
            actual,
        }
    })
}

/// Refuse an empty key list: `self_update` would silently skip the
/// signature check (`research.md` 1.5 of the spec).
fn checked_keys(keys: &[[u8; 32]]) -> Result<&[[u8; 32]], ReleaseError> {
    if keys.is_empty() {
        Err(ReleaseError::NoTrustedKeys)
    } else {
        Ok(keys)
    }
}

/// Run blocking network work off any tokio runtime thread (see the module
/// docs). Without a runtime the closure runs on the calling thread.
pub(super) fn off_runtime<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    if tokio::runtime::Handle::try_current().is_err() {
        return work();
    }
    std::thread::scope(|scope| match scope.spawn(work).join() {
        Ok(value) => value,
        Err(panic) => std::panic::resume_unwind(panic),
    })
}

/// The base `self_update` configuration shared by the lookup and the
/// download. Nothing here downloads: only `fetch_into` calls
/// `update_extended`, and only after `checked_keys`.
pub(super) fn configure(source: &ReleaseSource, target: Target) -> UpdateBuilder {
    let mut builder = Update::configure();
    builder
        .repo_owner(&source.owner)
        .repo_name(&source.repo)
        .bin_name("ragflow-claude-mcp")
        .bin_path_in_archive(target.entry_name())
        .target(target.triple())
        .current_version(env!("CARGO_PKG_VERSION"))
        .timeout(TIMEOUT)
        .no_confirm(true)
        .show_output(false)
        .show_download_progress(false);
    if let Some(api) = &source.api_base {
        builder.api_base_url(api);
    }
    builder
}

/// The refusal for a failed request to the release server.
pub(super) fn lookup_error(e: &self_update::Error) -> ReleaseError {
    ReleaseError::Lookup {
        reason: transport_reason(e),
    }
}

fn install_io(e: std::io::Error) -> ReleaseError {
    ReleaseError::Install {
        reason: format!("a file error happened ({})", e.kind()),
    }
}

/// What `fetch_into` verified and installed.
struct Fetched {
    archive_sha256: Sha256Hex,
    binary_sha256: Sha256Hex,
}

/// The download URLs of the checksum list and its signature. The release
/// must also list `archive` (downloaded later by `self_update`).
struct AssetUrls {
    sums: String,
    sig: String,
}

fn asset_urls(release: &self_update::Release, archive: &str) -> Result<AssetUrls, ReleaseError> {
    let url = |name: &str| {
        release
            .assets()
            .iter()
            .find(|a| a.name() == name)
            .map(|a| a.download_url().to_string())
            .ok_or_else(|| ReleaseError::MissingAsset {
                name: name.to_string(),
            })
    };
    url(archive)?;
    Ok(AssetUrls {
        sums: url(SUMS_NAME)?,
        sig: url(SUMS_SIG_NAME)?,
    })
}

/// Steps 2 to 5 of the module docs, installing to `install_path`.
fn fetch_into(
    source: &ReleaseSource,
    tag: &ReleaseTag,
    target: Target,
    keys: &[[u8; 32]],
    install_path: &Path,
    progress: Option<download_line::ProgressHook>,
) -> Result<Fetched, ReleaseError> {
    // Checked again here, next to the only `update_extended` call.
    let keys = checked_keys(keys)?;
    let archive = target.archive_name(tag);
    let release = configure(source, target)
        .build()
        .and_then(|u| u.get_release_version(tag.as_str()))
        .map_err(|e| lookup_error(&e))?;
    let urls = asset_urls(&release, &archive)?;
    let sums_bytes = release_sums::download_small(&urls.sums, SUMS_NAME, TIMEOUT)?;
    let sig_bytes = release_sums::download_small(&urls.sig, SUMS_SIG_NAME, TIMEOUT)?;
    release_sums::verify_sums_signature(keys, &sums_bytes, &sig_bytes)?;
    let expected = release_sums::sums_entry(&sums_bytes, &archive)?;

    let gate = ArchiveGate::new(&archive, expected.clone());
    let wanted = archive.clone();
    let mut builder = configure(source, target);
    builder
        .release_tag(tag.as_str())
        .bin_install_path(install_path)
        .asset_matcher(move |assets| assets.iter().find(|a| a.name() == wanted).cloned())
        .verifying_keys(keys.to_vec())
        .checksum_from_asset(SUMS_NAME)
        .verify_archive(gate.callback());
    if let Some(progress) = progress {
        builder.progress_callback(move |bytes, total| progress(bytes, total));
    }
    let status = builder
        .build()
        .and_then(|u| u.update_extended())
        .map_err(|e| from_update(e, &archive, gate.mismatch()))?;
    if !status.is_updated() {
        return Err(ReleaseError::Install {
            reason: "the release was not installed".to_string(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::Permissions::from_mode(0o755);
        fs_err::set_permissions(install_path, mode).map_err(install_io)?;
    }
    let binary = fs_err::read(install_path).map_err(install_io)?;
    Ok(Fetched {
        archive_sha256: expected,
        binary_sha256: Sha256Hex::of(&binary),
    })
}

/// The pre-extraction gate (step 4): the archive must have the expected
/// file name and the SHA-256 listed in the *verified* `SHA256SUMS`.
#[derive(Clone)]
struct ArchiveGate {
    name: String,
    expected: Sha256Hex,
    mismatch: Arc<Mutex<Option<(String, String)>>>,
}

impl ArchiveGate {
    fn new(name: &str, expected: Sha256Hex) -> Self {
        Self {
            name: name.to_string(),
            expected,
            mismatch: Arc::new(Mutex::new(None)),
        }
    }

    fn callback(&self) -> impl Fn(&Path) -> self_update::Result<()> + Send + Sync + 'static {
        let gate = self.clone();
        move |path| gate.check(path)
    }

    fn check(&self, path: &Path) -> self_update::Result<()> {
        let reject = self_update::Error::archive_verification_rejected;
        if path.file_name().and_then(|n| n.to_str()) != Some(self.name.as_str()) {
            return Err(reject("unexpected archive name"));
        }
        let actual = Sha256Hex::of(&std::fs::read(path)?);
        if actual == self.expected {
            return Ok(());
        }
        if let Ok(mut slot) = self.mismatch.lock() {
            *slot = Some((self.expected.to_string(), actual.to_string()));
        }
        Err(reject("archive does not match the verified SHA256SUMS"))
    }

    fn mismatch(&self) -> Option<(String, String)> {
        self.mismatch.lock().ok().and_then(|slot| slot.clone())
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use httpmock::prelude::*;

    use super::*;
    use crate::setup::release_fixtures::{
        FakeRelease, TRUSTED, calls, sign_archive, sign_sums, source, tag, zip_archive,
    };
    use crate::setup::release_keys::test_keys::public_key;

    fn trusted() -> Vec<[u8; 32]> {
        vec![public_key(5), public_key(TRUSTED)]
    }

    /// An existing install holding `OLD`.
    fn old_install(dir: &Path) -> PathBuf {
        let path = dir.join("ragflow-claude-mcp-installed");
        std::fs::write(&path, b"OLD").unwrap();
        path
    }

    /// Run `update_binary` against `fake`, expect a refusal, and check the
    /// install path is unchanged.
    fn refused(fake: &FakeRelease, keys: &[[u8; 32]]) -> ReleaseError {
        let server = MockServer::start();
        let _mocks = fake.serve(&server);
        let dir = tempfile::tempdir().unwrap();
        let path = old_install(dir.path());
        let err = update_binary(&source(&server), &fake.tag, fake.target, keys, &path)
            .expect_err("the update must be refused");
        assert_eq!(std::fs::read(&path).unwrap(), b"OLD", "{err}");
        assert!(err.to_string().ends_with("Nothing was changed."), "{err}");
        err
    }

    /// The sentence of the design for an archive without a valid signature
    /// by a built-in key; the reason in parentheses is the check's own.
    fn assert_not_signed(err: ReleaseError, fake: &FakeRelease) {
        let text = err.to_string();
        let name = fake.archive_name();
        assert!(
            matches!(err, ReleaseError::BadArchiveSignature { name: n, .. } if n == name),
            "{text}"
        );
        let head =
            format!("The download {name} is not signed by the ragflow-claude-mcp release key (");
        let rest = text
            .strip_prefix(&head)
            .unwrap_or_else(|| panic!("not the sentence of the design: {text}"));
        assert!(rest.ends_with("). Nothing was changed."), "{text}");
    }

    #[test]
    fn verified_zip_is_unpacked_and_installed() {
        let fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        let server = MockServer::start();
        let _mocks = fake.serve(&server);

        let fetched =
            verify_and_fetch(&source(&server), &fake.tag, fake.target, &trusted()).unwrap();
        assert_eq!(std::fs::read(&fetched.binary).unwrap(), b"NEW");
        assert_eq!(fetched.binary_sha256, Sha256Hex::of(b"NEW"));
        assert_eq!(fetched.archive_sha256, Sha256Hex::of(&fake.archive));
        assert_eq!(fetched.target, Target::WindowsX64);
        assert_eq!(
            fetched.archive_name,
            "ragflow-claude-mcp-v9.9.9-x86_64-pc-windows-msvc.zip"
        );

        let dir = tempfile::tempdir().unwrap();
        let path = old_install(dir.path());
        let installed =
            update_binary(&source(&server), &fake.tag, fake.target, &trusted(), &path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"NEW");
        assert_eq!(installed.sha256, Sha256Hex::of(b"NEW"));
        assert_eq!(installed.archive_sha256, Sha256Hex::of(&fake.archive));
        assert_eq!(installed.path, path);
        assert_eq!(installed.tag.as_str(), "v9.9.9");
    }

    #[test]
    fn verified_tar_gz_is_unpacked_for_a_unix_target() {
        let fake = FakeRelease::good(Target::LinuxX64, b"NEW-LINUX");
        assert_eq!(
            fake.archive_name(),
            "ragflow-claude-mcp-v9.9.9-x86_64-unknown-linux-gnu.tar.gz"
        );
        let server = MockServer::start();
        let _mocks = fake.serve(&server);
        let fetched =
            verify_and_fetch(&source(&server), &fake.tag, fake.target, &trusted()).unwrap();
        assert_eq!(std::fs::read(&fetched.binary).unwrap(), b"NEW-LINUX");
        assert!(fetched.binary.ends_with("ragflow-claude-mcp"));

        // The two macOS archives unpack the same way.
        for (target, triple) in [
            (Target::MacX64, "x86_64-apple-darwin"),
            (Target::MacArm, "aarch64-apple-darwin"),
        ] {
            let fake = FakeRelease::good(target, b"NEW-MAC");
            assert_eq!(
                fake.archive_name(),
                format!("ragflow-claude-mcp-v9.9.9-{triple}.tar.gz")
            );
            let server = MockServer::start();
            let _mocks = fake.serve(&server);
            let fetched =
                verify_and_fetch(&source(&server), &fake.tag, fake.target, &trusted()).unwrap();
            assert_eq!(std::fs::read(&fetched.binary).unwrap(), b"NEW-MAC");
            assert_eq!(fetched.target, target);
        }
    }

    #[test]
    fn works_when_called_inside_a_tokio_runtime() {
        let fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        let server = MockServer::start();
        let _mocks = fake.serve(&server);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let fetched = runtime
            .block_on(async {
                verify_and_fetch(&source(&server), &fake.tag, fake.target, &trusted())
            })
            .unwrap();
        assert_eq!(std::fs::read(&fetched.binary).unwrap(), b"NEW");
    }

    #[test]
    fn the_progress_hook_sees_the_whole_download() {
        let fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        let server = MockServer::start();
        let _mocks = fake.serve(&server);
        // One sample of the hook: bytes so far, total bytes.
        type Sample = (u64, Option<u64>);
        let seen: Arc<Mutex<Vec<Sample>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let hook: download_line::ProgressHook = Arc::new(move |bytes, total| {
            sink.lock().unwrap().push((bytes, total));
        });
        let fetched = verify_and_fetch_with_progress(
            &source(&server),
            &fake.tag,
            fake.target,
            &trusted(),
            Some(hook),
        )
        .unwrap();
        assert_eq!(std::fs::read(&fetched.binary).unwrap(), b"NEW");
        let seen = seen.lock().unwrap().clone();
        let len = fake.archive.len() as u64;
        assert_eq!(seen.last(), Some(&(len, Some(len))), "{seen:?}");
    }

    #[test]
    fn the_progress_hook_drives_the_download_line() {
        let fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        let server = MockServer::start();
        let _mocks = fake.serve(&server);
        let (reporter, sink) = download_line::Reporter::memory("v9.9.9");
        let fetched = verify_and_fetch_with_progress(
            &source(&server),
            &fake.tag,
            fake.target,
            &trusted(),
            reporter.hook(),
        )
        .unwrap();
        reporter.finish();
        let line = String::from_utf8(sink.lock().unwrap().clone()).unwrap();
        assert!(line.contains("\r\x1b[2KDownloading v9.9.9: "), "{line:?}");
        assert!(line.contains("(100%)"), "{line:?}");
        assert_eq!(std::fs::read(&fetched.binary).unwrap(), b"NEW");
    }

    #[test]
    fn empty_key_list_is_refused_before_any_request() {
        let fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        let server = MockServer::start();
        let mocks = fake.serve(&server);
        let dir = tempfile::tempdir().unwrap();
        let path = old_install(dir.path());

        let err = update_binary(&source(&server), &fake.tag, fake.target, &[], &path).unwrap_err();
        assert_eq!(err, ReleaseError::NoTrustedKeys);
        let err = verify_and_fetch(&source(&server), &fake.tag, fake.target, &[]).unwrap_err();
        assert_eq!(err, ReleaseError::NoTrustedKeys);
        assert_eq!(calls(&mocks), 0, "nothing may be requested without keys");
        assert_eq!(std::fs::read(&path).unwrap(), b"OLD");
        assert_eq!(
            err.to_string(),
            "This ragflow-claude-mcp program has no release signing key built in, so it cannot \
             check a download. Nothing was downloaded."
        );
    }

    #[test]
    fn the_embedded_key_list_is_used_as_is() {
        // The list is empty until task 6.4 adds the key of the owner: until
        // then an update is refused before any request.
        let keys = crate::setup::release_keys::trusted_release_keys();
        let fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        let server = MockServer::start();
        let mocks = fake.serve(&server);
        let dir = tempfile::tempdir().unwrap();
        let path = old_install(dir.path());
        let err =
            update_binary(&source(&server), &fake.tag, fake.target, &keys, &path).unwrap_err();
        assert_eq!(std::fs::read(&path).unwrap(), b"OLD", "{err}");
        if keys.is_empty() {
            assert_eq!(err, ReleaseError::NoTrustedKeys);
            assert_eq!(calls(&mocks), 0, "nothing may be requested without keys");
        } else {
            // A release signed by a test key, not by the key of the owner.
            assert_eq!(err, ReleaseError::BadSumsSignature);
        }
    }

    #[test]
    fn unsigned_archive_is_refused() {
        let mut fake = FakeRelease::good(Target::WindowsX64, b"EVIL");
        fake.archive = zip_archive("ragflow-claude-mcp.exe", b"EVIL");
        fake.resign_sums(&fake.archive.clone());
        assert_not_signed(refused(&fake, &trusted()), &fake);
    }

    #[test]
    fn archive_signed_by_an_unknown_key_is_refused() {
        let mut fake = FakeRelease::good(Target::WindowsX64, b"EVIL");
        let name = fake.archive_name();
        fake.archive = sign_archive(
            fake.target,
            &zip_archive("ragflow-claude-mcp.exe", b"EVIL"),
            &name,
            9,
        );
        fake.resign_sums(&fake.archive.clone());
        assert_not_signed(refused(&fake, &trusted()), &fake);
    }

    #[test]
    fn archive_signed_under_another_name_is_refused() {
        let mut fake = FakeRelease::good(Target::WindowsX64, b"EVIL");
        let raw = zip_archive("ragflow-claude-mcp.exe", b"EVIL");
        fake.archive = sign_archive(
            fake.target,
            &raw,
            "ragflow-claude-mcp-v0.0.1-x86_64-pc-windows-msvc.zip",
            1,
        );
        fake.resign_sums(&fake.archive.clone());
        assert_not_signed(refused(&fake, &trusted()), &fake);
    }

    #[test]
    fn sums_signature_with_one_flipped_byte_is_refused() {
        let mut fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        let last = fake.sig.len() - 1;
        fake.sig[last] ^= 0x01;
        let err = refused(&fake, &trusted());
        assert_eq!(err, ReleaseError::BadSumsSignature);
        assert_eq!(
            err.to_string(),
            "SHA256SUMS.sig is not a valid signature of SHA256SUMS by the ragflow-claude-mcp \
             release key, so the checksum list cannot be trusted. Nothing was changed."
        );
    }

    #[test]
    fn sums_signed_by_an_unknown_key_or_changed_after_signing_is_refused() {
        let mut fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        fake.sig = sign_sums(&fake.sums, 9);
        assert_eq!(refused(&fake, &trusted()), ReleaseError::BadSumsSignature);

        let mut fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        fake.sums.extend_from_slice(b"\n");
        assert_eq!(refused(&fake, &trusted()), ReleaseError::BadSumsSignature);

        let mut fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        fake.sig = b"not a signature".to_vec();
        assert_eq!(refused(&fake, &trusted()), ReleaseError::BadSumsSignature);
    }

    #[test]
    fn archive_not_matching_sums_shows_expected_and_actual() {
        let mut fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        fake.resign_sums(b"some other archive");
        let err = refused(&fake, &trusted());
        let expected = Sha256Hex::of(b"some other archive").to_string();
        let actual = Sha256Hex::of(&fake.archive).to_string();
        assert_eq!(
            err,
            ReleaseError::HashMismatch {
                name: fake.archive_name(),
                expected: expected.clone(),
                actual: actual.clone(),
            }
        );
        assert_eq!(
            err.to_string(),
            format!(
                "The download {} does not match SHA256SUMS: expected SHA-256 {expected}, got \
                 {actual}. Nothing was changed.",
                fake.archive_name()
            )
        );
    }

    #[test]
    fn sums_without_an_entry_for_the_archive_is_refused() {
        let mut fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        fake.sums = format!("{}  other.zip\n", "a".repeat(64)).into_bytes();
        fake.sig = sign_sums(&fake.sums, TRUSTED);
        let err = refused(&fake, &trusted());
        assert_eq!(
            err,
            ReleaseError::NoSumsEntry {
                name: fake.archive_name(),
            }
        );
        assert_eq!(
            err.to_string(),
            format!(
                "SHA256SUMS has no usable checksum for {}. Nothing was changed.",
                fake.archive_name()
            )
        );
    }

    #[test]
    fn missing_assets_are_refused() {
        for name in [
            "SHA256SUMS",
            "SHA256SUMS.sig",
            "ragflow-claude-mcp-v9.9.9-x86_64-pc-windows-msvc.zip",
        ] {
            // Listed, but the server has it not.
            let mut fake = FakeRelease::good(Target::WindowsX64, b"NEW");
            fake.not_found = Some(name);
            let err = refused(&fake, &trusted());
            assert!(
                matches!(&err, ReleaseError::Download { name: n, .. } if n == name),
                "{name}: {err}"
            );
            assert_eq!(
                err.to_string(),
                format!(
                    "Could not download {name}: it was not found (HTTP 404). Nothing was changed."
                )
            );

            // Not listed in the release at all.
            let mut fake = FakeRelease::good(Target::WindowsX64, b"NEW");
            fake.unlisted = Some(name);
            let err = refused(&fake, &trusted());
            assert_eq!(err, ReleaseError::MissingAsset { name: name.into() });
            assert_eq!(
                err.to_string(),
                format!(
                    "The release has no file named {name}, so it cannot be checked. Nothing was \
                     changed."
                )
            );
        }
    }

    #[test]
    fn unknown_release_tag_is_a_lookup_error() {
        let fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        let server = MockServer::start();
        let _mocks = fake.serve(&server);
        let dir = tempfile::tempdir().unwrap();
        let path = old_install(dir.path());
        let err = update_binary(
            &source(&server),
            &tag("v1.0.0"),
            fake.target,
            &trusted(),
            &path,
        )
        .unwrap_err();
        assert!(matches!(err, ReleaseError::Lookup { .. }), "{err}");
        assert_eq!(
            err.to_string(),
            "Could not look up the ragflow-claude-mcp release: it was not found (HTTP 404). \
             Nothing was changed."
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"OLD");
    }

    #[test]
    fn status_hash_reports_match_mismatch_and_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ragflow-claude-mcp.exe");
        std::fs::write(&path, b"NEW").unwrap();
        let recorded = Sha256Hex::of(b"NEW");
        assert_eq!(status_hash(&path, &recorded).unwrap(), BinaryStatus::Match);

        std::fs::write(&path, b"CHANGED").unwrap();
        assert_eq!(
            status_hash(&path, &recorded).unwrap(),
            BinaryStatus::Mismatch {
                expected: recorded.clone(),
                actual: Sha256Hex::of(b"CHANGED"),
            }
        );
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            status_hash(&path, &recorded).unwrap(),
            BinaryStatus::Missing
        );
    }

    #[test]
    fn archive_gate_refuses_a_file_not_matching_the_verified_sums() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.zip");
        std::fs::write(&path, b"bytes").unwrap();
        assert!(
            ArchiveGate::new("a.zip", Sha256Hex::of(b"bytes"))
                .check(&path)
                .is_ok()
        );
        assert!(
            ArchiveGate::new("b.zip", Sha256Hex::of(b"bytes"))
                .check(&path)
                .is_err()
        );
        let gate = ArchiveGate::new("a.zip", Sha256Hex::of(b"other"));
        assert!(gate.check(&path).is_err());
        let (expected, actual) = gate.mismatch().unwrap();
        assert_eq!(expected, Sha256Hex::of(b"other").to_string());
        assert_eq!(actual, Sha256Hex::of(b"bytes").to_string());
    }

    #[test]
    fn the_production_source_is_the_github_repository() {
        let source = ReleaseSource::github();
        assert_eq!(source.owner, "norandom");
        assert_eq!(source.repo, "ragflow-mcp");
        assert!(source.api_base.is_none());
        assert_eq!(source.web_base(), "https://github.com");
        let other =
            ReleaseSource::with_base_urls("o", "r", "http://127.0.0.1:1/", "http://127.0.0.1:1/");
        assert_eq!(other.web_base(), "http://127.0.0.1:1");
        assert_eq!(other.api_base.as_deref(), Some("http://127.0.0.1:1"));
    }
}
