//! The folder of the binary on the user's `PATH`, ported from mmhmem
//! (`src/setup/user_path.rs` and `src/setup/user_path_tests.rs` of that
//! project, Apache-2.0; task 2.8).
//!
//! Spec: `.kiro/specs/agent-setup`, criterion 9.4. The binary goes to
//! `%LOCALAPPDATA%\Programs\ragflow-mcp` on Windows and to
//! `~/.local/bin/ragflow-claude-mcp` on Linux and macOS. The install flow
//! and the record decide that path, so nothing here names it: every function
//! takes the folder.
//!
//! **Windows:** the current user's `PATH` lives in
//! `HKCU\Environment\Path`. The installer adds the folder of the binary there
//! as a reviewed, recorded and reversible change: the folder is appended
//! only when it is absent, the value keeps its type (`REG_EXPAND_SZ` or
//! `REG_SZ`) and every other byte, and running programs are told with
//! `WM_SETTINGCHANGE`. A rollback writes the value back exactly as it was
//! read.
//!
//! **Linux and macOS:** the installer never edits shell start-up files. When
//! the folder is not on `PATH`, [`path_hint`] says how to add it, and the
//! record gets `added = false` for the entry.
//!
//! The registry is reached only through [`UserPathStore`], so tests use the
//! fake store of this module and never the real registry. Two Windows tests
//! are the exception: one reads the real value, writes it back as it was and
//! compares every byte; the other writes to a key of its own under
//! `HKCU\Software` and removes it again.
//!
//! A planned `PATH` change carries the whole value as bytes
//! ([`PathValue::encode`]): one type byte, then the raw registry data
//! (UTF-16LE with its terminating NULs).
//!
//! Every failure is a [`UserPathError`]: its text names the registry value
//! and the reason, never the content of the user's `PATH`.

use std::io;
use std::path::{Path, PathBuf};

/// The registry value that holds the current user's `PATH` on Windows, as
/// the texts of [`UserPathError`] name it.
pub const PATH_VALUE: &str = r"HKCU\Environment\Path";

/// How the registry value is typed (kept as it was found).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    /// `REG_EXPAND_SZ`: `%VARIABLES%` are expanded (the Windows default).
    Expand,
    /// `REG_SZ`: plain text.
    Plain,
}

/// The user's `PATH` value exactly as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathValue {
    /// The value type.
    pub kind: ValueKind,
    /// The raw data: UTF-16LE, usually ending in a NUL.
    pub data: Vec<u8>,
}

const EXPAND_BYTE: u8 = b'E';
const PLAIN_BYTE: u8 = b'S';

