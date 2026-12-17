//! Whether another process runs the program, and which one, ported from mmhmem
//! (`src/setup/running.rs` of that project, Apache-2.0; task 2.8).
//!
//! Spec: `.kiro/specs/agent-setup`, criterion 8.7: on Windows the program
//! is not deleted while an agent still has it open; the installer says which
//! agent has the server running and deletes the program when it has exited.
//!
//! Windows cannot delete a program file while any process runs it. When the
//! removal is started from the installed program itself, the delete is
//! deferred until the installer exits (`self-replace`; design.md §12). That
//! deferred delete only works when no *other* process (an AI tool's
//! `ragflow-claude-mcp` server on stdio, a second window) still runs the
//! program, and it cannot report a failure. So the removal asks first:
//! [`run_by`] lists the running processes and compares their program paths
//! with the installed one, leaving out this process, and names who runs each
//! one. Processes this user may not inspect are not seen.
//!
//! On Unix a running program's file can be deleted at once, so the answer
//! is always empty there.

use std::path::Path;

/// The names of the programs that run the program at `program` in other
/// processes: for each one, the agent among the processes that started it (a
/// tool starts its servers through a shell), else the process that runs it.
/// Lower case, without `.exe`. Empty when none does.
pub fn run_by(program: &Path) -> Vec<String> {
    imp::run_by(program)
}

/// True when a process other than this one runs the program at `program`.
pub fn used_by_other_process(program: &Path) -> bool {
    !imp::run_by(program).is_empty()
}

/// What differs between Unix and Windows.
#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    pub(super) fn run_by(_program: &Path) -> Vec<String> {
        Vec::new()
    }
}

/// What differs between Unix and Windows.
#[cfg(windows)]
mod imp {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    /// The names, without `.exe`, of the programs an agent runs: a server
    /// found under one of them was started by that agent.
    const AGENTS: [&str; 5] = ["claude", "codex", "opencode", "agy", "antigravity"];

    /// How far up the ancestors of a server the agent that started it is
    /// looked for: a tool may start it through two shells.
    const MAX_ANCESTORS: usize = 4;

    /// Closes a handle when dropped.
    struct Owned(HANDLE);

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful Win32 call and is
            // closed exactly once.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// One line of the table of processes: its id, the id of the process that
    /// started it, and the name of its program.
    struct Row {
        pid: u32,
        parent: u32,
        name: String,
    }

    pub(super) fn run_by(program: &Path) -> Vec<String> {
        let Ok(wanted) = std::fs::canonicalize(program) else {
            return Vec::new();
        };
        let Some(wanted_name) = wanted
            .file_name()
            .map(|name| stem(&name.to_string_lossy().to_lowercase()))
        else {
            return Vec::new();
        };
        let Some(table) = table() else {
            return Vec::new();
        };
        // SAFETY: plain call.
        let me = unsafe { GetCurrentProcessId() };
        let mut found: Vec<String> = Vec::new();
        for row in &table {
            if row.pid == me
                || row.name != wanted_name
                || !image_path(row.pid).is_some_and(|path| same(&path, &wanted))
            {
                continue;
            }
            let holder = holder(&table, row);
            if !found.contains(&holder) {
                found.push(holder);
            }
        }
        found
    }

