//! The action Update of the home screen (task 8.1 of the spec
//! `.kiro/specs/agent-setup`; design.md §10 "Release assets, signing and trust" and §11
//! "`update`"; criteria 3.4 to 3.7 and 8.2): the program replaced by a newer release at
//! its recorded path, the record that names the new release and its hash, and the agents
//! checked again. Ported from mmhmem, `src/setup/ui/flow_update.rs` of that project
//! (Apache-2.0), reduced to what this crate needs: the program carries no files of its
//! own, so nothing is planned again after the update and the menu does not restart into
//! the new program.
//!
//! 1. `Flow::newer_release` is the newest release only when it is stable (criterion 3.8)
//!    and newer than the installed one: only then does the home screen offer
//!    `Update to <version> (keeps your settings)`.
//! 2. `Flow::update_refusal` says why nothing can be downloaded at all: no trusted release
//!    key (criterion 3.6; `self_update` would skip the signature check otherwise) or no
//!    release for this platform (criterion 3.9). The home screen offers no update while
//!    one of them holds (criterion 5.2).
//! 3. `Flow::replace_program` runs `update_binary_with_progress` on the recorded path: the
//!    download is used only after the checks of Requirement 3, and each of those failures
//!    leaves the program unchanged (criterion 3.5). The program is moved last but one: a
//!    failure after that is reported as well. Then `record_update` puts the new release
//!    and hash in the record at once, since the program is already replaced.
//! 4. `Flow::update_from_home`, the action of the menu, takes only that newest stable
//!    release: any other tag is refused and nothing changes. Then it checks the agents
//!    again (`Flow::run_check`) and goes to the progress screen. The command `update`
//!    (`update.rs`) starts the new program instead, which does that check.
//!
//! A refused or failed update is a progress screen of two lines with the exit code 1, so
//! every front end shows it without a screen of its own. The settings file and the entries
//! of the agents are never written by an update.
//!
//! `Flow::bootstrap_offer` is for the rerun of the install command (`update.rs`): the
//! release it brought is newer than the recorded one. The rule that the brought program
//! itself is planned only then is `flow_install::keep_installed_program`.

#[cfg(test)]
#[path = "flow_update_tests.rs"]
mod tests;

use std::path::PathBuf;

use super::flow::{Flow, Newest, Next};
use super::flow_apply::Progress;
use super::text;
use crate::setup::download_line::ProgressHook;
use crate::setup::record::{BinaryInfo, InstallRecord, ReleaseTag, Target};
use crate::setup::release::{InstalledBinary, update_binary_with_progress};
use crate::setup::release_error::ReleaseError;
use crate::setup::release_latest::is_stable;
use crate::setup::release_target::Target as Platform;

impl Flow {
    /// The newest release when it is newer than the installed one (criterion 8.2): the
    /// release the home screen offers to update to. `None` while it is looked up, when
    /// the lookup did not answer, when it is not a stable release (criterion 3.8), and
    /// when the installed one is as new or newer (criterion 8.1).
    pub(super) fn newer_release(&self) -> Option<ReleaseTag> {
        let Newest::Known(newest) = &self.newest else {
            return None;
        };
        if !is_stable(newest) {
            return None;
        }
        is_newer(newest, &self.installed_release()).then(|| newest.clone())
    }

    /// Why no update can be downloaded at all; `None` when it may be tried. Shown as it is:
    /// the sentences are those of the release chain.
    pub(super) fn update_refusal(&self) -> Option<ReleaseError> {
        self.update_target().err()
    }

    /// The platform an update is for; `Err` is what `Flow::update_refusal` gives.
    fn update_target(&self) -> Result<Platform, ReleaseError> {
        let releases = &self.deps.releases;
        if releases.keys.is_empty() {
            return Err(ReleaseError::NoTrustedKeys);
        }
        releases.target.ok_or_else(|| ReleaseError::Unsupported {
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
        })
    }

    /// Where the program lives: the path the record names, else [`super::Deps::binary`].
    /// An update replaces the program there, and never the running copy.
    pub(super) fn program_path(&self) -> PathBuf {
        self.loaded
            .record
            .as_ref()
            .and_then(|record| record.binary.as_ref())
            .map(|binary| binary.path.clone())
            .unwrap_or_else(|| self.deps.binary.clone())
    }