impl PathValue {
    /// The value as change bytes: one type byte, then the raw data.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![match self.kind {
            ValueKind::Expand => EXPAND_BYTE,
            ValueKind::Plain => PLAIN_BYTE,
        }];
        out.extend_from_slice(&self.data);
        out
    }

    /// The value from [`PathValue::encode`] bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, UserPathError> {
        let kind = match bytes.first() {
            Some(&EXPAND_BYTE) => ValueKind::Expand,
            Some(&PLAIN_BYTE) => ValueKind::Plain,
            _ => return Err(UserPathError::UnknownFormat),
        };
        let data = bytes[1..].to_vec();
        if !data.len().is_multiple_of(2) {
            return Err(UserPathError::NotText);
        }
        Ok(Self { kind, data })
    }

    /// A new value holding only `folder`.
    pub fn new_with(folder: &Path) -> Self {
        let mut units = utf16(&folder.to_string_lossy());
        units.push(0);
        Self {
            kind: ValueKind::Expand,
            data: to_bytes(&units),
        }
    }

    fn units(&self) -> Vec<u16> {
        self.data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect()
    }

    /// The folders in the value, in order (empty parts left out).
    pub fn entries(&self) -> Vec<PathBuf> {
        let units = self.units();
        let text = String::from_utf16_lossy(trim_nul(&units));
        text.split(';')
            .filter(|p| !p.trim().is_empty())
            .map(PathBuf::from)
            .collect()
    }

    /// Whether `folder` is one of the entries.
    pub fn contains(&self, folder: &Path) -> bool {
        self.entries().iter().any(|p| same_folder(p, folder))
    }

    /// The value with `folder` appended (unchanged when it is already
    /// there). Every other byte, the terminating NULs and the type stay.
    pub fn with_folder(&self, folder: &Path) -> Self {
        if self.contains(folder) {
            return self.clone();
        }
        let units = self.units();
        let text = trim_nul(&units);
        let tail = &units[text.len()..];
        let mut out = text.to_vec();
        if !text.is_empty() && text.last() != Some(&u16::from(b';')) {
            out.push(u16::from(b';'));
        }
        out.extend(utf16(&folder.to_string_lossy()));
        if tail.is_empty() {
            out.push(0);
        } else {
            out.extend_from_slice(tail);
        }
        Self {
            kind: self.kind,
            data: to_bytes(&out),
        }
    }

    /// The value without `folder` (every entry naming it, with the `;`
    /// before it, or after it when it is the first entry). Every other
    /// byte, the terminating NULs and the type stay. `trailing_separator`
    /// (from the record: the value ended in `;` before
    /// [`PathValue::with_folder`] appended the folder, so no `;` was added)
    /// keeps that `;` when the folder is still the last entry, so this undoes
    /// `with_folder` exactly.
    pub fn without_folder(&self, folder: &Path, trailing_separator: bool) -> Self {
        if !self.contains(folder) {
            return self.clone();
        }
        let units = self.units();
        let text = trim_nul(&units);
        let tail = &units[text.len()..];
        let sep = u16::from(b';');
        let parts: Vec<&[u16]> = text.split(|u| *u == sep).collect();
        let last_removed = parts.last().is_some_and(|p| names(p, folder));
        let kept: Vec<&[u16]> = parts.into_iter().filter(|p| !names(p, folder)).collect();
        let mut out = kept.join(&sep);
        if last_removed && trailing_separator && !kept.is_empty() {
            out.push(sep);
        }
        out.extend_from_slice(tail);
        Self {
            kind: self.kind,
            data: to_bytes(&out),
        }
    }
}

/// Whether one `PATH` part names `folder`.
fn names(part: &[u16], folder: &Path) -> bool {
    let text = String::from_utf16_lossy(part);
    !text.trim().is_empty() && same_folder(Path::new(&text), folder)
}

impl PathValue {
    /// Whether the value ended in `;` (before its terminating NULs), so
    /// [`PathValue::with_folder`] adds no `;`.
    pub fn ends_with_separator(&self) -> bool {
        let units = self.units();
        trim_nul(&units).last() == Some(&u16::from(b';'))
    }

    /// Whether the value holds nothing but its terminating NULs.
    pub fn is_blank(&self) -> bool {
        trim_nul(&self.units()).is_empty()
    }
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn to_bytes(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|u| u.to_le_bytes()).collect()
}

fn trim_nul(units: &[u16]) -> &[u16] {
    let end = units.iter().rposition(|u| *u != 0).map_or(0, |i| i + 1);
    &units[..end]
}

