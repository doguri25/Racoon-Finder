//! Changing what is in an archive.
//!
//! The archive is written anew into a temporary file next to it: without what goes, with new names
//! for what is renamed, and with what comes. That file takes the place of the archive once it is
//! whole, so whatever stops the job before leaves the archive as it was. A job changes an archive
//! once, however many of its items are in it: each time takes as long as a copy of the archive.

use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io;
use std::sync::Arc;
use std::time::SystemTime;

use rf_core::{ArchiveProblem, Attributes, Entry, EntryKind, Error, ErrorKind, VPath};
use rf_vfs::{
    Capabilities, Changes, MakeMode, MetadataPatch, NameFolding, PackError, Packing, Provider,
    RenameMode, name_text,
};

use super::pack::no_free_name;
use super::scan::follow_link;
use super::simple::{ERRORS, name_issue, one};
use super::{At, Attempt, Ctx, Failed, TempGuard, fold_name, replaced};
use crate::naming::{MAX_NUMBERED, numbered_name};
use crate::preflight::FsKind;
use crate::report::{FailureReason, Stage, Totals};
use crate::spec::CreateKind;
use crate::undo::UndoRecord;

/// How many bytes the archive that `path` is in has, which is what a change of it goes through; 0 for
/// a path that is in none.
pub(crate) fn weight(ctx: &Ctx<'_>, path: &VPath) -> u64 {
    path.holder()
        .map(|file| VPath::archive(&file))
        .and_then(|root| ctx.provider(&root).ok()?.packed_size(&root))
        .unwrap_or(0)
}

/// Where the archive that `path` is in is written anew, and how many bytes what is in it takes there.
pub(crate) fn written_anew(ctx: &Ctx<'_>, path: &VPath) -> Option<(VPath, u64)> {
    let mut file = path.holder()?;
    let disk = ctx.provider(&file).ok()?;
    if disk.stat(&file).ok()?.kind == EntryKind::Symlink {
        (file, _) = follow_link(&*disk, &file).ok()?;
    }
    Some((file.parent()?, weight(ctx, path)))
}

/// `name` as it is written in an archive: composed (macOS decomposes the names of its files).
pub(crate) fn composed(name: &OsStr) -> OsString {
    if name.to_str().is_none() {
        // No archive takes it, and the join that is to come says so.
        return name.to_owned();
    }
    name_text(name, NameFolding::CaseAndForm)
        .into_owned()
        .into()
}

/// Two names of a folder in an archive have one key when they are one name where the archive is: what
/// is in it could not be unpacked there otherwise. They never differ in their form alone.
pub(crate) fn key(name: &OsStr, fs: FsKind) -> String {
    fold_name(&composed(name), fs)
}

/// An archive the job changes.
pub(crate) struct Archive {
    pub provider: Arc<dyn Provider>,
    pub root: VPath,
    /// The file it is, and what that was when the job came to it.
    pub file: VPath,
    pub before: Entry,
    /// What keeps the file, and the folder it is in there.
    disk: Arc<dyn Provider>,
    folder: VPath,
    /// The kind of file system it is on.
    pub fs: FsKind,
}

/// The archive as it is written anew. The packing goes first, which holds the file open.
pub(crate) struct Anew<'a> {
    pub packing: Box<dyn Packing>,
    guard: TempGuard<'a>,
}

