//! What a run of a transfer finds done by the runs before it, which were cut off (XFER-10): it passes
//! it over without a question, and does what is left of it.

use std::collections::HashMap;
use std::io::{self, Read};
use std::time::{Duration, SystemTime};

use rf_core::{Entry, EntryKind, Error, ErrorKind, VPath};
use rf_vfs::{MetadataPatch, NameFolding, Provider, RenameMode};

use super::{Place, Walk, existing_at, holds, is_same_item};
use crate::conflict::{Decision, MTIME_TOLERANCE, decide};
use crate::copies::{Compared, same_file};
use crate::exec::file::Source;
use crate::exec::scan::joined;
use crate::exec::{At, COPY_CHUNK, Ctx, Failed};
use crate::preflight::FsKind;
use crate::report::Stage;
use crate::spec::{Resumes, TransferItem};

/// How far the clock that files get their times from may be behind the one a job is dated by: a tick of
/// the system.
const FILE_CLOCK_LAG: Duration = Duration::from_millis(20);

/// What is known of the runs before this one.
#[derive(Debug)]
pub(crate) struct Again {
    /// When the first of them was asked for.
    since: SystemTime,
    /// The numbered names they gave, for each source.
    named: HashMap<VPath, Vec<VPath>>,
}

impl Again {
    pub(crate) fn new(before: &Resumes) -> Again {
        let mut named: HashMap<VPath, Vec<VPath>> = HashMap::new();
        for item in &before.named {
            named
                .entry(item.source.clone())
                .or_default()
                .push(item.target.clone());
        }
        Again {
            since: before.since,
            named,
        }
    }

    /// The numbered name `source` got in the folder of `target`, the last one if it got several.
    fn name_of(&self, source: &VPath, target: &VPath) -> Option<&VPath> {
        let folder = target.parent();
        self.named
            .get(source)?
            .iter()
            .rfind(|path| path.parent() == folder)
    }
}

/// Where `from`, which goes to `target`, is or goes as an earlier run says; `None` when that says
/// nothing of it and the rules for any item hold.
///
/// - It got a numbered name, and that is free: it goes there.
/// - It is at its target or at its numbered name already ([`Place::There`]): a file of its size and
///   time that the system has seen change since the job was asked for, or a link to the same. A file
///   that was there before, or on a disk that does not tell, is compared first, byte by byte, and so is
///   what a move takes away.
/// - It is a folder that got a numbered name: what is in it goes there.
///
/// What this run itself has put there is another item (`a/report.txt` and `b/report.txt`), and so is
/// what a move leaves where it is by the policy of the job.
pub(super) fn found(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    from: Source<'_>,
    dst: &dyn Provider,
    target: &VPath,
) -> Result<Option<Place>, Failed> {
    let Some(again) = &ctx.runs.again else {
        return Ok(None);
    };
    if let Some(path) = again.name_of(from.path, target).cloned() {
        match existing_at(dst, &path)? {
            None => {
                return Ok(Some(Place::At {
                    path,
                    commit: RenameMode::NoReplace,
                }));
            }
            Some(existing) if existing.kind == EntryKind::Dir && is_dir(from.entry) => {
                return Ok(Some(Place::Merge(path)));
            }
            Some(existing) => {
                if is_there(ctx, walk, from, dst, &path, &existing)? {
                    return Ok(Some(Place::There(path)));
                }
            }
        }
    }
    let Some(existing) = existing_at(dst, target)? else {
        return Ok(None);
    };
    let there = is_there(ctx, walk, from, dst, target, &existing)?;
    Ok(there.then(|| Place::There(target.clone())))
}

fn is_dir(entry: &Entry) -> bool {
    entry.kind == EntryKind::Dir
}

/// Whether `existing`, at `path` of `dst`, is what an earlier run made of `from`. A file that is gets
/// its attributes if that run ended before it had them.
fn is_there(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    from: Source<'_>,
    dst: &dyn Provider,
    path: &VPath,
    existing: &Entry,
) -> Result<bool, Failed> {
    if ctx.is_own_item(path, walk.fs)
        || is_same_item(from, path, existing, walk.fs)
        || holds(ctx, path, existing, from, walk.fs)
    {
        return Ok(false);
    }
    let left_there = || decide(walk.conflict, from.entry, existing) == Decision::Skip;
    if walk.moving && left_there() {
        return Ok(false);
    }
    match (from.entry.kind, existing.kind) {
        (EntryKind::File, EntryKind::File) => {
            if same_file(existing, from.entry) != Compared::Same {
                return Ok(false);
            }
            let made = |again: &Again| dst.changed(path).is_some_and(|at| at >= again.since);
            if !walk.moving && ctx.runs.again.as_ref().is_some_and(made) {
                ctx.pass_over(from.entry.size, from.path);
            } else if !same_content(ctx, from, dst, path)? {
                return Ok(false);
            }
            let attributes = MetadataPatch::attributes_of(from.entry);
            if attributes != MetadataPatch::attributes_of(existing)
                && let Err(error) = dst.set_metadata(path, &attributes)
            {
                ctx.warn_metadata(error, Some(from.path), Some(path));
            }
            Ok(true)
        }
        (EntryKind::Symlink, EntryKind::Symlink) => {
            let ours = from.provider.read_link(from.path).at(Stage::Read)?;
            let theirs = dst.read_link(path).at(Stage::Conflict)?;
            Ok(ours.target == theirs.target)
        }
        _ => Ok(false),
    }
}