/// Compare folders the way `PATH` lookups do: trailing separators are
/// ignored, and ASCII case on Windows.
pub fn same_folder(a: &Path, b: &Path) -> bool {
    let trim = |p: &Path| p.to_string_lossy().trim_end_matches(['/', '\\']).to_owned();
    let (a, b) = (trim(a), trim(b));
    if cfg!(windows) {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

/// Whether `folder` is in `dirs`.
pub fn on_path(dirs: &[PathBuf], folder: &Path) -> bool {
    dirs.iter().any(|d| same_folder(d, folder))
}

/// The line telling Linux and macOS users how to put `{folder}` on `PATH`.
/// It names the binary once, through the name of the package.
pub const PATH_HINT: &str = concat!(
    "Terminal: to start ",
    env!("CARGO_PKG_NAME"),
    " by name, add this line to your shell's start-up file (for example ",
    "~/.profile), then open a new terminal: export PATH=\"{folder}:$PATH\"",
);

/// Linux and macOS: the line telling the user how to put `folder` on
/// `PATH`, or `None` when it is already there.
pub fn path_hint(dirs: &[PathBuf], folder: &Path, home: &Path) -> Option<String> {
    if on_path(dirs, folder) {
        return None;
    }
    let shown = folder.strip_prefix(home).map_or_else(
        |_| folder.display().to_string(),
        |rel| format!("$HOME/{}", rel.to_string_lossy().replace('\\', "/")),
    );
    Some(PATH_HINT.replace("{folder}", &shown))
}

/// Why the user's `PATH` value could not be read, changed or understood.
///
/// Every text names the registry value ([`PATH_VALUE`]) or the planned
/// change, and the reason. No text holds the content of the user's `PATH`.
/// Where the system gave an error, it is kept as the source, so that the
/// chain can be printed.
#[derive(Debug, thiserror::Error)]
pub enum UserPathError {
    /// The key of the registry value could not be opened for reading, or
    /// opened or created for writing.
    #[error(
        "Could not open the key of the user's PATH value at '{}': {source}",
        PATH_VALUE
    )]
    Open {
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// The value could not be read from its key.
    #[error("Could not read the user's PATH value at '{}': {source}", PATH_VALUE)]
    Read {
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// The value could not be stored, or deleted.
    #[error("Could not change the user's PATH value at '{}': {source}", PATH_VALUE)]
    Write {
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// The value has a type that is neither `REG_EXPAND_SZ` nor `REG_SZ`.
    #[error(
        "The user's PATH value at '{}' has a type the installer does not handle \
         (neither REG_EXPAND_SZ nor REG_SZ)",
        PATH_VALUE
    )]
    UnexpectedType,
    /// This computer has no user `PATH` value that the installer may change
    /// (Linux and macOS).
    #[error("The user's PATH cannot be changed on this computer")]
    Unsupported,
    /// The planned change has no type byte, or an unknown one.
    #[error("The planned PATH change has an unknown format")]
    UnknownFormat,
    /// The planned change is not valid text: its bytes after the type byte
    /// do not pair into UTF-16 units.
    #[error("The planned PATH change is not valid text")]
    NotText,
    /// A store refused to change the value for `reason`: the fake of the
    /// tests, or a store of another module.
    #[error("The user's PATH value could not be changed: {reason}")]
    Refused {
        /// Why the store refused.
        reason: String,
    },
}

/// Reads and writes the current user's `PATH` value.
pub trait UserPathStore: Send + Sync {
    /// Whether this store can change the user's `PATH` (Windows only).
    fn supported(&self) -> bool;
    /// The value now (`None`: there is no user `PATH` value).
    fn read(&self) -> Result<Option<PathValue>, UserPathError>;
    /// Store exactly `value` (`None`: delete the value) and tell running
    /// programs.
    fn write(&self, value: Option<&PathValue>) -> Result<(), UserPathError>;
}

/// No user `PATH` store (Linux, macOS, and plans without a `PATH` change).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoUserPath;

impl UserPathStore for NoUserPath {
    fn supported(&self) -> bool {
        false
    }

    fn read(&self) -> Result<Option<PathValue>, UserPathError> {
        Err(UserPathError::Unsupported)
    }

    fn write(&self, _value: Option<&PathValue>) -> Result<(), UserPathError> {
        Err(UserPathError::Unsupported)
    }
}

/// The real store of this process: the registry on Windows, none elsewhere.
pub fn process_store() -> std::sync::Arc<dyn UserPathStore> {
    #[cfg(windows)]
    {
        std::sync::Arc::new(registry::RegistryPath)
    }
    #[cfg(not(windows))]
    {
        std::sync::Arc::new(NoUserPath)
    }
}

/// `HKCU\Environment\Path` through `winreg`: the real store on Windows.
/// Only the installer itself uses `RegistryPath`. Of the tests, one on
/// Windows reads the real value and writes it back as it was, and one works
/// on a key of its own under `HKCU\Software`.
#[cfg(windows)]
mod registry {
    use std::io;

    use winreg::RegKey;
    use winreg::RegValue;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_EXPAND_SZ, REG_SZ};

    use super::{PathValue, UserPathError, UserPathStore, ValueKind};

    const KEY: &str = "Environment";
    const NAME: &str = "Path";

    /// The real store on Windows: the value `Path` of `HKCU\Environment`.
    pub(super) struct RegistryPath;

    impl UserPathStore for RegistryPath {
        fn supported(&self) -> bool {
            true
        }

        fn read(&self) -> Result<Option<PathValue>, UserPathError> {
            read_value(KEY, NAME).map_err(Problem::named)
        }

        fn write(&self, value: Option<&PathValue>) -> Result<(), UserPathError> {
            write_value(KEY, NAME, value).map_err(Problem::named)?;
            broadcast();
            Ok(())
        }
    }

    /// What failed at a registry value, before the value is named.
    #[derive(Debug)]
    pub(super) enum Problem {
        /// The key could not be opened, or created.
        Open(io::Error),
        /// The value could not be read.
        Read(io::Error),
        /// The value could not be stored, or deleted.
        Write(io::Error),
        /// The value has a type that is neither `REG_EXPAND_SZ` nor `REG_SZ`.
        UnexpectedType,
    }

    impl Problem {
        /// The same failure, naming the user's `PATH` value.
        fn named(self) -> UserPathError {
            match self {
                Self::Open(source) => UserPathError::Open { source },
                Self::Read(source) => UserPathError::Read { source },
                Self::Write(source) => UserPathError::Write { source },
                Self::UnexpectedType => UserPathError::UnexpectedType,
            }
        }
    }

    /// The value `name` of the key `key` under `HKCU`, exactly as stored
    /// (`None`: there is no such key, or no such value).
    pub(super) fn read_value(key: &str, name: &str) -> Result<Option<PathValue>, Problem> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key = match hkcu.open_subkey_with_flags(key, KEY_READ) {
            Ok(key) => key,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(Problem::Open(source)),
        };
        let value = match key.get_raw_value(name) {
            Ok(value) => value,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(Problem::Read(source)),
        };
        let kind = match value.vtype {
            REG_EXPAND_SZ => ValueKind::Expand,
            REG_SZ => ValueKind::Plain,
            _ => return Err(Problem::UnexpectedType),
        };
        Ok(Some(PathValue {
            kind,
            data: value.bytes.into_owned(),
        }))
    }

    /// Store `value` as the value `name` of the key `key` under `HKCU`,
    /// creating the key when needed (`None`: delete the value; a value that
    /// is not there is no error).
    pub(super) fn write_value(
        key: &str,
        name: &str,
        value: Option<&PathValue>,
    ) -> Result<(), Problem> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu
            .create_subkey_with_flags(key, KEY_READ | KEY_WRITE)
            .map_err(Problem::Open)?;
        match value {
            Some(v) => {
                let raw = RegValue {
                    bytes: std::borrow::Cow::Borrowed(&v.data),
                    vtype: match v.kind {
                        ValueKind::Expand => REG_EXPAND_SZ,
                        ValueKind::Plain => REG_SZ,
                    },
                };
                key.set_raw_value(name, &raw).map_err(Problem::Write)?;
            }
            None => match key.delete_value(name) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(Problem::Write(e)),
                _ => {}
            },
        }
        Ok(())
    }

    /// Tell running programs (Explorer, new terminals) that the environment
    /// changed. Waits at most a second per window.
    fn broadcast() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
        };
        let area: Vec<u16> = "Environment".encode_utf16().chain([0]).collect();
        let mut result = 0usize;
        // SAFETY: `area` is a NUL-terminated UTF-16 string that outlives the
        // call; `result` is a valid out pointer.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                area.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                1000,
                &mut result,
            );
        }
    }
}