impl Archive {
    /// The archive `path` is in, or is the root of. One that cannot be changed is refused: of a
    /// format that is only read, in another archive, in pieces, or a file or a folder nobody may
    /// write to.
    pub(crate) fn open(ctx: &Ctx<'_>, path: &VPath, stage: Stage) -> Result<Archive, Failed> {
        let named = path.holder().ok_or_else(|| {
            let error = Error::Unsupported(format!("not in an archive: {path}"));
            Failed::new(stage, error)
        })?;
        let root = VPath::archive(&named);
        let provider = ctx.provider(&root).at(stage)?;
        let refused = || {
            let error = io::ErrorKind::ReadOnlyFilesystem.into();
            let error = Error::io("change", root.clone(), error);
            Failed::refused(stage, error, FailureReason::ArchiveReadOnly)
        };
        provider.stat(&root).at(stage)?;
        if !provider.repacks(&root) {
            return Err(refused());
        }
        let disk = ctx.provider(&named).at(stage)?;
        let mut before = disk.stat(&named).at(stage)?;
        let mut file = named;
        if before.kind == EntryKind::Symlink {
            // The link stays, and leads to the new file as it did to the old one.
            (file, before) = follow_link(&*disk, &file)?;
        }
        let folder = file.parent().ok_or_else(refused)?;
        if before.attributes.contains(Attributes::READONLY)
            || !disk.capabilities(&folder).contains(Capabilities::WRITE)
        {
            return Err(refused());
        }
        let fs = FsKind::from_fs_name(disk.fs_name(&folder).as_deref());
        Ok(Archive {
            provider,
            root,
            file,
            before,
            disk,
            folder,
            fs,
        })
    }

    /// The name of a temporary file next to the archive.
    pub(crate) fn temp(&self, ctx: &mut Ctx<'_>) -> Result<VPath, Failed> {
        ctx.temp_in(&self.folder).at(Stage::Write)
    }

    /// Starts the archive anew in the file `temp`, with `changes` made: what stays is in it then,
    /// and more can come. The file goes again when this is dropped.
    pub(crate) fn begin<'a>(
        &'a self,
        ctx: &mut Ctx<'_>,
        temp: &'a VPath,
        changes: &Changes,
    ) -> Result<Anew<'a>, Failed> {
        ctx.check().at(Stage::Write)?;
        // All of the old one is in the new one, which can take minutes to find out that it does not
        // fit.
        if changes.gone.is_empty()
            && let Ok(Some(space)) = self.disk.space(&self.folder)
            && space.available < self.before.size
        {
            let full = io::ErrorKind::StorageFull.into();
            let error = Error::io("change", self.file.clone(), full);
            return Err(Failed::new(Stage::Write, error));
        }
        let into = self
            .disk
            .open_make(temp, MakeMode::Private)
            .at(Stage::Write)?;
        let guard = TempGuard::new(ctx, &*self.disk, temp, None);
        ctx.working_on(&self.file);
        let cancel = ctx.env.control.cancel_token();
        let size = weight(ctx, &self.root);
        let mut moved = 0;
        let packing = self
            .provider
            .repack(&self.root, into, changes, &cancel, &mut |more| {
                // A pause holds it here; a cancel ends it by its token.
                let _ = ctx.check();
                moved += more;
                ctx.add_bytes(more, &self.file, false);
            })
            .at(Stage::Write)?;
        // What went is done with as well.
        ctx.add_bytes(size.saturating_sub(moved), &self.file, false);
        Ok(Anew { packing, guard })
    }

    /// What an error of the archive that is written is about.
    pub(crate) fn broken(&self, error: io::Error) -> Failed {
        Failed::new(Stage::Write, Error::io("change", self.root.clone(), error))
    }

    /// Finishes `anew`, which is in the file `temp`, and puts it in the place of the archive. One
    /// that has changed since the job came to it is left alone. It keeps what the file system knew
    /// of the old file: who may read it, where it came from, when it was made.
    pub(crate) fn commit(
        &self,
        ctx: &mut Ctx<'_>,
        anew: Anew<'_>,
        temp: &VPath,
    ) -> Result<(), Failed> {
        let Anew { packing, mut guard } = anew;
        let finished = packing.finish();
        // A cancel ends the packing too, with an error of its own.
        ctx.check_cancelled().at(Stage::Write)?;
        finished
            .map_err(|error| self.broken(error))?
            .finish()
            .at(Stage::Write)?;
        ctx.check().at(Stage::Commit)?;
        let now = self.disk.stat(&self.file).at(Stage::Commit)?;
        if replaced(&self.before, &now)
            || now.size != self.before.size
            || now.modified != self.before.modified
        {
            let error = Error::io("change", self.root.clone(), ArchiveProblem::Changed.into());
            return Err(Failed::new(Stage::Commit, error));
        }
        if let Err(error) = self.disk.copy_extras(&self.file, temp) {
            ctx.warn_metadata(error, None, Some(&self.file));
        }
        let mut made = MetadataPatch::default();
        made.created = now.created;
        if let Err(error) = self.disk.set_metadata(temp, &made) {
            ctx.warn_metadata(error, None, Some(&self.file));
        }
        // Nobody reads the old one any more, which Windows wants before it gives up the name.
        self.provider.repacked(&self.root);
        self.disk
            .rename(temp, &self.file, RenameMode::Replace)
            .at(Stage::Commit)?;
        guard.disarm();
        // Somebody may have looked at the old one until now.
        self.provider.repacked(&self.root);
        let attributes = MetadataPatch::attributes_of(&now);
        if let Err(error) = self.disk.set_metadata(&self.file, &attributes) {
            ctx.warn_metadata(error, None, Some(&self.file));
        }
        Ok(())
    }

    /// Makes the new archive last through a loss of power, before what is only in it now goes from
    /// where it was.
    pub(crate) fn settle(&self) -> Result<(), Failed> {
        self.disk.sync_dir(&self.folder).at(Stage::DeleteSource)
    }

    /// What is in the folder `folder` of the archive.
    fn list(&self, ctx: &Ctx<'_>, folder: &VPath, stage: Stage) -> Result<Vec<Entry>, Failed> {
        ctx.list(&*self.provider, folder).at(stage)
    }
}

