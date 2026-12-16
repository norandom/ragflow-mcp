//! The commands of the binary: `--version`, `--help`, and an argument that is not a
//! command (criteria 12.2 and 12.3 of the spec `agent-setup`). The server without an
//! argument is `tests/binary.rs`.

use std::process::{Command, Stdio};

/// The one line the binary prints on stderr for an argument that is not a command
/// (criterion 12.3). The text is written out here and not read from the library, so that a
/// change to it is a failed test.
const UNKNOWN_LINE: &str = "ragflow-claude-mcp: that is not a command it knows, so the server was not started. Run 'ragflow-claude-mcp --help' for what it takes.";

/// A settings file that does not exist, as in `tests/binary.rs`: a server started by
/// mistake would read no settings file, whatever lies in the working directory of the test.
const NO_SETTINGS_FILE: &str = "tests/fixtures/no-such-directory/config.json";

/// Runs the binary with `arguments`, with stdin at its end, and gives the exit code,
/// stdout and stderr.
fn run(arguments: &[&str]) -> (Option<i32>, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_ragflow-claude-mcp"))
        .args(arguments)
        .stdin(Stdio::null())
        .env_remove("RUST_LOG")
        .env_remove("RAGFLOW_BASE_URL")
        .env_remove("RAGFLOW_API_KEY")
        .env("RAGFLOW_CONFIG_PATH", NO_SETTINGS_FILE)
        .output()
        .expect("the binary starts");
    (
        output.status.code(),
        String::from_utf8(output.stdout).expect("stdout is UTF-8"),
        String::from_utf8(output.stderr).expect("stderr is UTF-8"),
    )
}

#[test]
fn version_prints_the_name_and_the_version() {
    for flag in ["--version", "-V"] {
        let (code, stdout, stderr) = run(&[flag]);
        assert_eq!(code, Some(0), "{flag}: {stderr}");
        assert_eq!(
            stdout,
            format!("ragflow-claude-mcp {}\n", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(stderr, "", "{flag}");
    }
}

#[test]
fn help_prints_the_commands() {
    for flag in ["--help", "-h"] {
        let (code, stdout, stderr) = run(&[flag]);
        assert_eq!(code, Some(0), "{flag}: {stderr}");
        let version = format!("ragflow-claude-mcp {}\n", env!("CARGO_PKG_VERSION"));
        assert!(stdout.starts_with(&version), "{flag}:\n{stdout}");
        for line in [
            "Usage:",
            "Serve the tools on stdio",
            "ragflow-claude-mcp --version",
            "ragflow-claude-mcp --help",
        ] {
            assert!(
                stdout.lines().any(|printed| printed.contains(line)),
                "{flag}: no line with '{line}':\n{stdout}"
            );
        }
        assert_eq!(stderr, "", "{flag}");
    }
}

#[test]
fn an_unknown_argument_prints_one_line_and_starts_no_server() {
    // A word, a flag, a command in another case and something that looks like a secret:
    // none is known, and the line is the fixed text, so the argument is not printed back.
    for argument in ["serve", "--port", "Setup", "secret-token-8f3a"] {
        let (code, stdout, stderr) = run(&[argument]);
        assert_eq!(code, Some(2), "{argument}");
        assert_eq!(stdout, "", "{argument}");
        assert_eq!(stderr, format!("{UNKNOWN_LINE}\n"), "{argument}");
        // A server that started would log so and, with stdin at its end, exit with 0.
        assert!(!stderr.contains("started on stdio"), "{argument}: {stderr}");
    }
}

/// An argument that is not text: a lone surrogate on Windows, a byte outside UTF-8 on
/// Unix. The binary must not panic on it (criterion 12.3).
#[cfg(windows)]
fn argument_that_is_not_text() -> std::ffi::OsString {
    use std::os::windows::ffi::OsStringExt;
    std::ffi::OsString::from_wide(&[0xD800])
}

/// An argument that is not text: a byte outside UTF-8.
#[cfg(unix)]
fn argument_that_is_not_text() -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(vec![0xFF])
}

#[test]
fn an_argument_that_is_not_text_is_not_a_command() {
    let output = Command::new(env!("CARGO_BIN_EXE_ragflow-claude-mcp"))
        .arg(argument_that_is_not_text())
        .stdin(Stdio::null())
        .output()
        .expect("the binary starts");
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!("{UNKNOWN_LINE}\n")
    );
}