/// An in-memory user `PATH` for the tests of this crate: what is written is
/// read back byte for byte, and every write can be refused.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct FakeUserPath {
    value: std::sync::Mutex<Option<PathValue>>,
    /// Refuse every write (to test a failing `PATH` change).
    pub(crate) fail_writes: std::sync::atomic::AtomicBool,
}

#[cfg(test)]
impl FakeUserPath {
    /// A store that holds `value` now (`None`: there is no value).
    pub(crate) fn with(value: Option<PathValue>) -> Self {
        Self {
            value: std::sync::Mutex::new(value),
            fail_writes: Default::default(),
        }
    }

    /// The value now (`None`: there is none).
    pub(crate) fn get(&self) -> Option<PathValue> {
        self.lock().clone()
    }

    /// The value behind its lock. A lock left poisoned by a test thread
    /// that panicked still guards the value.
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<PathValue>> {
        self.value.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
impl UserPathStore for FakeUserPath {
    fn supported(&self) -> bool {
        true
    }

    fn read(&self) -> Result<Option<PathValue>, UserPathError> {
        Ok(self.get())
    }

    fn write(&self, value: Option<&PathValue>) -> Result<(), UserPathError> {
        if self.fail_writes.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(UserPathError::Refused {
                reason: "the test refuses every write".to_owned(),
            });
        }
        *self.lock() = value.cloned();
        Ok(())
    }
}

/// Tests of the user `PATH` value (task 2.8): append once, keep the value
/// type and every other byte, the Linux/macOS hint, the store through the
/// fake store (never the real registry), and on Windows the real registry:
/// the value read and written back as it was, and the type and every byte
/// of a value on a key of the test's own.
#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use super::*;

