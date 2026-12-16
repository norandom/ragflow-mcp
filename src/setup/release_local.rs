//! `ragflow-claude-mcp setup --release-dir <dir>` (maintainers and the tests
//! only; not in the user docs): release assets in a local folder, served to
//! the normal release code on a loopback port, ported from mmhmem
//! (`src/setup/release_local.rs` of that project, Apache-2.0; task 6.3).
//!
//! Spec: `.kiro/specs/agent-setup`, component 10 of `design.md`:
//! `--release-dir <dir>` serves a folder on `127.0.0.1` with the routes of
//! the GitHub API, for the tests and the end-to-end job.
//!
//! **Why a loopback server and not a separate file reader.** The update and
//! lookup path is `self_update`'s GitHub backend plus this crate's checks
//! (signed `SHA256SUMS`, the archive's embedded signature, the
//! pre-extraction gate, the in-place replace). Reading the folder directly
//! would need a second copy of that security-relevant flow. Serving the
//! folder as a minimal GitHub-compatible API on `127.0.0.1` lets
//! [`ReleaseSource::with_base_urls`] run exactly the production checks, with
//! the same trusted keys: with no release key built in, an update from a
//! folder is refused just like one from GitHub.
//!
//! The folder holds what a release publishes:
//! `ragflow-claude-mcp-<tag>-<target>.<ext>` archives, `SHA256SUMS` and
//! `SHA256SUMS.sig`. Every file directly in the folder is listed as an asset
//! of every tag found in the archive names; `latest` is the highest tag.
//! Only `GET` of those routes is answered, only plain file names are served,
//! and the server stops when the [`LocalRelease`] is dropped.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use crate::setup::record::ReleaseTag;
use crate::setup::release::{GITHUB_OWNER, GITHUB_REPO, ReleaseSource};
use crate::setup::release_target::Target;

/// A release folder served on a loopback port.
#[derive(Debug)]
pub struct LocalRelease {
    source: ReleaseSource,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl LocalRelease {
    /// Serves `dir` until the value is dropped.
    pub fn serve(dir: &Path) -> std::io::Result<Self> {
        if !dir.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "the release folder does not exist",
            ));
        }
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let base = format!("http://{addr}");
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let folder = dir.to_path_buf();
        let served = base.clone();
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if flag.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(stream) = stream {
                    let _ = answer(stream, &folder, &served);
                }
            }
        });
        Ok(Self {
            source: ReleaseSource::with_base_urls(GITHUB_OWNER, GITHUB_REPO, &base, &base),
            addr,
            stop,
            thread: Some(thread),
        })
    }

    /// The source that reads this folder.
    pub fn source(&self) -> &ReleaseSource {
        &self.source
    }
}

impl Drop for LocalRelease {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop so it sees the flag.
        let _ = TcpStream::connect(self.addr);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// One HTTP response.
struct Reply {
    status: &'static str,
    kind: &'static str,
    body: Vec<u8>,
}

impl Reply {
    fn not_found() -> Self {
        Self {
            status: "404 Not Found",
            kind: "text/plain",
            body: b"not found".to_vec(),
        }
    }
}

fn answer(stream: TcpStream, dir: &Path, base: &str) -> std::io::Result<()> {
    stream.set_read_timeout(Some(std::time::Duration::from_secs(10)))?;
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
    }
    let mut parts = line.split_whitespace();
    let reply = match (parts.next(), parts.next()) {
        (Some("GET"), Some(target)) => route(dir, base, target.split('?').next().unwrap_or("")),
        _ => Reply::not_found(),
    };
    let mut out = &stream;
    write!(
        out,
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.status,
        reply.kind,
        reply.body.len()
    )?;
    out.write_all(&reply.body)?;
    out.flush()
}

fn route(dir: &Path, base: &str, path: &str) -> Reply {
    if let Some(name) = path.strip_prefix("/assets/") {
        return asset(dir, name);
    }
    let prefix = format!("/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases/");
    let Some(rest) = path.strip_prefix(&prefix) else {
        return Reply::not_found();
    };
    let tags = tags(dir);
    let tag = match rest.strip_prefix("tags/") {
        Some(wanted) => tags.into_iter().find(|t| t.as_str() == wanted),
        None if rest == "latest" => tags.into_iter().max_by_key(version),
        None => None,
    };
    match tag {
        Some(tag) => Reply {
            status: "200 OK",
            kind: "application/json",
            body: release_json(dir, base, &tag).to_string().into_bytes(),
        },
        None => Reply::not_found(),
    }
}