/// A last look before a new archive takes the place of the old one: a failure leaves that as it was.
pub(crate) type Look<'a> = &'a dyn Fn(&Ctx<'_>) -> Result<(), Failed>;

/// Changes the archive once, and puts `made` into it, which are new and empty.
pub(crate) fn change(
    ctx: &mut Ctx<'_>,
    archive: &Archive,
    changes: &Changes,
    made: &[(VPath, Entry)],
    look: Option<Look<'_>>,
) -> Result<(), Failed> {
    let temp = archive.temp(ctx)?;
    let mut anew = archive.begin(ctx, &temp, changes)?;
    for (path, entry) in made {
        let name = path.segments().unwrap_or_default();
        let put = if entry.kind == EntryKind::Dir {
            anew.packing.dir(name, entry)
        } else {
            anew.packing.file(name, entry, None, &mut io::empty())
        };
        put.map_err(|(PackError::Item(error) | PackError::Archive(error))| {
            Failed::new(Stage::Write, Error::io("create", path.clone(), error))
        })?;
    }
    if let Some(look) = look {
        look(ctx)?;
    }
    archive.commit(ctx, anew, &temp)
}

/// Takes the items `gone` out of the archive they are all in. What only another system has of them, and
/// no listing shows, stays there when they are moved out: it did not come along.
pub(crate) fn take_out(ctx: &mut Ctx<'_>, gone: Vec<VPath>, stage: Stage) -> Result<(), Failed> {
    let Some(first) = gone.first() else {
        return Ok(());
    };
    let archive = Archive::open(ctx, first, stage)?;
    let changes = Changes {
        gone,
        unseen_stays: stage == Stage::DeleteSource,
        ..Changes::default()
    };
    change(ctx, &archive, &changes, &[], None)
}

/// `paths` by the file of the archive each is in, in the order they are given; one that is in none is
/// left out.
pub(crate) fn by_archive<'a>(
    paths: impl IntoIterator<Item = &'a VPath>,
) -> BTreeMap<VPath, Vec<VPath>> {
    let mut archives: BTreeMap<VPath, Vec<VPath>> = BTreeMap::new();
    for path in paths {
        if let Some(file) = path.holder() {
            archives.entry(file).or_default().push(path.clone());
        }
    }
    archives
}