    /// A value of `kind` that holds `text` and `nuls` terminating NULs.
    fn value(kind: ValueKind, text: &str, nuls: usize) -> PathValue {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.extend(std::iter::repeat_n(0, nuls));
        PathValue {
            kind,
            data: units.iter().flat_map(|u| u.to_le_bytes()).collect(),
        }
    }

    /// The folder of the binary on Windows (criterion 9.4), as a fixture.
    fn folder() -> PathBuf {
        PathBuf::from(r"C:\Users\u\AppData\Local\Programs\ragflow-mcp")
    }

    #[test]
    fn the_folder_is_appended_once_with_type_and_other_bytes_kept() {
        let before = value(ValueKind::Plain, r"C:\Tools;%USERPROFILE%\bin", 2);
        let after = before.with_folder(&folder());
        assert_eq!(after.kind, ValueKind::Plain);
        assert_eq!(
            after,
            value(
                ValueKind::Plain,
                r"C:\Tools;%USERPROFILE%\bin;C:\Users\u\AppData\Local\Programs\ragflow-mcp",
                2
            )
        );
        assert!(
            after
                .data
                .starts_with(&before.data[..before.data.len() - 4])
        );
        assert_eq!(after.with_folder(&folder()), after, "added only once");
        let trailing = value(ValueKind::Expand, r"C:\Tools;", 1).with_folder(&folder());
        assert_eq!(trailing.entries(), [PathBuf::from(r"C:\Tools"), folder()]);
    }

    #[test]
    fn a_folder_already_there_is_found_ignoring_trailing_separators() {
        for there in [
            r"C:\Users\u\AppData\Local\Programs\ragflow-mcp\;C:\x",
            r"C:\Users\u\AppData\Local\Programs\ragflow-mcp/;C:\x",
        ] {
            let v = value(ValueKind::Expand, there, 1);
            assert!(v.contains(&folder()), "{there}");
            assert_eq!(v.with_folder(&folder()), v, "{there}");
        }
        let empty = value(ValueKind::Expand, "", 1).with_folder(&folder());
        assert_eq!(empty.entries(), [folder()]);
        assert_eq!(PathValue::new_with(&folder()).entries(), [folder()]);
    }

    /// Windows compares ASCII case, like the file system.
    #[cfg(windows)]
    #[test]
    fn a_folder_there_in_another_case_is_not_added_again() {
        let v = value(
            ValueKind::Expand,
            r"C:\x;c:\USERS\u\AppData\Local\Programs\RAGFLOW-MCP",
            1,
        );
        assert!(v.contains(&folder()));
        assert_eq!(v.with_folder(&folder()), v, "the folder is there already");
    }

    /// Elsewhere the case is part of the name.
    #[cfg(not(windows))]
    #[test]
    fn a_folder_in_another_case_is_another_folder() {
        let bin = Path::new("/home/u/.local/bin");
        assert!(same_folder(Path::new("/home/u/.local/bin/"), bin));
        assert!(!same_folder(Path::new("/home/u/.Local/BIN"), bin));
        let v = value(ValueKind::Expand, "/home/u/.Local/BIN", 1);
        assert!(!v.contains(bin));
    }