/// Whether `existing`, at `target`, has come there or changed since the first run of the job was asked
/// for: the user's work on a copy that run made, or what it has moved there from another item of the
/// job. What the policy says of what was there before is not about it.
pub(super) fn is_newer_than_job(
    ctx: &Ctx<'_>,
    walk: &Walk,
    target: &VPath,
    existing: &Entry,
) -> bool {
    let Some(again) = &ctx.runs.again else {
        return false;
    };
    let changed = ctx
        .provider(target)
        .ok()
        .and_then(|dst| dst.changed(target));
    // When in doubt it is, and is not written over without a question.
    let since = |at: Option<SystemTime>| {
        at.and_then(|at| at.checked_add(FILE_CLOCK_LAG))
            .is_some_and(|at| at >= again.since)
    };
    // Two items of a move that go to one name, or did before the first run moved one of them: what
    // that moved cannot be told where the disk does not say when a file changed.
    let may_be_two = walk.joins
        || (walk.fs.case_insensitive() && !NameFolding::of(ctx.env.naming_os).ignores_case());
    let of_two = ctx.own_items.is_some() || (may_be_two && changed.is_none());
    since(changed) || since(existing.modified) || (walk.moving && of_two)
}

/// Whether the file `path` of `dst` holds what `from` does. What is read counts as work on `from`,
/// and is taken back when it does not.
pub(super) fn same_content(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    dst: &dyn Provider,
    path: &VPath,
) -> Result<bool, Failed> {
    let counted = ctx.counted();
    ctx.check.now = true;
    let same = compare(ctx, from, dst, path);
    ctx.check.now = false;
    if !matches!(same, Ok(true)) {
        ctx.take_back_to(counted);
    }
    same
}

fn compare(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    dst: &dyn Provider,
    path: &VPath,
) -> Result<bool, Failed> {
    let mut ours = from.provider.open_read(from.path).at(Stage::Read)?;
    let mut theirs = dst.open_read_back(path).at(Stage::Verify)?;
    let (mut a, mut b) = (vec![0; COPY_CHUNK], vec![0; COPY_CHUNK]);
    let mut first = true;
    loop {
        ctx.check().at(Stage::Verify)?;
        let read = fill(&mut *ours, &mut a)
            .map_err(|e| Failed::new(Stage::Read, Error::io("read", from.path.clone(), e)))?;
        let there = fill(&mut *theirs, &mut b)
            .map_err(|e| Failed::new(Stage::Verify, Error::io("verify", path.clone(), e)))?;
        if a[..read] != b[..there] {
            return Ok(false);
        }
        if read == 0 {
            return Ok(true);
        }
        ctx.add_bytes(read as u64, from.path, first && read == COPY_CHUNK);
        first = false;
    }
}

/// Reads until `buffer` is full or `reader` ends, and gives how much it got.
fn fill(reader: &mut (impl Read + ?Sized), buffer: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buffer.len() {
        match reader.read(&mut buffer[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

/// Where an earlier run of a move has put the item of the job `item`: its source is gone, from a
/// folder that is still there, and something is at its target, under a name with its letters joined if
/// the job may have joined them (`compose`): there first if it did on such a disk, coming from another.
/// `None` when it is still to be moved, or gone without a trace.
pub(in crate::exec) fn was_moved(
    ctx: &Ctx<'_>,
    item: &TransferItem,
    compose: bool,
) -> Option<VPath> {
    let again = ctx.runs.again.as_ref()?;
    let src = ctx.provider(&item.source).ok()?;
    let gone = src
        .stat(&item.source)
        .is_err_and(|error| error.kind() == ErrorKind::NotFound);
    if !gone {
        return None;
    }
    // The folder of a drive that is not there now is gone too.
    let left = src.stat(&item.source.parent()?).ok()?;
    let mut places = vec![item.target.clone()];
    if compose && let Some(whole) = joined(&item.target) {
        let folder = item.target.parent()?;
        let dst = ctx.provider(&folder).ok()?;
        let renamed = matches!(
            (left.volume_id, dst.stat(&folder).ok()?.volume_id),
            (Some(from), Some(to)) if from == to
        );
        let joins =
            !renamed && FsKind::from_fs_name(dst.fs_name(&folder).as_deref()).windows_names();
        places.insert(usize::from(!joins), whole);
    }
    let named = again.name_of(&item.source, &item.target).cloned();
    let mut places = named.into_iter().chain(places);
    places.find(|path| ctx.provider(path).and_then(|dst| dst.stat(path)).is_ok())
}

/// How much room `source`, which `entry` describes and which takes `size` bytes, still needs where
/// `target` is: none when an earlier run has put it there, and what is left of a file that run was in
/// the middle of.
pub(in crate::exec) fn still_needs(
    ctx: &Ctx<'_>,
    source: &VPath,
    size: u64,
    entry: &Entry,
    target: &VPath,
) -> u64 {
    let Some(again) = ctx.runs.again.as_ref().filter(|_| size > 0) else {
        return size;
    };
    if let Some(left) = ctx.runs.left.iter().find(|left| left.source == *source) {
        return size.saturating_sub(left.end);
    }
    let named = again.name_of(source, target).unwrap_or(target);
    let there = ctx
        .provider(named)
        .and_then(|dst| dst.stat(named))
        .is_ok_and(|found| same_file(&found, entry) == Compared::Same);
    if there { 0 } else { size }
}

/// Whether the folder `path` of `dst`, which this run merges into, was made by an earlier run that
/// had not finished it: it is no older than the job. A finished one has the time its source was made,
/// where the system lets it have one.
pub(super) fn made_before(ctx: &Ctx<'_>, dst: &dyn Provider, path: &VPath) -> bool {
    let Some(again) = &ctx.runs.again else {
        return false;
    };
    let made = dst.stat(path).ok().and_then(|found| found.created);
    made.and_then(|made| made.checked_add(MTIME_TOLERANCE))
        .is_some_and(|made| made >= again.since)
}