/// Renames `from`, which is in an archive, to `to`, as [`run_rename`](super::simple::run_rename)
/// renames a file. A name that another item of the folder has already is refused, however it is
/// spelled where the archive is.
pub(crate) fn run_rename(ctx: &mut Ctx<'_>, from: &VPath, to: &VPath) {
    let planned = ctx.attempt(ERRORS, Some(from), Some(to), |ctx| {
        ctx.check().at(Stage::Plan)?;
        ctx.provider(from)
            .at(Stage::Plan)?
            .stat(from)
            .at(Stage::Plan)
    });
    let entry = match planned {
        Attempt::Done(entry) => entry,
        Attempt::Skipped => {
            ctx.planned(Totals::default());
            return;
        }
        Attempt::Stop => return,
    };
    let is_dir = entry.kind == EntryKind::Dir;
    ctx.planned(Totals {
        bytes: weight(ctx, from),
        ..one(is_dir)
    });
    let renamed = ctx.attempt(ERRORS, Some(from), Some(to), |ctx| {
        ctx.check().at(Stage::Rename)?;
        if from.holder() != to.holder() {
            let error = Error::Unsupported(format!("cannot rename across: {from} -> {to}"));
            let reason = FailureReason::AcrossLocations;
            return Err(Failed::refused(Stage::Rename, error, reason));
        }
        let archive = Archive::open(ctx, from, Stage::Rename)?;
        let (Some(folder), Some(name)) = (to.parent(), to.file_name()) else {
            let error = Error::Unsupported(format!("cannot rename the root: {from} -> {to}"));
            return Err(Failed::new(Stage::Rename, error));
        };
        let name = composed(name);
        let to = in_folder(&folder, &name, Stage::Rename)?;
        if let Some(issue) = name_issue(&name, &to, archive.fs, ctx.env.naming_os) {
            return Err(Failed::issue(Stage::Rename, issue));
        }
        let taken = archive.list(ctx, &folder, Stage::Rename)?;
        let own = (from.parent().as_ref() == Some(&folder))
            .then(|| from.file_name())
            .flatten();
        let is_taken = |entry: &Entry| {
            Some(&*entry.name) != own && key(&entry.name, archive.fs) == key(&name, archive.fs)
        };
        if taken.iter().any(is_taken) {
            let taken = io::ErrorKind::AlreadyExists.into();
            return Err(Failed::new(Stage::Rename, Error::io("rename", to, taken)));
        }
        if *from != to {
            let changes = Changes {
                renamed: vec![(from.clone(), to.clone())],
                ..Changes::default()
            };
            change(ctx, &archive, &changes, &[], None)?;
        }
        Ok(to)
    });
    if let Attempt::Done(to) = renamed {
        ctx.report.outputs.push(to.clone());
        ctx.report.undo = Some(UndoRecord::Renamed {
            from: from.clone(),
            to,
        });
        ctx.item_done(!is_dir, is_dir);
    }
}

fn in_folder(folder: &VPath, name: &OsStr, stage: Stage) -> Result<VPath, Failed> {
    folder
        .join(name)
        .map_err(|error| Failed::new(stage, error.into()))
}

/// Makes the new empty folder or file `name` in `parent`, a folder of an archive, or under its first
/// numbered name that is free, and gives its path.
pub(crate) fn make_new(
    ctx: &mut Ctx<'_>,
    parent: &VPath,
    name: &OsStr,
    is_dir: bool,
) -> Result<VPath, Failed> {
    ctx.check().at(Stage::Create)?;
    let archive = Archive::open(ctx, parent, Stage::Create)?;
    let os = ctx.env.naming_os;
    let listed = archive.list(ctx, parent, Stage::Create)?;
    let taken: HashSet<String> = listed
        .iter()
        .map(|entry| key(&entry.name, archive.fs))
        .collect();
    let numbered = (2..=MAX_NUMBERED).map(|n| numbered_name(name, n, is_dir, os));
    for name in std::iter::once(name.to_owned()).chain(numbered) {
        let name = composed(&name);
        let path = in_folder(parent, &name, Stage::Create)?;
        if let Some(issue) = name_issue(&name, &path, archive.fs, os) {
            return Err(Failed::issue(Stage::Create, issue).writing(&path));
        }
        if taken.contains(&key(&name, archive.fs)) {
            continue;
        }
        make(ctx, &archive, &[(path.clone(), is_dir)])?;
        return Ok(path);
    }
    let wanted = in_folder(parent, name, Stage::Create)?;
    Err(no_free_name(&wanted).writing(&wanted))
}