    #[test]
    fn removing_the_folder_undoes_appending_it_byte_for_byte() {
        for (kind, text, nuls) in [
            (ValueKind::Plain, r"C:\Tools;%USERPROFILE%\bin", 2),
            (ValueKind::Expand, r"C:\Tools", 1),
            (ValueKind::Expand, r"C:\a;;C:\b", 1),
            (ValueKind::Expand, "", 1),
            (ValueKind::Plain, r"C:\x", 0),
            (ValueKind::Expand, r"C:\Tools;", 1),
            (ValueKind::Plain, r"C:\a;C:\b;", 2),
            (ValueKind::Expand, ";", 1),
        ] {
            let before = value(kind, text, nuls);
            let after = before.with_folder(&folder());
            let removed = after.without_folder(&folder(), before.ends_with_separator());
            if nuls == 0 {
                // `with_folder` adds the missing NUL; everything else stays.
                assert_eq!(removed, value(kind, text, 1), "{text:?}");
            } else {
                assert_eq!(removed, before, "{text:?}");
            }
        }
    }

    #[test]
    fn removing_the_folder_keeps_every_other_entry_where_it_was() {
        let mid = value(
            ValueKind::Expand,
            r"C:\a;C:\Users\u\AppData\Local\Programs\ragflow-mcp\;C:\b",
            1,
        );
        assert_eq!(
            mid.without_folder(&folder(), false),
            value(ValueKind::Expand, r"C:\a;C:\b", 1)
        );
        let first = value(
            ValueKind::Plain,
            r"C:\Users\u\AppData\Local\Programs\ragflow-mcp;C:\b",
            1,
        );
        assert_eq!(
            first.without_folder(&folder(), true),
            value(ValueKind::Plain, r"C:\b", 1)
        );
        let absent = value(ValueKind::Plain, r"C:\a;C:\b", 1);
        assert_eq!(absent.without_folder(&folder(), true), absent);
        let created = PathValue::new_with(&folder()).without_folder(&folder(), false);
        assert!(created.is_blank());
        assert!(!absent.is_blank() && value(ValueKind::Plain, ";", 1).ends_with_separator());
    }

    #[test]
    fn encoding_round_trips_and_refuses_odd_data() {
        let v = value(ValueKind::Plain, "a;b", 1);
        assert_eq!(PathValue::decode(&v.encode()).expect("decodes"), v);
        assert_eq!(v.encode(), [b'S', b'a', 0, b';', 0, b'b', 0, 0, 0]);
        assert!(matches!(
            PathValue::decode(b"Sabc"),
            Err(UserPathError::NotText)
        ));
        assert!(matches!(
            PathValue::decode(b"Xab"),
            Err(UserPathError::UnknownFormat)
        ));
        assert!(matches!(
            PathValue::decode(b""),
            Err(UserPathError::UnknownFormat)
        ));
    }

    #[test]
    fn the_unix_hint_appears_only_when_the_folder_is_missing() {
        let home = Path::new("/home/u");
        let bin = home.join(".local").join("bin");
        let hint = path_hint(&[PathBuf::from("/usr/bin")], &bin, home).expect("hint");
        assert!(
            hint.contains("export PATH=\"$HOME/.local/bin:$PATH\""),
            "{hint}"
        );
        assert!(hint.contains("ragflow-claude-mcp"), "{hint}");
        let slashed = PathBuf::from(format!("{}/", bin.display()));
        assert!(
            path_hint(&[PathBuf::from("/usr/bin"), bin.clone()], &bin, home).is_none()
                && path_hint(&[slashed], &bin, home).is_none(),
            "{hint}"
        );
        let other = Path::new("/opt/ragflow-mcp");
        let hint = path_hint(&[], other, home).expect("hint");
        assert!(hint.contains("/opt/ragflow-mcp:$PATH"), "{hint}");
    }

    #[test]
    fn no_store_refuses_and_says_so() {
        assert!(!NoUserPath.supported());
        assert!(matches!(NoUserPath.read(), Err(UserPathError::Unsupported)));
        assert!(matches!(
            NoUserPath.write(None),
            Err(UserPathError::Unsupported)
        ));
        assert_eq!(
            UserPathError::Unsupported.to_string(),
            "The user's PATH cannot be changed on this computer"
        );
    }