    /// Replaces the program with the release `tag` after the checks of Requirement 3, and
    /// records the new release and hash (criterion 8.2). `progress`, when given, is called
    /// with the download's bytes so far and total. On `Err` nothing was downloaded or
    /// installed (criterion 3.5), with one exception: the program is moved last but one,
    /// so a failure after that, the mode of the file or its hash read back, leaves the new
    /// program in place and the record as it was; the settings and the agents are never
    /// touched. `Ok` holds why the record could not be saved, when it could not: the
    /// program is replaced all the same, and the next run reports that it differs from
    /// the record.
    pub(super) fn replace_program(
        &mut self,
        tag: &ReleaseTag,
        progress: Option<ProgressHook>,
    ) -> Result<Option<String>, ReleaseError> {
        let target = self.update_target()?;
        let releases = &self.deps.releases;
        let installed = update_binary_with_progress(
            &releases.source,
            tag,
            target,
            &releases.keys,
            &self.program_path(),
            progress,
        )?;
        // The program is replaced: the record says so at once, before anything else can
        // fail (criterion 6.1).
        let mut record = self.loaded.record.clone().unwrap_or_default();
        record_update(&mut record, &installed);
        let saved = self.deps.store.save(&record);
        // The new program is the one the record names, so the note about the old one is
        // no longer true (criterion 3.7).
        self.loaded
            .notes
            .retain(|note| note != text::BINARY_CHANGED && note != text::BINARY_MISSING);
        self.loaded.record = Some(record);
        // From here on this run stands for the new release: a later confirm names it, and
        // nothing may copy another program over it. The recorded choices are planned
        // again, so the home screen offers no install of a program that is already there.
        self.deps.version = tag.clone();
        self.deps.install_from = None;
        self.loaded.current = self.is_current();
        Ok(saved.err().map(|error| self.shown(&error.to_string())))
    }

    /// The action Update of the home screen, for the release `tag` only when `tag` is
    /// the newest stable release the lookup gave ([`Flow::newer_release`], criterion 3.8):
    /// then [`Flow::replace_program`], the agents checked again (criterion 8.2), and the
    /// progress screen with the results. Any other tag is refused: a progress of two
    /// lines with the exit code 1, and nothing changes. Without a progress line: a front
    /// end that can draw one calls [`Flow::replace_program`] itself.
    pub(super) fn update_from_home(&mut self, tag: &ReleaseTag) -> Next {
        if self.newer_release().as_ref() != Some(tag) {
            return self.update_refused(text::not_newest(tag.as_str()));
        }
        let problem = match self.replace_program(tag, None) {
            Ok(problem) => problem,
            Err(error) => return self.update_refused(error.to_string()),
        };
        self.run_check();
        let progress = self.progress.get_or_insert_with(|| Progress {
            lines: Vec::new(),
            steps_left: Vec::new(),
            code: super::EXIT_OK,
        });
        progress.lines.insert(0, text::updated(tag.as_str()));
        progress.lines.extend(problem);
        Next::Progress
    }

    /// The results of an update that stopped before anything changed: `reason`, then
    /// [`text::UPDATE_FAILED`]; the exit code 1.
    fn update_refused(&mut self, reason: String) -> Next {
        self.progress = Some(Progress {
            lines: vec![self.shown(&reason), text::UPDATE_FAILED.to_owned()],
            steps_left: Vec::new(),
            code: super::EXIT_ERROR,
        });
        Next::Progress
    }

    /// The install command brought a release newer than the recorded one:
    /// `(recorded, brought)`. `None` in every other run: nothing was brought, nothing is
    /// installed, or the record names no release.
    pub(super) fn bootstrap_offer(&self) -> Option<(ReleaseTag, ReleaseTag)> {
        self.deps.install_from.as_ref()?;
        if !self.is_installed() {
            return None;
        }
        let recorded = self.loaded.record.as_ref()?.release.clone()?;
        is_newer(&self.deps.version, &recorded).then(|| (recorded, self.deps.version.clone()))
    }
}

/// Whether release `a` is newer than release `b`, by the three numbers of their tags.
pub(super) fn is_newer(a: &ReleaseTag, b: &ReleaseTag) -> bool {
    numbers(a) > numbers(b)
}

/// `(major, minor, patch)` of a `vX.Y.Z` tag; a number that does not read counts as 0.
fn numbers(tag: &ReleaseTag) -> (u64, u64, u64) {
    let mut parts = tag
        .as_str()
        .trim_start_matches('v')
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    (next(), next(), next())
}

/// The new program's release and hash in the record (criterion 8.2); the managed entry of
/// the program follows, so it is not reported as changed outside setup.
fn record_update(record: &mut InstallRecord, installed: &InstalledBinary) {
    record.release = Some(installed.tag.clone());
    record.binary = Some(BinaryInfo {
        path: installed.path.clone(),
        sha256: installed.sha256.clone(),
    });
    let target = Target::Binary {
        path: installed.path.clone(),
    };
    for entry in record
        .managed
        .iter_mut()
        .filter(|entry| entry.target == target)
    {
        entry.sha256 = Some(installed.sha256.clone());
    }
}