/// Puts the new empty folders (`true`) and files at their paths into `archive`.
fn make(ctx: &mut Ctx<'_>, archive: &Archive, new: &[(VPath, bool)]) -> Result<(), Failed> {
    let made: Vec<_> = new
        .iter()
        .map(|(path, is_dir)| {
            let kind = if *is_dir {
                EntryKind::Dir
            } else {
                EntryKind::File
            };
            let mut entry = Entry::new(path.file_name().unwrap_or_default(), kind);
            entry.modified = Some(SystemTime::now());
            (path.clone(), entry)
        })
        .collect();
    let changes = Changes {
        adds: true,
        ..Changes::default()
    };
    change(ctx, archive, &changes, &made, None)
}

/// Makes the empty folders or files `paths`, all of one archive and each after the folder it is in,
/// at their own paths, for an undo: `true` for each that was not there. A failure is one of all.
pub(crate) fn make_again(
    ctx: &mut Ctx<'_>,
    paths: &[VPath],
    kind: CreateKind,
) -> Result<Vec<bool>, Failed> {
    let Some(first) = paths.first() else {
        return Ok(Vec::new());
    };
    ctx.check().at(Stage::Undo)?;
    let archive = Archive::open(ctx, first, Stage::Undo)?;
    let mut missing = Vec::with_capacity(paths.len());
    for path in paths {
        missing.push(match archive.provider.stat(path) {
            Ok(_) => false,
            Err(error) if error.kind() == ErrorKind::NotFound => true,
            Err(error) => return Err(Failed::new(Stage::Undo, error)),
        });
    }
    let is_dir = kind == CreateKind::Dir;
    let new: Vec<_> = paths
        .iter()
        .zip(&missing)
        .filter(|(_, missing)| **missing)
        .map(|(path, _)| (path.clone(), is_dir))
        .collect();
    if !new.is_empty() {
        make(ctx, &archive, &new)?;
    }
    Ok(missing)
}

/// Takes those of the folders `dirs`, all of one archive and each after the folder it is in, out of
/// it that have nothing in them but one another, and gives them, the last first. One that has more
/// stays, and is told of.
pub(crate) fn remove_empty(ctx: &mut Ctx<'_>, dirs: &[VPath]) -> Result<Vec<VPath>, Failed> {
    ctx.check().at(Stage::Undo)?;
    let mut going = Vec::new();
    let mut full = Vec::new();
    for dir in dirs.iter().rev() {
        let provider = ctx.provider(dir).at(Stage::Undo)?;
        let left = match ctx.list(&*provider, dir) {
            Ok(left) => left,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(Failed::new(Stage::Undo, error)),
        };
        let goes = |entry: &Entry| {
            dir.join(&entry.name)
                .is_ok_and(|path| going.contains(&path))
        };
        if left.iter().all(goes) {
            going.push(dir.clone());
        } else {
            full.push(dir);
        }
    }
    take_out(ctx, going.clone(), Stage::Undo)?;
    for dir in full {
        ctx.warn(not_empty(dir), Some(dir), None);
    }
    Ok(going)
}

/// The failure of a folder that stays because there is something in it.
pub(crate) fn not_empty(dir: &VPath) -> Failed {
    let error = io::ErrorKind::DirectoryNotEmpty.into();
    Failed::new(Stage::Undo, Error::io("remove_dir", dir.clone(), error))
}