    #[test]
    fn an_error_names_the_registry_value_and_keeps_the_reason() {
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        let read = UserPathError::Read { source: denied() };
        assert_eq!(
            read.to_string(),
            "Could not read the user's PATH value at 'HKCU\\Environment\\Path': permission denied"
        );
        assert_eq!(
            read.source()
                .expect("the error of the system stays in the chain")
                .to_string(),
            "permission denied"
        );
        for err in [
            UserPathError::Open { source: denied() },
            UserPathError::Write { source: denied() },
            UserPathError::UnexpectedType,
        ] {
            let text = err.to_string();
            assert!(text.contains(PATH_VALUE), "{text}");
            let has_source = err.source().is_some();
            assert_eq!(
                has_source,
                !matches!(err, UserPathError::UnexpectedType),
                "{text}"
            );
        }
        assert_eq!(
            UserPathError::Refused {
                reason: "a test".to_owned()
            }
            .to_string(),
            "The user's PATH value could not be changed: a test"
        );
    }

    #[test]
    fn the_fake_store_reads_what_was_written_byte_for_byte() {
        let paths = FakeUserPath::with(Some(value(ValueKind::Plain, r"C:\Tools", 1)));
        assert!(paths.supported());
        let written = value(ValueKind::Expand, r"C:\Tools;%X%\a", 2);
        paths
            .write(Some(&written))
            .expect("the fake accepts the write");
        assert_eq!(paths.get(), Some(written.clone()));
        assert_eq!(paths.read().expect("the fake reads"), Some(written));
        paths.write(None).expect("the fake accepts the delete");
        assert_eq!(paths.get(), None);
        assert_eq!(paths.read().expect("the fake reads"), None);
        // Behind the trait object, as the installer holds it.
        let store: Arc<dyn UserPathStore> = Arc::new(paths);
        assert!(store.supported());
        assert_eq!(store.read().expect("read through the trait"), None);
    }

    /// What the plan engine does with a store, through the trait only: it
    /// reads the value, writes the change, and when a later step fails it
    /// writes back what it read. Every byte comes back.
    #[test]
    fn a_rollback_through_the_store_restores_the_value_byte_for_byte() {
        for original in [
            value(ValueKind::Plain, r"C:\Tools;;%X%", 3),
            value(ValueKind::Expand, r"C:\Tools", 1),
        ] {
            let store: Arc<dyn UserPathStore> =
                Arc::new(FakeUserPath::with(Some(original.clone())));
            let before = store.read().expect("read").expect("a value");
            store
                .write(Some(&before.with_folder(&folder())))
                .expect("the change is applied");
            assert_eq!(
                store.read().expect("read"),
                Some(original.with_folder(&folder()))
            );
            store
                .write(Some(&before))
                .expect("the change is rolled back");
            assert_eq!(
                store.read().expect("read"),
                Some(original),
                "byte-identical after the rollback"
            );
        }
    }

    #[test]
    fn a_missing_path_value_is_deleted_again_on_rollback() {
        let store: Arc<dyn UserPathStore> = Arc::new(FakeUserPath::with(None));
        assert_eq!(store.read().expect("read"), None);
        store
            .write(Some(&PathValue::new_with(&folder())))
            .expect("the change is applied");
        assert_eq!(
            store.read().expect("read"),
            Some(PathValue::new_with(&folder()))
        );
        store.write(None).expect("the change is rolled back");
        assert_eq!(store.read().expect("read"), None);
    }

    #[test]
    fn a_refused_write_changes_nothing() {
        let original = value(ValueKind::Expand, r"C:\Tools", 1);
        let paths = FakeUserPath::with(Some(original.clone()));
        paths
            .fail_writes
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let err = paths
            .write(Some(&original.with_folder(&folder())))
            .expect_err("refused");
        assert!(matches!(err, UserPathError::Refused { .. }), "{err}");
        assert_eq!(paths.get(), Some(original.clone()));
        assert_eq!(
            paths
                .read()
                .expect("a refused write does not break the read"),
            Some(original.clone())
        );
        paths
            .fail_writes
            .store(false, std::sync::atomic::Ordering::SeqCst);
        paths.write(Some(&original)).expect("accepted again");
        assert_eq!(paths.get(), Some(original));
    }

