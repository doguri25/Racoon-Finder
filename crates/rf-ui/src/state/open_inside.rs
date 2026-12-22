//! Opening a file that is in an archive (PRD ARC-01). Apps open files of the disk alone, so the file
//! is copied out for its app into a folder of this app ([`crate::files::Files::folder_for_copy`]),
//! made read-only, so that nothing written there is lost with it, and opened from there. The copies
//! go as the app ends.
//!
//! - **What runs as it opens is asked about first** ([`runs_when_opened`]): whoever looks into an
//!   archive has not yet chosen to run what is in it.
//! - **The copy is a job** (`TransferSpec::to_open`), so it asks for a password, watches what
//!   swells, and can be stopped. Its row shows only once it has taken a while
//!   ([`AppState::show_job`]), and its end is told of only when the file did not open: no toast, no
//!   undo, nothing in 최근 완료.

use std::ffi::OsStr;

use rf_core::{ErrorKind, VPath};
use rf_jobs::{JobId, JobSpec, Outcome, TransferSpec};

use super::jobs::submit;
use super::{AppState, ArchiveWork, Effect};
use crate::dialogs::{Confirm, Modal};
use crate::jobs::Ended;
use crate::words;

/// The endings of the files that run a program or a script as they open, on one system or another.
const RUN_WHEN_OPENED: [&str; 64] = [
    // Windows.
    "appinstaller",
    "application",
    "appref-ms",
    "appx",
    "appxbundle",
    "bat",
    "chm",
    "cmd",
    "com",
    "cpl",
    "exe",
    "gadget",
    "hta",
    "inf",
    "jar",
    "jnlp",
    "js",
    "jse",
    "lnk",
    "msc",
    "msi",
    "msix",
    "msixbundle",
    "msp",
    "pif",
    "ps1",
    "py",
    "pyw",
    "reg",
    "scf",
    "scr",
    "sct",
    "settingcontent-ms",
    "url",
    "vb",
    "vbe",
    "vbs",
    "ws",
    "wsf",
    "wsh",
    // macOS.
    "action",
    "app",
    "applescript",
    "command",
    "dmg",
    "fileloc",
    "inetloc",
    "mpkg",
    "pkg",
    "scpt",
    "terminal",
    "tool",
    "webloc",
    "workflow",
    // Linux.
    "appimage",
    "deb",
    "desktop",
    "flatpakref",
    "pl",
    "rpm",
    "run",
    "rb",
    "sh",
    "snap",
];

/// Whether a file called `name` runs something as it opens. Windows leaves dots and spaces at the
/// end of a name out.
pub(crate) fn runs_when_opened(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_lowercase();
    name.trim_end_matches(['.', ' '])
        .rsplit_once('.')
        .is_some_and(|(_, ending)| RUN_WHEN_OPENED.contains(&ending))
}

impl AppState {
    /// Opens `file` in its app; one in an archive from a copy, once the user has said yes to one
    /// that runs as it opens.
    pub(super) fn open_outside(&mut self, file: VPath) -> Vec<Effect> {
        if file.holder().is_none() {
            return vec![Effect::OpenFile(file)];
        }
        if file.file_name().is_some_and(runs_when_opened) {
            self.open(Modal::Confirm(Confirm::open_program(file)));
            return Vec::new();
        }
        AppState::copy_out(file)
    }

    /// Asks for a folder that `file`, which is in an archive, is copied into to be opened.
    pub(super) fn copy_out(file: VPath) -> Vec<Effect> {
        vec![Effect::Archive(ArchiveWork::FolderForCopy(file))]
    }

    /// What came of [`ArchiveWork::FolderForCopy`]: `file` is copied into `folder`, or the notice
    /// says why it does not open.
    pub fn copy_to_open(&mut self, file: &VPath, folder: Result<VPath, ErrorKind>) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        let spec = folder.and_then(|folder| {
            TransferSpec::copy_to_open(file, &folder).map_err(|error| error.kind())
        });
        vec![match spec {
            Ok(spec) => submit(JobSpec::Transfer(spec), None),
            Err(kind) => Effect::Notice(words::cannot_open(kind)),
        }]
    }

    /// The copy of a file made to be opened ended: the file opens in the window that asked, or the
    /// notice says why it does not. A stopped one, and one whose password was not given, was the
    /// user's own choice.
    pub(super) fn copied_to_open(&mut self, ended: &Ended) -> Vec<Effect> {
        self.selections_at_submit.remove(&ended.id);
        if ended.other || self.quitting {
            return Vec::new();
        }
        let report = &ended.report;
        let effect = match (report.failures.first(), report.outputs.first()) {
            (Some(failure), _) if failure.kind == ErrorKind::PasswordNeeded => None,
            (Some(failure), _) => Some(Effect::Notice(words::did_not_open(failure))),
            (None, Some(copy)) if report.outcome == Outcome::Completed => {
                Some(Effect::Archive(ArchiveWork::OpenCopy(copy.clone())))
            }
            (None, _) => None,
        };
        let mut effects = Vec::from_iter(effect);
        effects.extend(self.after_job(ended.work, report, None));
        effects
    }

    /// The job `id` has taken a while: its row shows, if it was held back. True when it does now.
    pub fn show_job(&mut self, id: JobId) -> bool {
        self.jobs.show(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_tells_what_runs_as_it_opens() {
        for name in [
            "setup.exe",
            "SETUP.EXE",
            "a.b.Lnk",
            "설치.msi",
            "run.sh. ",
            ".command",
        ] {
            assert!(runs_when_opened(OsStr::new(name)), "{name}");
        }
        for name in [
            "exe",
            "사진.jpg",
            "a.exe.txt",
            "읽어 주세요",
            "메모.docx",
            "",
        ] {
            assert!(!runs_when_opened(OsStr::new(name)), "{name}");
        }
    }
}
