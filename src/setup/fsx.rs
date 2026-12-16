//! Safe file writes for the installer, ported from mmhmem (`src/setup/fsx.rs`
//! of that project, Apache-2.0; task 2.3): atomic replace, backups and
//! owner-only files.
//!
//! Spec: `.kiro/specs/agent-setup`, criterion 4.3 (every file is written
//! atomically, after a backup of the original was kept) and criterion 10.1
//! (the settings file is for the owner only, from its first byte). Library
//! choices are in `research.md` §4 of the spec.
//!
//! - Every write goes to a temporary file in the target's own folder, is
//!   flushed to disk and then swapped in. An interrupted write leaves the old
//!   file intact.
//! - [`write_atomic`] keeps the replaced file's permissions (criterion 4.1:
//!   only the installer's entry changes). Unix copies the mode onto the
//!   temporary file before writing; Windows swaps with `ReplaceFileW`, which
//!   keeps the replaced file's ACL, owner, attributes and creation time.
//! - Owner-only files are private from the first byte: Unix creates them with
//!   mode `0600`; Windows creates them through `CreateFileW` with the current
//!   user as owner and a protected DACL granting only that user access.
//! - Backups are byte-identical copies, always created owner-only because a
//!   config file may hold a secret.
//!
//! Nothing in this module logs or prints file contents.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

/// How many name variants [`backup`] tries before giving up.
const MAX_BACKUP_VARIANTS: u32 = 1000;

