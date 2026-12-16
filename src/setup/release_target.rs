//! The platforms that have a release, ported from mmhmem
//! (`src/setup/release_target.rs` of that project, Apache-2.0; task 6.3).
//!
//! Spec: `.kiro/specs/agent-setup`, criteria 3.1 and 3.9; the asset names are
//! the ones the build jobs of `release.yml` write (component 10 of
//! `design.md`). A release has four targets; anything else has no release.
//! The archives hold the binary and `LICENSE` next to it, with no top-level
//! folder: [`Target::entry_name`] names the binary only.

use crate::setup::record::ReleaseTag;
use crate::setup::release_error::ReleaseError;

/// A platform with a published release archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// `x86_64-pc-windows-msvc` (`.zip` holding `ragflow-claude-mcp.exe`).
    WindowsX64,
    /// `x86_64-unknown-linux-gnu` (`.tar.gz` holding `ragflow-claude-mcp`).
    LinuxX64,
    /// `x86_64-apple-darwin` (`.tar.gz` holding `ragflow-claude-mcp`).
    MacX64,
    /// `aarch64-apple-darwin` (`.tar.gz` holding `ragflow-claude-mcp`).
    MacArm,
}

impl Target {
    /// Every platform with a release.
    pub const ALL: [Self; 4] = [Self::WindowsX64, Self::LinuxX64, Self::MacX64, Self::MacArm];

    /// The platform this program runs on.
    pub fn current() -> Result<Self, ReleaseError> {
        Self::detect(std::env::consts::OS, std::env::consts::ARCH)
    }

    /// The platform for an operating system and processor as named by
    /// `std::env::consts::{OS, ARCH}`.
    pub fn detect(os: &str, arch: &str) -> Result<Self, ReleaseError> {
        match (os, arch) {
            ("windows", "x86_64") => Ok(Self::WindowsX64),
            ("linux", "x86_64") => Ok(Self::LinuxX64),
            ("macos", "x86_64") => Ok(Self::MacX64),
            ("macos", "aarch64") => Ok(Self::MacArm),
            _ => Err(ReleaseError::Unsupported {
                os: os.to_string(),
                arch: arch.to_string(),
            }),
        }
    }

    /// The platform for a Rust target triple.
    pub fn from_triple(triple: &str) -> Result<Self, ReleaseError> {
        Self::ALL
            .into_iter()
            .find(|t| t.triple() == triple)
            .ok_or_else(|| {
                let arch = triple.split('-').next().unwrap_or("");
                ReleaseError::Unsupported {
                    os: triple.to_string(),
                    arch: arch.to_string(),
                }
            })
    }

    /// The Rust target triple in the archive name.
    pub fn triple(self) -> &'static str {
        match self {
            Self::WindowsX64 => "x86_64-pc-windows-msvc",
            Self::LinuxX64 => "x86_64-unknown-linux-gnu",
            Self::MacX64 => "x86_64-apple-darwin",
            Self::MacArm => "aarch64-apple-darwin",
        }
    }

    /// The archive's file name extension.
    pub fn extension(self) -> &'static str {
        match self {
            Self::WindowsX64 => "zip",
            Self::LinuxX64 | Self::MacX64 | Self::MacArm => "tar.gz",
        }
    }

    /// The program entry inside the archive. `LICENSE` is next to it and is
    /// not unpacked.
    pub fn entry_name(self) -> &'static str {
        match self {
            Self::WindowsX64 => "ragflow-claude-mcp.exe",
            Self::LinuxX64 | Self::MacX64 | Self::MacArm => "ragflow-claude-mcp",
        }
    }

    /// The published archive name, e.g.
    /// `ragflow-claude-mcp-v0.4.0-x86_64-pc-windows-msvc.zip`.
    pub fn archive_name(self, tag: &ReleaseTag) -> String {
        format!(
            "ragflow-claude-mcp-{}-{}.{}",
            tag.as_str(),
            self.triple(),
            self.extension()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::release_fixtures::tag;

    #[test]
    fn unsupported_platforms_have_no_release() {
        for (os, arch) in [
            ("linux", "aarch64"),
            ("windows", "aarch64"),
            ("freebsd", "x86_64"),
        ] {
            let err = Target::detect(os, arch).unwrap_err();
            assert_eq!(
                err.to_string(),
                format!(
                    "There is no ragflow-claude-mcp release for this computer ({os}, {arch}). \
                     Nothing was changed."
                )
            );
        }
        assert!(Target::from_triple("riscv64gc-unknown-linux-gnu").is_err());
        assert_eq!(
            Target::from_triple("x86_64-unknown-linux-musl").unwrap_err(),
            ReleaseError::Unsupported {
                os: "x86_64-unknown-linux-musl".to_string(),
                arch: "x86_64".to_string(),
            }
        );
        for target in Target::ALL {
            assert_eq!(Target::from_triple(target.triple()), Ok(target));
        }
        assert!(Target::current().is_ok(), "the test host has a release");
    }

    #[test]
    fn archive_names_match_the_release_workflow() {
        let t = tag("v1.2.3");
        let names: Vec<String> = Target::ALL.iter().map(|x| x.archive_name(&t)).collect();
        assert_eq!(
            names,
            [
                "ragflow-claude-mcp-v1.2.3-x86_64-pc-windows-msvc.zip",
                "ragflow-claude-mcp-v1.2.3-x86_64-unknown-linux-gnu.tar.gz",
                "ragflow-claude-mcp-v1.2.3-x86_64-apple-darwin.tar.gz",
                "ragflow-claude-mcp-v1.2.3-aarch64-apple-darwin.tar.gz",
            ]
        );
    }

    #[test]
    fn entries_name_the_binary_only() {
        assert_eq!(Target::WindowsX64.extension(), "zip");
        assert_eq!(Target::WindowsX64.entry_name(), "ragflow-claude-mcp.exe");
        for target in [Target::LinuxX64, Target::MacX64, Target::MacArm] {
            assert_eq!(target.extension(), "tar.gz");
            assert_eq!(target.entry_name(), "ragflow-claude-mcp");
        }
    }
}