/// A plain file directly in `dir`, by name.
fn asset(dir: &Path, name: &str) -> Reply {
    let plain = !name.is_empty() && !name.contains(['/', '\\', ':']) && name != "." && name != "..";
    match plain.then(|| std::fs::read(dir.join(name))) {
        Some(Ok(body)) => Reply {
            status: "200 OK",
            kind: "application/octet-stream",
            body,
        },
        _ => Reply::not_found(),
    }
}

fn files(dir: &Path) -> Vec<String> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = read
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// The tags named by the archives in `dir`.
fn tags(dir: &Path) -> Vec<ReleaseTag> {
    let mut tags: Vec<ReleaseTag> = Vec::new();
    for name in files(dir) {
        let found = Target::ALL.iter().find_map(|t| {
            let tail = format!("-{}.{}", t.triple(), t.extension());
            name.strip_prefix("ragflow-claude-mcp-")?
                .strip_suffix(&tail)
                .map(str::to_owned)
        });
        if let Some(tag) = found.and_then(|t| ReleaseTag::try_from(t).ok())
            && !tags.contains(&tag)
        {
            tags.push(tag);
        }
    }
    tags
}

fn version(tag: &ReleaseTag) -> (u64, u64, u64) {
    let mut parts = tag
        .as_str()
        .trim_start_matches('v')
        .split('.')
        .map(|p| p.parse::<u64>().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    (next(), next(), next())
}

fn release_json(dir: &Path, base: &str, tag: &ReleaseTag) -> serde_json::Value {
    let assets: Vec<serde_json::Value> = files(dir)
        .into_iter()
        .map(|name| serde_json::json!({"name": name, "url": format!("{base}/assets/{name}")}))
        .collect();
    serde_json::json!({
        "tag_name": tag.as_str(), "name": tag.as_str(),
        "created_at": "2026-01-01T00:00:00Z", "body": "", "assets": assets
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use crate::setup::release::{SUMS_NAME, SUMS_SIG_NAME, update_binary};
    use crate::setup::release_error::ReleaseError;
    use crate::setup::release_fixtures::{FakeRelease, TRUSTED, tag};
    use crate::setup::release_keys::test_keys::public_key;
    use crate::setup::release_latest::latest_release;

    fn trusted() -> Vec<[u8; 32]> {
        vec![public_key(5), public_key(TRUSTED)]
    }

    /// A folder holding `fake` as a release, and an install holding `OLD`
    /// next to it (it is served as an asset too, as any file of the folder).
    fn folder(fake: &FakeRelease) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(fake.archive_name()), &fake.archive).unwrap();
        std::fs::write(dir.path().join(SUMS_NAME), &fake.sums).unwrap();
        std::fs::write(dir.path().join(SUMS_SIG_NAME), &fake.sig).unwrap();
        let path = dir.path().join("ragflow-claude-mcp-installed");
        std::fs::write(&path, b"OLD").unwrap();
        (dir, path)
    }

    #[test]
    fn a_local_release_folder_is_served_to_the_same_checks() {
        let fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        let (dir, path) = folder(&fake);
        let local = LocalRelease::serve(dir.path()).unwrap();
        assert!(local.addr.ip().is_loopback());
        let latest = latest_release(local.source(), Target::WindowsX64).unwrap();
        assert_eq!(latest.tag, fake.tag);
        // Every file of the folder is an asset of the release.
        assert_eq!(latest.assets.len(), 4, "{:?}", latest.assets);
        let done =
            update_binary(local.source(), &fake.tag, fake.target, &trusted(), &path).unwrap();
        assert_eq!(done.path, path);
        assert_eq!(std::fs::read(&done.path).unwrap(), b"NEW");
        let err = update_binary(
            local.source(),
            &tag("v1.0.0"),
            fake.target,
            &trusted(),
            &path,
        )
        .expect_err("an unknown tag is a lookup error");
        assert!(matches!(err, ReleaseError::Lookup { .. }), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), b"NEW", "{err}");
        assert!(LocalRelease::serve(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn a_tampered_folder_release_is_refused_and_the_binary_stays() {
        // The same gate as for GitHub: the archive does not match its signed
        // entry, so nothing is installed from the folder.
        let mut fake = FakeRelease::good(Target::WindowsX64, b"EVIL");
        fake.resign_sums(b"some other archive");
        let (dir, path) = folder(&fake);
        let local = LocalRelease::serve(dir.path()).unwrap();
        let err = update_binary(local.source(), &fake.tag, fake.target, &trusted(), &path)
            .expect_err("a tampered archive is refused");
        assert!(matches!(err, ReleaseError::HashMismatch { .. }), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), b"OLD", "{err}");
    }

    #[test]
    fn a_folder_release_is_refused_without_a_built_in_key() {
        // While no key is built in (the list is empty until task 6.4), an
        // update from a folder is refused like one from GitHub.
        let keys = crate::setup::release_keys::trusted_release_keys();
        let fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        let (dir, path) = folder(&fake);
        let local = LocalRelease::serve(dir.path()).unwrap();
        let err = update_binary(local.source(), &fake.tag, fake.target, &keys, &path).unwrap_err();
        assert_eq!(std::fs::read(&path).unwrap(), b"OLD", "{err}");
        if keys.is_empty() {
            assert_eq!(err, ReleaseError::NoTrustedKeys);
        } else {
            // A release signed by a test key, not by the key of the owner.
            assert_eq!(err, ReleaseError::BadSumsSignature);
        }
    }

    #[test]
    fn only_plain_file_names_of_the_folder_are_served() {
        let fake = FakeRelease::good(Target::WindowsX64, b"NEW");
        let (dir, _path) = folder(&fake);
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        assert_eq!(tags(dir.path()), vec![fake.tag.clone()]);
        assert_eq!(version(&fake.tag), (9, 9, 9));

        let ok = asset(dir.path(), SUMS_NAME);
        assert_eq!((ok.status, ok.kind), ("200 OK", "application/octet-stream"));
        assert_eq!(ok.body, fake.sums);
        for name in [
            "",
            ".",
            "..",
            "../SHA256SUMS",
            "..\\SHA256SUMS",
            "sub/SHA256SUMS",
            "C:SHA256SUMS",
            "missing.txt",
            "sub",
        ] {
            let reply = asset(dir.path(), name);
            assert_eq!(reply.status, "404 Not Found", "{name:?}");
        }

        let base = format!("/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases/");
        let page = route(
            dir.path(),
            "http://127.0.0.1",
            &format!("{base}tags/v1.0.0"),
        );
        assert_eq!(
            page.status, "404 Not Found",
            "a tag that is not in the folder"
        );
        let page = route(
            dir.path(),
            "http://127.0.0.1",
            "/repos/someone/else/releases/latest",
        );
        assert_eq!(page.status, "404 Not Found", "another repository");
        for path in [format!("{base}latest"), format!("{base}tags/v9.9.9")] {
            let page = route(dir.path(), "http://127.0.0.1", &path);
            assert_eq!(
                (page.status, page.kind),
                ("200 OK", "application/json"),
                "{path}"
            );
            let json: serde_json::Value = serde_json::from_slice(&page.body).unwrap();
            assert_eq!(json["tag_name"], "v9.9.9");
            // The three files of the release and the install; not the folder.
            let names: Vec<&str> = json["assets"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a["name"].as_str().unwrap())
                .collect();
            // Sorted by name: the two small files, the install, the archive.
            assert_eq!(
                names,
                [
                    "SHA256SUMS",
                    "SHA256SUMS.sig",
                    "ragflow-claude-mcp-installed",
                    fake.archive_name().as_str(),
                ]
            );
            assert!(
                json["assets"][0]["url"]
                    .as_str()
                    .unwrap()
                    .starts_with("http://127.0.0.1/assets/")
            );
        }
    }
}