/// A write, a backup or a file for the owner only that could not be made.
///
/// The text names the file in single quotes, then the reason. Where the system
/// gave an error, it is kept as the source, so that the chain can be printed.
#[derive(Debug, thiserror::Error)]
pub enum FsError {
    /// A folder that had to exist could not be created: the folder of the file
    /// to write, or the folder of the backups.
    #[error("Could not create the folder '{path}': {source}")]
    CreateFolder {
        /// The folder.
        path: PathBuf,
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// The temporary file of the file to write could not be created in its
    /// folder.
    #[error("Could not create a temporary file for '{path}': {source}")]
    CreateTemporary {
        /// The file to write.
        path: PathBuf,
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// The permissions of an existing file could not be copied onto its
    /// temporary file.
    #[error("Could not copy the permissions of '{path}': {source}")]
    CopyPermissions {
        /// The file whose permissions were to be kept.
        path: PathBuf,
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// Bytes could not be written, or flushed to disk: to the temporary file
    /// of the file to write, or to the backup.
    #[error("Could not write '{path}': {source}")]
    Write {
        /// The file to write, or the backup file.
        path: PathBuf,
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// The temporary file could not be swapped in place of the file to write.
    #[error("Could not replace '{path}': {source}")]
    Replace {
        /// The file that keeps its old content.
        path: PathBuf,
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// The file to back up could not be read.
    #[error("Could not read the file to back up '{path}': {source}")]
    Read {
        /// The file.
        path: PathBuf,
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// The file to back up has no file name, so the backup could not be named.
    #[error("Could not back up '{path}': it has no file name")]
    NoFileName {
        /// The file.
        path: PathBuf,
    },
    /// A backup file could not be created.
    #[error("Could not create the backup '{path}': {source}")]
    CreateBackup {
        /// The backup file.
        path: PathBuf,
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// Every numbered name of the backup was taken already.
    #[error("Could not back up '{name}' in '{dir}': too many backups of that name")]
    TooManyBackups {
        /// The name of the file to back up.
        name: String,
        /// The folder of the backups.
        dir: PathBuf,
    },
}

/// Atomically replace `path` with `bytes`, keeping its permissions.
///
/// Missing parent folders are created. When `path` exists, its permissions
/// survive (Unix mode; Windows ACL, owner and attributes). A new file gets
/// the defaults: on Windows the folder's inherited ACL, on Unix mode `0600`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), FsError> {
    let temp = stage(path, bytes, false)?;
    let swapped = imp::replace_preserving(temp.into_temp_path(), path);
    finish(swapped, path)
}

/// Atomically replace `path` with `bytes` in a file that only the current
/// user can access (the settings file, criterion 10.1).
///
/// The temporary file is created private before any byte is written, so the
/// secret is never readable by others. Existing broader permissions on `path`
/// are deliberately not kept.
pub fn write_owner_only(path: &Path, bytes: &[u8]) -> Result<(), FsError> {
    let temp = stage(path, bytes, true)?;
    finish(temp.persist(path).map(drop).map_err(|err| err.error), path)
}

/// Copy `source` byte-for-byte into `backup_dir` and return the backup path.
///
/// Returns `Ok(None)` when `source` does not exist (nothing to back up).
/// The backup keeps the source file name; when that name is already taken in
/// `backup_dir`, a numbered prefix (`1-name`, `2-name`, …) is used instead, so
/// an earlier backup is never overwritten. The backup file is owner-only.
pub fn backup(source: &Path, backup_dir: &Path) -> Result<Option<PathBuf>, FsError> {
    let bytes = match fs_err::read(source) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(FsError::Read {
                path: source.to_path_buf(),
                source: err,
            });
        }
    };
    let name = source.file_name().ok_or_else(|| FsError::NoFileName {
        path: source.to_path_buf(),
    })?;
    fs_err::create_dir_all(backup_dir).map_err(|err| FsError::CreateFolder {
        path: backup_dir.to_path_buf(),
        source: err,
    })?;
    let (target, mut file) = create_backup_file(backup_dir, &name.to_string_lossy())?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(|err| FsError::Write {
            path: target.clone(),
            source: err,
        })?;
    Ok(Some(target))
}

/// Create a new owner-only file at `path`; fails if `path` already exists.
///
/// Unix: `open(O_CREAT | O_EXCL, 0600)`. Windows: `CreateFileW(CREATE_NEW)`
/// with the current user as owner and a protected DACL granting
/// `FILE_ALL_ACCESS` to that user only.
pub fn create_owner_only(path: &Path) -> io::Result<File> {
    imp::create_owner_only(path)
}

/// Write `bytes` to a durable temporary file next to `path`, not yet swapped.
fn stage(path: &Path, bytes: &[u8], owner_only: bool) -> Result<NamedTempFile, FsError> {
    let dir = parent_dir(path);
    fs_err::create_dir_all(dir).map_err(|err| FsError::CreateFolder {
        path: dir.to_path_buf(),
        source: err,
    })?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(".ragflow-claude-mcp-").suffix(".tmp");
    let created = if owner_only {
        builder.make_in(dir, create_owner_only)
    } else {
        builder.tempfile_in(dir)
    };
    let mut temp = created.map_err(|err| FsError::CreateTemporary {
        path: path.to_path_buf(),
        source: err,
    })?;
    if !owner_only {
        imp::copy_mode(path, temp.as_file()).map_err(|err| FsError::CopyPermissions {
            path: path.to_path_buf(),
            source: err,
        })?;
    }
    temp.write_all(bytes)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|err| FsError::Write {
            path: path.to_path_buf(),
            source: err,
        })?;
    Ok(temp)
}

/// Report a swap result with the path, then make the swap durable.
fn finish(swapped: io::Result<()>, path: &Path) -> Result<(), FsError> {
    swapped.map_err(|err| FsError::Replace {
        path: path.to_path_buf(),
        source: err,
    })?;
    imp::sync_dir(parent_dir(path));
    Ok(())
}

/// The folder that holds `path` (the current folder for a bare file name).
fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// Create a fresh owner-only backup file named after `name` in `dir`.
fn create_backup_file(dir: &Path, name: &str) -> Result<(PathBuf, File), FsError> {
    for n in 0..MAX_BACKUP_VARIANTS {
        let candidate = if n == 0 {
            dir.join(name)
        } else {
            dir.join(format!("{n}-{name}"))
        };
        match create_owner_only(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(FsError::CreateBackup {
                    path: candidate,
                    source: err,
                });
            }
        }
    }
    Err(FsError::TooManyBackups {
        name: name.to_string(),
        dir: dir.to_path_buf(),
    })
}

/// What differs between Unix and Windows.
#[cfg(unix)]
mod imp {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;

    use tempfile::TempPath;

    pub(super) fn create_owner_only(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
    }

    /// Give the temporary file the mode of an existing `target`.
    pub(super) fn copy_mode(target: &Path, temp: &File) -> io::Result<()> {
        match std::fs::metadata(target) {
            Ok(meta) => temp.set_permissions(meta.permissions()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }

    /// Rename over `path`; the mode was already copied by `copy_mode`.
    pub(super) fn replace_preserving(temp: TempPath, path: &Path) -> io::Result<()> {
        temp.persist(path).map_err(|err| err.error)
    }

    /// Make the rename durable; best effort, the rename already happened.
    pub(super) fn sync_dir(dir: &Path) {
        if let Ok(handle) = File::open(dir) {
            let _ = handle.sync_all();
        }
    }
}

/// What differs between Unix and Windows.
#[cfg(windows)]
mod imp {
    use std::ffi::{OsStr, c_void};
    use std::fs::File;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;
    use std::ptr;

    use tempfile::TempPath;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, GENERIC_READ, GENERIC_WRITE, HANDLE,
        INVALID_HANDLE_VALUE, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// Memory returned by a Win32 call that must be released with `LocalFree`.
    struct LocalBox(*mut c_void);

    impl Drop for LocalBox {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the pointer came from a Win32 allocator documented to
                // be freed with LocalFree and is freed exactly once here.
                unsafe { LocalFree(self.0) };
            }
        }
    }

    /// A kernel handle closed on drop.
    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            // SAFETY: the handle is valid and owned by this value only.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// The `TOKEN_USER` of the current process, with the user SID inside.
    pub(super) struct CurrentUser {
        // u64 storage keeps the TOKEN_USER (which holds a pointer) aligned.
        buf: Vec<u64>,
    }

    impl CurrentUser {
        pub(super) fn query() -> io::Result<Self> {
            let mut raw: HANDLE = ptr::null_mut();
            // SAFETY: GetCurrentProcess returns a pseudo handle; `raw` is a
            // valid out pointer.
            if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let token = OwnedHandle(raw);
            let mut len = 0u32;
            // SAFETY: a size query with a null buffer; it fails by design
            // and only writes the needed length into `len`.
            unsafe { GetTokenInformation(token.0, TokenUser, ptr::null_mut(), 0, &mut len) };
            let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
            let size = u32::try_from(buf.len() * 8).map_err(io::Error::other)?;
            // SAFETY: `buf` is writable for `size` bytes and 8-byte aligned.
            let ok = unsafe {
                GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr().cast(), size, &mut len)
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { buf })
        }

        /// The user SID; valid while `self` lives.
        pub(super) fn sid(&self) -> PSID {
            // SAFETY: GetTokenInformation(TokenUser) filled `buf` with an
            // aligned TOKEN_USER whose SID points into the same buffer.
            unsafe { (*self.buf.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        }

        /// The user SID in `S-1-5-…` form.
        pub(super) fn sid_string(&self) -> io::Result<String> {
            // SAFETY: `sid()` points into `self.buf`, which outlives the call.
            unsafe { sid_to_string(self.sid()) }
        }
    }

    /// Format a SID as `S-1-5-…`.
    ///
    /// # Safety
    ///
    /// `sid` must point to a valid SID for the duration of the call.
    pub(super) unsafe fn sid_to_string(sid: PSID) -> io::Result<String> {
        let mut wide = ptr::null_mut();
        // SAFETY: `sid` is valid (caller contract); `wide` receives a
        // LocalAlloc'd, NUL-terminated string freed by `LocalBox`.
        if unsafe { ConvertSidToStringSidW(sid, &mut wide) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let owned = LocalBox(wide.cast());
        let mut len = 0;
        // SAFETY: the string is NUL-terminated, so every read up to and
        // including the terminator is in bounds.
        while unsafe { *wide.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` u16s before the terminator are initialized.
        let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(wide, len) });
        drop(owned);
        Ok(text)
    }

    fn wide(text: &OsStr) -> Vec<u16> {
        text.encode_wide().chain(Some(0)).collect()
    }

    pub(super) fn create_owner_only(path: &Path) -> io::Result<File> {
        let user = CurrentUser::query()?;
        // Owner = current user (an elevated session would otherwise make
        // Administrators the owner); protected DACL (P: no inherited ACEs)
        // with one ACE: file-all-access for the current user.
        let sid = user.sid_string()?;
        let sddl = wide(OsStr::new(&format!("O:{sid}D:P(A;;FA;;;{sid})")));
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: `sddl` is NUL-terminated; `descriptor` receives a
        // LocalAlloc'd descriptor freed by `LocalBox`.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let _descriptor = LocalBox(descriptor);
        let attributes = SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).map_err(io::Error::other)?,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let name = wide(path.as_os_str());
        // Share delete so `tempfile` can rename and remove the open file.
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        // SAFETY: `name` is NUL-terminated; `attributes` and the descriptor
        // it points to outlive the call.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                share,
                &attributes,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `handle` is a valid, newly opened file handle that nothing
        // else owns; `File` takes ownership and closes it.
        Ok(unsafe { File::from_raw_handle(handle) })
    }

    /// The ACL is kept by `replace_preserving`, not on the temporary file.
    pub(super) fn copy_mode(_target: &Path, _temp: &File) -> io::Result<()> {
        Ok(())
    }

    /// Swap `temp` in with `ReplaceFileW`, which keeps the replaced file's
    /// ACL, owner, attributes and creation time. When `path` does not exist
    /// yet, fall back to a plain rename (`MoveFileExW`). On failure the target
    /// is untouched and dropping `temp` removes the temporary file.
    pub(super) fn replace_preserving(temp: TempPath, path: &Path) -> io::Result<()> {
        let target = wide(path.as_os_str());
        let source = wide(temp.as_os_str());
        // SAFETY: both names are NUL-terminated; the optional pointers are
        // null as documented. `TempPath` holds only the name, so the
        // temporary file's handle is already closed.
        let ok = unsafe {
            ReplaceFileW(
                target.as_ptr(),
                source.as_ptr(),
                ptr::null(),
                REPLACEFILE_IGNORE_MERGE_ERRORS,
                ptr::null(),
                ptr::null(),
            )
        };
        if ok != 0 {
            // The temporary name no longer exists; nothing to clean up.
            drop(temp.keep());
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) {
            return temp.persist(path).map_err(|err| err.error);
        }
        Err(err)
    }

    /// Windows has no folder fsync; `MoveFileExW` already replaced the file.
    pub(super) fn sync_dir(_dir: &Path) {}
}

/// Tests of the module: atomic replace, interrupted writes, byte-identical
/// backups and owner-only files read back per OS.
///
/// The module and the helper `windows::assert_current_user_only` are visible
/// in the crate because the tests of other modules read a private file back
/// too.
#[cfg(test)]
pub(crate) mod tests {
    use std::error::Error;

    use super::*;

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn write_atomic_writes_exact_bytes_and_creates_parents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a").join("b").join("config.toml");
        let bytes = b"x = 1\r\n\0\xff tail";
        write_atomic(&path, bytes).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn write_atomic_replaces_existing_file_without_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, b"old old old old").unwrap();
        write_atomic(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(names_in(dir.path()), vec!["settings.json"]);
    }

    #[test]
    fn interrupted_write_before_rename_leaves_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, b"original").unwrap();
        for owner_only in [false, true] {
            let staged = stage(&path, b"half-written replacement", owner_only).unwrap();
            // Simulated crash: the temp file exists but is never renamed.
            assert_eq!(std::fs::read(&path).unwrap(), b"original");
            drop(staged);
            assert_eq!(std::fs::read(&path).unwrap(), b"original");
            assert_eq!(names_in(dir.path()), vec!["config.toml"]);
        }
    }

    #[test]
    fn failed_rename_leaves_target_and_names_path() {
        let dir = tempfile::tempdir().unwrap();
        // A non-empty folder at the target path makes the rename fail.
        let path = dir.path().join("blocked");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("keep.txt"), b"keep").unwrap();
        let err = write_atomic(&path, b"new").unwrap_err();
        // The text names the file; the error of the system stays in the chain.
        let text = format!("{err}: {}", err.source().unwrap());
        assert!(text.contains("blocked"), "{text}");
        assert_eq!(std::fs::read(path.join("keep.txt")).unwrap(), b"keep");
        assert_eq!(names_in(dir.path()), vec!["blocked"]);
    }

    #[test]
    fn backup_is_byte_identical_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("config.toml");
        let bytes: Vec<u8> = (0..=255u8).cycle().take(70_000).collect();
        std::fs::write(&source, &bytes).unwrap();
        let backups = dir.path().join("backups").join("2026-11-04T09-30-00Z");

        let first = backup(&source, &backups).unwrap().unwrap();
        assert_eq!(first, backups.join("config.toml"));
        assert_eq!(std::fs::read(&first).unwrap(), bytes);

        std::fs::write(&source, b"second").unwrap();
        let second = backup(&source, &backups).unwrap().unwrap();
        assert_eq!(second, backups.join("1-config.toml"));
        assert_eq!(std::fs::read(&second).unwrap(), b"second");
        assert_eq!(std::fs::read(&first).unwrap(), bytes);
    }

    #[test]
    fn backup_of_missing_file_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let backups = dir.path().join("backups");
        let result = backup(&dir.path().join("absent.json"), &backups).unwrap();
        assert!(result.is_none());
        assert!(!backups.exists(), "no backup folder for nothing to back up");
    }

    #[test]
    fn create_owner_only_refuses_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        std::fs::write(&path, b"existing").unwrap();
        let err = create_owner_only(&path).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"existing");
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        fn mode(path: &Path) -> u32 {
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        }

        #[test]
        fn new_owner_only_file_is_0600_before_any_write() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("worker.key");
            let _file = create_owner_only(&path).unwrap();
            assert_eq!(mode(&path), 0o600);
        }

        #[test]
        fn owner_only_write_over_broader_file_is_0600() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("worker.key");
            std::fs::write(&path, b"old").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            write_owner_only(&path, b"secret").unwrap();
            assert_eq!(mode(&path), 0o600);
            assert_eq!(std::fs::read(&path).unwrap(), b"secret");
        }

        #[test]
        fn write_atomic_keeps_existing_mode() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.json");
            std::fs::write(&path, b"old").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            write_atomic(&path, b"new").unwrap();
            assert_eq!(mode(&path), 0o644);
            assert_eq!(std::fs::read(&path).unwrap(), b"new");
        }

        #[test]
        fn backup_is_0600() {
            let dir = tempfile::tempdir().unwrap();
            let source = dir.path().join("config.toml");
            std::fs::write(&source, b"x").unwrap();
            let copy = backup(&source, &dir.path().join("b")).unwrap().unwrap();
            assert_eq!(mode(&copy), 0o600);
        }
    }

    #[cfg(windows)]
    pub(crate) mod windows {
        use super::super::imp::{CurrentUser, sid_to_string};
        use super::*;
        use std::os::windows::io::AsRawHandle;
        use std::process::Command;
        use std::ptr;
        use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
        use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
        use windows_sys::Win32::Security::{
            ACCESS_ALLOWED_ACE, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
            DACL_SECURITY_INFORMATION, GetAce, GetAclInformation, GetSecurityDescriptorControl,
            OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED,
        };
        use windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;

        const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
        const EVERYONE: &str = "S-1-1-0";

        #[derive(Debug, PartialEq)]
        struct Ace {
            sid: String,
            kind: u8,
            flags: u8,
            mask: u32,
        }

        #[derive(Debug, PartialEq)]
        struct Security {
            owner: String,
            protected: bool,
            aces: Vec<Ace>,
        }

        /// Frees the descriptor from GetSecurityInfo, also when an assert fails.
        struct Descriptor(PSECURITY_DESCRIPTOR);

        impl Drop for Descriptor {
            fn drop(&mut self) {
                // SAFETY: the descriptor came from GetSecurityInfo; freed once.
                unsafe { LocalFree(self.0) };
            }
        }

        /// Read the file's owner and DACL back from the file system.
        fn read_security(path: &Path) -> Security {
            let file = File::open(path).unwrap();
            let (mut owner, mut dacl): (PSID, *mut ACL) = (ptr::null_mut(), ptr::null_mut());
            let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
            // SAFETY: valid file handle; out pointers are valid; `owner` and
            // `dacl` point into `sd`, which `Descriptor` frees after use.
            let status = unsafe {
                GetSecurityInfo(
                    file.as_raw_handle(),
                    SE_FILE_OBJECT,
                    OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                    &mut owner,
                    ptr::null_mut(),
                    &mut dacl,
                    ptr::null_mut(),
                    &mut sd,
                )
            };
            assert_eq!(status, ERROR_SUCCESS);
            let sd = Descriptor(sd);
            assert!(!dacl.is_null(), "file has a NULL DACL (everyone allowed)");
            let (mut control, mut revision) = (0u16, 0u32);
            // SAFETY: `sd.0` is a valid descriptor from GetSecurityInfo.
            let ok = unsafe { GetSecurityDescriptorControl(sd.0, &mut control, &mut revision) };
            assert_ne!(ok, 0);
            let mut info = ACL_SIZE_INFORMATION {
                AceCount: 0,
                AclBytesInUse: 0,
                AclBytesFree: 0,
            };
            let size = size_of::<ACL_SIZE_INFORMATION>() as u32;
            // SAFETY: `dacl` is valid; `info` is writable for `size` bytes.
            let ok = unsafe {
                GetAclInformation(
                    dacl,
                    ptr::from_mut(&mut info).cast(),
                    size,
                    AclSizeInformation,
                )
            };
            assert_ne!(ok, 0);
            Security {
                // SAFETY: `owner` points into the live descriptor `sd`.
                owner: unsafe { sid_to_string(owner) }.unwrap(),
                protected: control & SE_DACL_PROTECTED != 0,
                aces: (0..info.AceCount).map(|i| read_ace(dacl, i)).collect(),
            }
        }

        /// One allow or deny ACE (both share the `ACCESS_ALLOWED_ACE` layout).
        fn read_ace(dacl: *const ACL, index: u32) -> Ace {
            let mut raw = ptr::null_mut();
            // SAFETY: `dacl` is valid and `index < AceCount`.
            assert_ne!(unsafe { GetAce(dacl, index, &mut raw) }, 0);
            // SAFETY: GetAce returned a pointer to an ACE inside the DACL; the
            // type is checked before the mask and SID are used.
            let ace = unsafe { &*raw.cast::<ACCESS_ALLOWED_ACE>() };
            assert!(
                ace.Header.AceType <= 1,
                "unexpected ACE type {}",
                ace.Header.AceType
            );
            let sid = ptr::from_ref(&ace.SidStart).cast_mut().cast();
            Ace {
                // SAFETY: the SID starts at `SidStart` inside the live DACL.
                sid: unsafe { sid_to_string(sid) }.unwrap(),
                kind: ace.Header.AceType,
                flags: ace.Header.AceFlags,
                mask: ace.Mask,
            }
        }

        /// Assert: owner is the current user; protected DACL with exactly one
        /// non-inherited allow ACE, full access, for the current user.
        pub(crate) fn assert_current_user_only(path: &Path) {
            let user = CurrentUser::query().unwrap().sid_string().unwrap();
            let security = read_security(path);
            assert!(security.protected, "DACL must be protected: {security:?}");
            assert_eq!(security.owner, user, "owner must be the current user");
            let only = Ace {
                sid: user,
                kind: ACCESS_ALLOWED_ACE_TYPE,
                flags: 0,
                mask: FILE_ALL_ACCESS,
            };
            assert_eq!(security.aces, vec![only]);
        }

        #[test]
        fn new_owner_only_file_is_current_user_only_before_any_write() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("worker.key");
            let _file = create_owner_only(&path).unwrap();
            assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
            assert_current_user_only(&path);
        }

        /// Negative control: the read-back check rejects an ordinary file.
        #[test]
        #[should_panic(expected = "DACL must be protected")]
        fn acl_check_rejects_plain_inherited_file() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("plain.txt");
            std::fs::write(&path, b"x").unwrap();
            assert_current_user_only(&path);
        }

        #[test]
        fn owner_only_write_over_inherited_file_is_current_user_only() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("worker.key");
            std::fs::write(&path, b"old").unwrap();
            write_owner_only(&path, b"secret").unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"secret");
            assert_current_user_only(&path);
        }

        #[test]
        fn write_atomic_keeps_extra_explicit_ace() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.json");
            std::fs::write(&path, b"old").unwrap();
            let status = Command::new("icacls")
                .arg(&path)
                .args(["/grant", &format!("*{EVERYONE}:(R)")])
                .output()
                .unwrap()
                .status;
            assert!(status.success(), "icacls failed");
            let before = read_security(&path);
            assert!(
                before
                    .aces
                    .iter()
                    .any(|a| a.sid == EVERYONE && a.flags == 0)
            );

            write_atomic(&path, b"new").unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"new");
            assert_eq!(read_security(&path), before);
            assert_eq!(names_in(dir.path()), vec!["settings.json"]);
        }

        #[test]
        fn backup_is_current_user_only() {
            let dir = tempfile::tempdir().unwrap();
            let source = dir.path().join("config.toml");
            std::fs::write(&source, b"x").unwrap();
            let copy = backup(&source, &dir.path().join("b")).unwrap().unwrap();
            assert_current_user_only(&copy);
        }
    }
}