    /// Every process this user may see, once.
    fn table() -> Option<Vec<Row>> {
        // SAFETY: plain call; the result is checked before use.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return None;
        }
        let snapshot = Owned(snapshot);
        // SAFETY: an all-zero PROCESSENTRY32W is valid; dwSize is set below.
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut rows: Vec<Row> = Vec::new();
        // SAFETY: `snapshot` is a valid snapshot handle, `entry` a valid out
        // pointer with its size set.
        let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) } != 0;
        while more {
            rows.push(Row {
                pid: entry.th32ProcessID,
                parent: entry.th32ParentProcessID,
                name: stem(&exe_name(&entry.szExeFile)),
            });
            // SAFETY: as for Process32FirstW.
            more = unsafe { Process32NextW(snapshot.0, &mut entry) } != 0;
        }
        Some(rows)
    }

    /// Who runs `server`: the nearest ancestor whose program is an agent
    /// (`claude-desktop` for the `claude` of the Claude Desktop app), else
    /// the process that started it, else the name of the server itself.
    fn holder(table: &[Row], server: &Row) -> String {
        let mut pid = server.parent;
        let mut first: Option<String> = None;
        for _ in 0..MAX_ANCESTORS {
            let Some(row) = table
                .iter()
                .find(|row| row.pid == pid && row.pid != server.pid)
            else {
                break;
            };
            if first.is_none() {
                first = Some(row.name.clone());
            }
            if AGENTS.contains(&row.name.as_str()) {
                let desktop = row.name == "claude"
                    && image_path(row.pid).is_some_and(|path| {
                        path.to_string_lossy()
                            .to_lowercase()
                            .contains("anthropicclaude")
                    });
                return if desktop {
                    "claude-desktop".to_owned()
                } else {
                    row.name.clone()
                };
            }
            pid = row.parent;
        }
        first.unwrap_or_else(|| server.name.clone())
    }

    /// A program name without its `.exe`.
    fn stem(name: &str) -> String {
        name.strip_suffix(".exe").unwrap_or(name).to_owned()
    }

    /// The lower-case file name in a NUL-terminated UTF-16 buffer.
    fn exe_name(raw: &[u16]) -> String {
        let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
        String::from_utf16_lossy(&raw[..len]).to_lowercase()
    }

    /// The full program path of process `pid`, if this user may ask.
    fn image_path(pid: u32) -> Option<PathBuf> {
        // SAFETY: plain call; a null handle means no access.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let handle = Owned(handle);
        let mut buf = vec![0u16; 32 * 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` holds `len` u16s; `len` is a valid in/out pointer.
        let ok = unsafe {
            QueryFullProcessImageNameW(handle.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len)
        };
        (ok != 0).then(|| PathBuf::from(OsString::from_wide(&buf[..len as usize])))
    }

    /// Same file, compared through the canonical path (case-insensitive,
    /// like the file system).
    fn same(running: &Path, wanted: &Path) -> bool {
        std::fs::canonicalize(running).is_ok_and(|p| {
            p.to_string_lossy().to_lowercase() == wanted.to_string_lossy().to_lowercase()
        })
    }
}

/// On Windows only: on every other system the answer is a constant `false`.
#[cfg(all(test, windows))]
mod tests {
    use std::process::{Command, Stdio};

    use super::{run_by, used_by_other_process};

    /// A copy of `cmd.exe` named `ragflow-claude-mcp.exe` waits on its open
    /// stdin; while it runs, its file is in use by another process, and
    /// after it ends it is not. This test process itself never counts. The
    /// process that started the copy is not an agent, so it is named.
    #[test]
    fn a_running_copy_is_seen_and_this_process_is_not() {
        let dir = tempfile::tempdir().expect("tempdir");
        let copy = dir.path().join("ragflow-claude-mcp.exe");
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        std::fs::copy(format!(r"{system}\System32\cmd.exe"), &copy).expect("copy cmd.exe");
        assert!(!used_by_other_process(&copy));
        let mut child = Command::new(&copy)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start the copy");
        let seen = (0..50).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(100));
            used_by_other_process(&copy)
        });
        let holders = run_by(&copy);
        child.kill().expect("kill");
        child.wait().expect("wait");
        assert!(seen, "the running copy was not seen");
        assert_eq!(holders.len(), 1, "{holders:?}");
        let me = std::env::current_exe().expect("current exe");
        assert_eq!(
            holders[0],
            me.file_stem()
                .expect("name")
                .to_string_lossy()
                .to_lowercase(),
            "the process that started the copy is named"
        );
        assert!(!used_by_other_process(&copy));
        assert!(run_by(&me).is_empty());
    }
}