    #[test]
    fn the_process_store_is_the_registry_on_windows_and_none_elsewhere() {
        let store = process_store();
        if cfg!(windows) {
            assert!(store.supported());
        } else {
            assert!(!store.supported());
            assert!(matches!(store.read(), Err(UserPathError::Unsupported)));
        }
    }

    /// The real value: read, written back as it was, and read again. The
    /// type and every byte come out as they went in; a computer without a
    /// user `PATH` value still has none afterwards.
    #[cfg(windows)]
    #[test]
    fn the_real_value_is_read_and_written_back_byte_for_byte() {
        let registry = registry::RegistryPath;
        let before = registry.read().expect("read the real value");
        registry
            .write(before.as_ref())
            .expect("write it back as it was");
        let after = registry.read().expect("read the real value again");
        match (before, after) {
            (Some(before), Some(after)) => {
                assert_eq!(after.kind, before.kind, "the type stays");
                assert_eq!(after.data, before.data, "every byte stays");
                assert!(after.data.len().is_multiple_of(2), "UTF-16 units");
            }
            (None, None) => {}
            _ => panic!("the value appeared or vanished"),
        }
    }

    /// A key under `HKCU\Software` that exists only while this value lives,
    /// so that the test of the registry leaves nothing behind.
    #[cfg(windows)]
    struct ScratchKey {
        /// `HKCU`, to open the key again and to delete it.
        hkcu: winreg::RegKey,
        /// The key under `HKCU`, as the functions of the registry take it.
        path: String,
    }

    #[cfg(windows)]
    impl ScratchKey {
        fn new() -> Self {
            use winreg::enums::HKEY_CURRENT_USER;

            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos());
            let hkcu = winreg::RegKey::predef(HKEY_CURRENT_USER);
            let path = format!(
                "Software\\ragflow-claude-mcp-test-{}-{nanos}",
                std::process::id()
            );
            hkcu.create_subkey(&path)
                .expect("create the key of the test");
            Self { hkcu, path }
        }

        /// The key as the functions of the registry take it.
        fn path(&self) -> &str {
            &self.path
        }

        /// The key opened again, to read the value in another way.
        fn open(&self) -> winreg::RegKey {
            self.hkcu
                .open_subkey(&self.path)
                .expect("open the key of the test")
        }
    }

    #[cfg(windows)]
    impl Drop for ScratchKey {
        fn drop(&mut self) {
            let _ = self.hkcu.delete_subkey(&self.path);
        }
    }

    /// Both types go through the real registry with every byte, a missing
    /// key or value reads as no value, and deleting a value that is not
    /// there is no error. On a key of the test's own, never on the user's
    /// `Path`.
    #[cfg(windows)]
    #[test]
    fn the_registry_keeps_the_type_and_every_byte_of_a_value() {
        use winreg::enums::{REG_EXPAND_SZ, REG_SZ};

        let scratch = ScratchKey::new();
        assert_eq!(
            registry::read_value(scratch.path(), "Path").expect("read"),
            None,
            "no value yet"
        );
        let missing = format!("{}\\missing", scratch.path());
        assert_eq!(
            registry::read_value(&missing, "Path").expect("read"),
            None,
            "no such key"
        );
        let text = "C:\\Tools;%USERPROFILE%\\bin";
        for (written, reg_type) in [
            (value(ValueKind::Expand, text, 2), REG_EXPAND_SZ),
            (value(ValueKind::Plain, text, 2), REG_SZ),
        ] {
            registry::write_value(scratch.path(), "Path", Some(&written)).expect("write");
            assert_eq!(
                registry::read_value(scratch.path(), "Path").expect("read"),
                Some(written.clone())
            );
            // Another way: the registry holds the type and the bytes.
            let raw = scratch.open().get_raw_value("Path").expect("the value");
            assert_eq!(raw.vtype, reg_type);
            assert_eq!(raw.bytes.as_ref(), written.data.as_slice());
        }
        // What was written last is a plain string; winreg reads it as text.
        assert_eq!(
            scratch.open().get_value::<String, _>("Path").expect("text"),
            text
        );
        registry::write_value(scratch.path(), "Path", None).expect("delete");
        assert_eq!(
            registry::read_value(scratch.path(), "Path").expect("read"),
            None
        );
        registry::write_value(scratch.path(), "Path", None).expect("a value that is not there");
    }
}
