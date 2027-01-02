//! Copying one file or link: write a temporary file (or link) next to the target, make it
//! durable, commit it under the final name with one rename, then copy the metadata. No partly
//! written file ever carries the final name.

use std::io::{self, SeekFrom};
use std::ops::Range;
use std::path::{Component, Path};

use rf_core::{Entry, EntryKind, Error, ErrorKind, VPath};
use rf_vfs::{Block, DataRanges, MetadataPatch, Provider, ReadStream, RenameMode, WriteStream};

use super::ahead::{self, Ahead, Large, Read};
use super::check::{self, Sum, Tally};
use super::desk::Desk;
use super::lately::Committed;
use super::partial::{self, Begun, Notes};
use super::shortcuts::{OnServer, copy_on_server};
use super::{At, COPY_CHUNK, Ctx, Failed, Temp, TempGuard};
use crate::preflight::check_path_len;
use crate::report::{FailureReason, Stage};

/// One item a transfer reads: where it is and what it is.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Source<'a> {
    /// The provider of `path`.
    pub provider: &'a dyn Provider,
    /// The item itself, never a link that is followed: in Follow mode the path the link leads
    /// to, with every link on the way resolved. Its content and its extras
    /// (`Provider::copy_extras`) are what the copy gets.
    pub path: &'a VPath,
    /// What the item at `path` is: its kind, size, times and attributes, and its identity when
    /// the provider knows it.
    pub entry: &'a Entry,
}

/// Where the copy of an item goes.
#[derive(Clone, Copy, Debug)]
struct Goal<'a> {
    /// The provider of `target`.
    dst: &'a dyn Provider,
    target: &'a VPath,
    commit: RenameMode,
    /// See [`copy_file`].
    own_folder: Option<&'a VPath>,
}

/// Copies the file or link `from` to `target` of `dst`.
///
/// The content goes to a new temporary file in the target's folder, which is flushed and
/// synced, given the source's extras (when both sides are of one provider) and times, and
/// renamed to `target` with `commit`. The holes of a sparse source stay holes where the target
/// can make them and are written as zeros where it cannot (XFER-11); either way they count as
/// copied bytes, and the content is the same. On an error, a cancel or a panic the temporary
/// file is removed (see `TempGuard`); one that cannot be removed is a `Stage::Write` warning
/// that names it (`TempLeftBehind`), and a file that was at the temporary path before is not
/// ours and is never touched. The attributes (read-only among them) are put on `target` only
/// after the commit, because Windows cannot remove a read-only temporary file. A metadata
/// failure is a warning (see `Ctx::warn_metadata`); the copy itself has worked.
///
/// A link is copied as a link: a new link at the temporary path stores what the source link
/// stores, and is committed like a file. It gets no metadata, because on Unix changing its
/// mode would change the item it leads to; the link is never opened, and the temporary link
/// that a failure leaves is removed itself, never what it leads to.
///
/// A source that is neither a regular file nor a link is refused before anything is opened
/// or created (`NotARegularFile`): a FIFO blocks a reader until a writer comes, and a device
/// can be read without end. One that turns into such an item after it was found is refused by
/// the provider's open (`Provider::open_read` of the local provider never blocks on it). A
/// temporary path longer than the OS allows is refused the same way, as `Stage::Preflight`:
/// its name is longer than a short final name, so the final path alone may fit where it does
/// not.
///
/// `own_folder` is for a move, which cannot tell for sure by identity whether the target
/// folder is the source's own folder under another path (a link to it, or a second mount of
/// it): the source's folder, where the finished temporary file is looked for just before the
/// commit. Found there, the two folders are one, the commit would put the copy over the source
/// itself and the move would then delete its only copy, so the commit is refused as
/// `Stage::Commit` and the temporary file removed.
///
/// When the job checks its copies ([`Verify`](crate::Verify)), the finished temporary file is read
/// back from its disk before it gets its name (see [`check::read_back`]). One that is not what was
/// written is removed and made again, up to [`check::TRIES`] times in all; that it had to be is a
/// `Stage::Verify` warning (`CopiedAgain`) once a copy is right.
///
/// Where there is a way to copy `from` without reading it, that is taken (see
/// [`shortcuts`](super::shortcuts)). A copy that shares the blocks of `from` is not checked: what would be
/// read is what is in `from`. That of a server would have to be fetched for it, so a job that checks its
/// copies has none made by servers.
///
/// A large file that an earlier run of the job was cut off in is gone on with where it ends, and one
/// that the app's end cuts off now stays for a later run (see [`partial`]).
pub(crate) fn copy_file(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    dst: &dyn Provider,
    target: &VPath,
    commit: RenameMode,
    own_folder: Option<&VPath>,
) -> Result<(), Failed> {
    let goal = Goal {
        dst,
        target,
        commit,
        own_folder,
    };
    copy_until_right(ctx, from, goal, None)
}

/// [`copy_file`] for a file whose first copy did not read back as it was written: `wrong` is the failure
/// of that one.
pub(super) fn copy_again(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    dst: &dyn Provider,
    target: &VPath,
    commit: RenameMode,
    own_folder: Option<&VPath>,
    wrong: Failed,
) -> Result<(), Failed> {
    let goal = Goal {
        dst,
        target,
        commit,
        own_folder,
    };
    copy_until_right(ctx, from, goal, Some(wrong))
}

/// Copies `from` until the copy is right or was made too often. `wrong` is the failure of the first one,
/// if there was one before.
fn copy_until_right(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    goal: Goal<'_>,
    mut wrong: Option<Failed>,
) -> Result<(), Failed> {
    let counted = ctx.counted();
    let mut tries = 1 + u32::from(wrong.is_some());
    loop {
        match copy_once(ctx, from, goal) {
            Err(failed) if failed.is(&FailureReason::NotTheSame) && tries < check::TRIES => {
                ctx.take_back_to(counted);
                tries += 1;
                wrong = Some(failed);
            }
            Err(failed) => return Err(failed),
            Ok(()) => {
                if let Some(failed) = wrong {
                    let made_again = failed.because(FailureReason::CopiedAgain);
                    ctx.warn(made_again, Some(from.path), Some(goal.target));
                }
                return Ok(());
            }
        }
    }
}

/// [`copy_file`], with one try at a copy that is checked.
fn copy_once(ctx: &mut Ctx<'_>, from: Source<'_>, goal: Goal<'_>) -> Result<(), Failed> {
    let Source {
        provider: src,
        path: source,
        entry,
    } = from;
    let Goal {
        dst,
        target,
        own_folder,
        ..
    } = goal;
    match entry.kind {
        EntryKind::File | EntryKind::Symlink => {}
        EntryKind::Dir | EntryKind::Other => {
            let error = Error::Unsupported(format!("not a regular file: {source}"));
            return Err(Failed::refused(
                Stage::Plan,
                error,
                FailureReason::NotARegularFile,
            ));
        }
    }
    ctx.working_on(source);
    let tmp = ctx.temp_for(target)?;
    // The temporary name is at least 29 units, longer than a short final name, so the final
    // path can fit where this one does not.
    if let Some(issue) = check_path_len(&tmp, ctx.env.naming_os) {
        return Err(Failed::issue(Stage::Preflight, issue));
    }
    if entry.kind == EntryKind::Symlink {
        let link = src.read_link(source).at(Stage::Read)?;
        dst.create_symlink(&tmp, &link).at(Stage::Write)?;
        // As for a file: only a link this call made is removed, and only the link.
        let mut guard = TempGuard::new(ctx, dst, &tmp, Some(source));
        let mut done = match own_folder {
            Some(folder) => refuse_own_folder(src, folder, &tmp, source),
            None => Ok(()),
        }
        .and_then(|()| give_name(ctx, from, goal, &tmp));
        if done
            .as_mut()
            .map_or_else(|failed| ctx.sweeps(failed, &tmp), |()| true)
        {
            guard.disarm();
        }
        return done;
    }
    // An item that is no regular file by now (a FIFO put in the file's place) is refused by
    // the open itself (`Provider::open_read`).
    let mut reader = src.open_read(source).map_err(open_failed)?;
    let (tmp, begun) = if let Some(left) = partial::take_up(ctx, from, dst, target)? {
        left
    } else if let Some(done) = shortcut_once(ctx, from, goal, &tmp) {
        return done;
    } else {
        match Begun::new(ctx, from, &mut *reader, dst, &tmp) {
            Ok(begun) => (tmp, begun),
            Err(failed) => return Err(not_begun(ctx, source, dst, &tmp, failed)),
        }
    };
    // Only now is there a file of ours at `tmp`. If `CreateNew` failed, whatever is at that
    // path is not ours and stays, but for what a server may have made.
    let mut guard = TempGuard::new(ctx, dst, &tmp, Some(source));
    let mut done = finish_copy(ctx, from, goal, reader, begun, &tmp);
    let stays = match &mut done {
        Ok(()) => true,
        Err(failed) => ctx.leaves(failed, from, &tmp),
    };
    if stays {
        guard.disarm();
    }
    done
}

/// What `failed` as the temporary file `tmp` of `source` was to be made, which goes all the same where a
/// server may have made it.
fn not_begun(
    ctx: &mut Ctx<'_>,
    source: &VPath,
    dst: &dyn Provider,
    tmp: &VPath,
    mut failed: Failed,
) -> Failed {
    if partial::is_maybe_made(dst, &failed) {
        let mut guard = TempGuard::new(ctx, dst, tmp, Some(source));
        if ctx.sweeps(&mut failed, tmp) {
            guard.disarm();
        }
    }
    failed
}

/// [`copy_once`] for a file that need not be read for it. `None` when it must be, and nothing was made.
fn shortcut_once(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    goal: Goal<'_>,
    tmp: &VPath,
) -> Option<Result<(), Failed>> {
    let dst = goal.dst;
    let made = if let Some(cloned) = ctx.shortcuts.clone_file(from, dst, tmp) {
        // That it was there at once says nothing of how fast the next file is copied.
        cloned.map(|length| ctx.pass_over(length, from.path))
    } else {
        let (before, verify) = (ctx.counted(), ctx.check.by);
        match copy_on_server(ctx, verify, from, dst, tmp) {
            OnServer::Tried(copied) => copied,
            OnServer::No { .. } => {
                ctx.take_back_to(before);
                return None;
            }
        }
    };
    let mut guard = TempGuard::new(ctx, dst, tmp, Some(from.path));
    let mut done = made.and_then(|()| {
        if dst.write_out(tmp).at(Stage::Write)?.is_some() {
            dst.flush_drive(tmp).at(Stage::Write)?;
        }
        finish_made(ctx, from, goal, tmp)
    });
    if done
        .as_mut()
        .map_or_else(|failed| ctx.sweeps(failed, tmp), |()| true)
    {
        guard.disarm();
    }
    Some(done)
}

/// The rest of the copy of the file `from`, whose temporary file `tmp` is `begun`: its content, the
/// check of it, its metadata and its name.
fn finish_copy(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    goal: Goal<'_>,
    mut reader: Box<dyn ReadStream>,
    begun: Begun,
    tmp: &VPath,
) -> Result<(), Failed> {
    let dst = goal.dst;
    // The writer is closed before the guard of the caller removes the file (Windows does not remove an
    // open file).
    let large = Large::of(ctx, from, dst, tmp);
    let filled = write_content(ctx, from, &mut *reader, begun, tmp, large)?;
    let Filled { writer, sum, notes } = filled;
    writer.finish().at(Stage::Write)?;
    drop(reader);
    if let Some(written) = sum {
        check::read_back(ctx, dst, tmp, from.path, &written).inspect_err(|failed| {
            if let Some(mut notes) = notes {
                notes.cut_off(ctx, failed);
            }
        })?;
    }
    finish_made(ctx, from, goal, tmp)
}

/// Gives the temporary file `tmp`, which has the content of `from` and is durable, all else that has, and
/// its name.
fn finish_made(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    goal: Goal<'_>,
    tmp: &VPath,
) -> Result<(), Failed> {
    dress(from, goal.dst, tmp).see_to(ctx, from, goal, tmp)?;
    if let Some(folder) = goal.own_folder {
        refuse_own_folder(from.provider, folder, tmp, from.path)?;
    }
    give_name_and_attributes(ctx, from, goal, tmp)
}

/// What went wrong as a temporary file got what its source has besides its content.
#[derive(Debug, Default)]
pub(super) struct Dressed {
    extras: Option<Error>,
    times: Option<Error>,
}

impl Dressed {
    /// Warns of it, once a server that the line to broke has had another chance. Fails once the job is
    /// cancelled.
    fn see_to(
        self,
        ctx: &mut Ctx<'_>,
        from: Source<'_>,
        goal: Goal<'_>,
        tmp: &VPath,
    ) -> Result<(), Failed> {
        if let Some(error) = self.extras {
            ctx.warn_metadata(error, Some(from.path), Some(goal.target));
        }
        let times = MetadataPatch::times_of(from.entry);
        let came = self.times.map_or(Ok(()), Err);
        ctx.see_to_metadata((goal.dst, tmp), &times, came, from.path, goal.target)
            .at(Stage::Metadata)
    }
}

/// Gives the finished temporary file `tmp` of `dst` what `from` has besides its content, but for the
/// attributes, which it gets once it has its name.
pub(super) fn dress(from: Source<'_>, dst: &dyn Provider, tmp: &VPath) -> Dressed {
    Dressed {
        extras: give_extras(from.provider, from.path, dst, tmp).err(),
        times: dst
            .set_metadata(tmp, &MetadataPatch::times_of(from.entry))
            .err(),
    }
}

/// Gives the finished temporary file `tmp` its name (see [`give_name`]), and then its attributes.
fn give_name_and_attributes(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    goal: Goal<'_>,
    tmp: &VPath,
) -> Result<(), Failed> {
    give_name(ctx, from, goal, tmp)?;
    let Goal { dst, target, .. } = goal;
    if let Err(error) = dst.set_metadata(target, &MetadataPatch::attributes_of(from.entry)) {
        ctx.warn_metadata(error, Some(from.path), Some(target));
    }
    Ok(())
}

/// Gives the temporary file `temp`, which the hands of the job have made of `from` and which is
/// `dressed`, the name `target` of `dst`: the end of what [`copy_file`] does.
pub(super) fn name_made(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    dst: &dyn Provider,
    target: &VPath,
    commit: RenameMode,
    own_folder: Option<&VPath>,
    (mut temp, dressed): (Temp, Dressed),
) -> Result<(), Failed> {
    let goal = Goal {
        dst,
        target,
        commit,
        own_folder,
    };
    let mut done = dressed
        .see_to(ctx, from, goal, temp.path())
        .and_then(|()| match own_folder {
            Some(folder) => refuse_own_folder(from.provider, folder, temp.path(), from.path),
            None => Ok(()),
        })
        .and_then(|()| give_name_and_attributes(ctx, from, goal, temp.path()));
    let stays = match &mut done {
        Ok(()) => true,
        Err(failed) => ctx.sweeps(failed, temp.path()),
    };
    if stays {
        temp.disarm();
    }
    done
}

/// Gives the finished temporary file `temp` its final name, and remembers it for as long as the drive
/// may not have kept that. A server can answer with an error and have done it: that is seen here, or
/// once it is there again (`Ctx::went_through`).
fn give_name(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    goal: Goal<'_>,
    temp: &VPath,
) -> Result<(), Failed> {
    let Goal {
        dst,
        target,
        commit,
        ..
    } = goal;
    let over = match commit {
        RenameMode::Replace => dst.stat(target).ok(),
        RenameMode::NoReplace => None,
    };
    // The copy took its time: what gives way in a sync is looked at once more.
    let (commit, sent) = if commit == RenameMode::Replace && ctx.sync.is_some() {
        if !ctx.still_gives_way(dst, target)? {
            (RenameMode::NoReplace, None)
        } else if ctx.replaced_goes_to_trash(target) {
            (RenameMode::NoReplace, ctx.send(dst, target)?)
        } else {
            (commit, None)
        }
    } else {
        (commit, None)
    };
    let file = Committed {
        source: from.path.clone(),
        entry: from.entry.clone(),
        target: target.clone(),
        temp: temp.clone(),
        commit,
        over,
    };
    if let Err(error) = dst.rename(temp, target, commit)
        && !file.is_named_after(&error, dst)
    {
        if let Some(sent) = sent {
            ctx.give_back(dst, sent);
        }
        ctx.lately.unsure(file);
        return Err(Failed::new(Stage::Commit, error));
    }
    if let Some(sent) = sent {
        ctx.gave_way(sent);
    }
    ctx.lately.file(file);
    Ok(())
}

/// Gives `to` of `dst`, which the job has just made for `from` of `src`, what `from` has besides its
/// content, times and attributes: all of it within one provider, and what another one can keep of
/// it (`Extras`) across two.
pub(crate) fn give_extras(
    src: &dyn Provider,
    from: &VPath,
    dst: &dyn Provider,
    to: &VPath,
) -> rf_core::Result<()> {
    if src.scheme() == dst.scheme() {
        return dst.copy_extras(from, to);
    }
    let extras = src.extras(from);
    if extras.is_empty() {
        return Ok(());
    }
    dst.put_extras(to, &extras)
}

/// Refuses `from`, which is `depth` folders below an item of the job, when it is a link of an archive
/// that may lead out of the folder the job writes to (`UnsafeLink`, see [`leads_out`]).
pub(crate) fn check_link(from: Source<'_>, depth: usize) -> Result<(), Failed> {
    if from.entry.kind != EntryKind::Symlink || !from.provider.keeps_links_inside() {
        return Ok(());
    }
    let link = from.provider.read_link(from.path).at(Stage::Read)?;
    if !leads_out(&link.target, depth) {
        return Ok(());
    }
    let error = Error::Unsupported(format!(
        "{} leads out of the folder it is unpacked to",
        from.path
    ));
    Err(Failed::refused(
        Stage::Read,
        error,
        FailureReason::UnsafeLink,
    ))
}

/// Whether a link to `target`, in a folder `depth` folders below the one a job writes to, may lead
/// out of that one.
///
/// It stays in it when it goes up no more than `depth` times, and first of all: every folder on the
/// way up is one the job made or found there, while a `..` behind a name leaves a folder that may be
/// a link itself.
fn leads_out(target: &Path, depth: usize) -> bool {
    let mut up = 0;
    let mut down = false;
    for part in target.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if !down => up += 1,
            // Windows may take a name of nothing but dots and spaces for one of them.
            Component::Normal(name)
                if cfg!(windows) && name.to_string_lossy().trim_matches(['.', ' ']).is_empty() =>
            {
                return true;
            }
            Component::Normal(_) => down = true,
            Component::ParentDir | Component::Prefix(_) | Component::RootDir => return true,
        }
    }
    up > depth
}

/// Fails as `Stage::Commit` (`OntoItself`) when the temporary file `tmp` of the copy of
/// `source` is in the folder `folder` of `src` too: the target folder and `folder` are then one
/// folder under two paths. A `stat` error other than `NotFound` cannot tell, and fails too.
fn refuse_own_folder(
    src: &dyn Provider,
    folder: &VPath,
    tmp: &VPath,
    source: &VPath,
) -> Result<(), Failed> {
    let Some(name) = tmp.file_name() else {
        return Ok(());
    };
    let there = folder
        .join(name)
        .map_err(|error| Failed::new(Stage::Commit, error.into()))?;
    match src.stat(&there) {
        Ok(_) => Err(onto_itself(source)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Failed::new(Stage::Commit, error)),
    }
}

/// The failure of the move of `source` into its own folder under another path.
pub(crate) fn onto_itself(source: &VPath) -> Failed {
    let error = Error::Unsupported(format!(
        "cannot move {source} onto itself: its target folder is its own folder"
    ));
    Failed::refused(Stage::Commit, error, FailureReason::OntoItself)
}

/// The smallest buffer a file is copied through.
const MIN_BUFFER: usize = 64 << 10;

/// How large a buffer the content of a file of `size` bytes goes through: no larger than it needs (at
/// least [`MIN_BUFFER`], at most [`COPY_CHUNK`]).
pub(super) fn buffer_for(size: u64) -> usize {
    usize::try_from(size).map_or(COPY_CHUNK, |size| size.clamp(MIN_BUFFER, COPY_CHUNK))
}

/// A file that has all of its content, and is still to be finished.
pub(super) struct Filled {
    pub writer: Box<dyn WriteStream>,
    /// What was written, when the job checks its copies.
    pub sum: Option<Sum>,
    /// How far it is known to be, when it takes notes of that.
    pub notes: Option<Notes>,
}

/// Copies the content of `from` from `reader` into the file that is `begun` one chunk at a time,
/// stopping at a pause or a cancel between chunks. A sparse source (`ReadStream::data_ranges`) is
/// copied range by range with holes between the ranges
/// ([`Content::sparse`]); any other one from start to end ([`Content::rest`]), and only how far that
/// one is gets noted for a later run. A file that is gone on with is copied from where it ends.
///
/// The planned size of the source decides whether the first chunk gets its own progress event,
/// and how large the buffer is ([`buffer_for`]).
/// A source that grew after the plan only takes more chunks. The content of a `large` file goes as that
/// says, unless its holes are kept.
pub(super) fn write_content(
    desk: &mut dyn Desk,
    from: Source<'_>,
    reader: &mut dyn ReadStream,
    begun: Begun,
    tmp: &VPath,
    large: Option<Large>,
) -> Result<Filled, Failed> {
    let Begun {
        mut writer,
        at,
        tally,
        notes,
    } = begun;
    let layout = if at == 0 {
        data_layout(reader, from.path)?
    } else {
        partial::skip_to(reader, at, from.path)?;
        None
    };
    let size = from.entry.size;
    let mut sink = Sink {
        desk,
        writer: &mut *writer,
        source: from.path,
        tmp,
        first_of_large: at == 0 && size > bytes(COPY_CHUNK),
        tally,
        notes: notes.filter(|_| layout.is_none()),
    };
    let copied = if let (None, Some(large)) = (&layout, large) {
        copy_large(&mut sink, reader, large)
    } else {
        let mut content = Content {
            sink: &mut sink,
            reader,
            buf: Block::new(buffer_for(size)),
        };
        match &layout {
            Some(layout) => content.sparse(layout),
            None => content.rest(),
        }
    };
    if let (Err(failed), Some(notes)) = (&copied, &mut sink.notes) {
        notes.cut_off(sink.desk, failed);
    }
    copied?;
    let Sink { tally, notes, .. } = sink;
    Ok(Filled {
        writer,
        sum: tally.map(Tally::sum),
        notes,
    })
}

/// Where the source that `reader` reads holds data, for a copy that keeps its holes; `None`
/// for a copy from start to end, with `reader` at its start. Keeping holes is best effort: a
/// source without holes, or whose stream cannot tell, fails to, or gives ranges that are not
/// [`usable`], is copied whole, which gives the same content. Only a `DataRanges` that passed
/// [`usable`] comes back.
///
/// The stream is asked before anything else. A stream without ranges, or one that fails to give
/// them, has not moved (`ReadStream::data_ranges`) and is read through as it is, without a
/// single seek, so one that cannot seek (a `/proc` file, a pipe-like FUSE file) is copied as
/// it always was. A stream that gave ranges is put back at its start, whether they are used or
/// not; one that cannot get there cannot be copied correctly, and fails.
///
/// The length comes with the ranges, from the open stream, never from the path, which an app
/// can have given to another file by now. What the source gains after it lies past the length,
/// where [`Content::sparse`] copies it as [`Content::rest`] would.
fn data_layout(reader: &mut dyn ReadStream, source: &VPath) -> Result<Option<DataRanges>, Failed> {
    let Ok(Some(found)) = reader.data_ranges() else {
        return Ok(None);
    };
    reader
        .rewind()
        .map_err(|e| Failed::new(Stage::Read, Error::io("read", source.clone(), e)))?;
    Ok(usable(&found.ranges, found.len).then_some(found))
}

/// Whether `ranges` keep the promises of `ReadStream::data_ranges` for a source of `len` bytes:
/// each range holds data (it ends after it starts), lies within `len`, and starts where the one
/// before it ended or later. An answer that breaks any of them is not used at all, never in
/// part: a range moved or cut to fit could turn data into a hole.
fn usable(ranges: &[Range<u64>], len: u64) -> bool {
    ranges
        .iter()
        .all(|range| range.start < range.end && range.end <= len)
        && ranges.windows(2).all(|pair| pair[0].end <= pair[1].start)
}

/// Copies the content of a large file, from where `reader` is to its end, as `large` says. What a disk
/// does not take so goes as that of any file.
fn copy_large(
    sink: &mut Sink<'_>,
    reader: &mut dyn ReadStream,
    large: Large,
) -> Result<(), Failed> {
    let direct = large.direct.filter(|_| {
        let (read, written) = (reader.go_direct(), sink.writer.go_direct());
        read || written
    });
    let block = direct.unwrap_or(COPY_CHUNK);
    if large.ahead
        && let Some(copied) = ahead::read_ahead(reader, block, |ahead| sink.take(ahead))
    {
        return copied;
    }
    Content {
        sink,
        reader,
        buf: Block::new(block),
    }
    .rest()
}

/// The content of one file on its way from the reader to its copy, through one buffer. A pause or a
/// cancel stops it between two chunks.
struct Content<'a, 'b> {
    sink: &'a mut Sink<'b>,
    reader: &'a mut dyn ReadStream,
    buf: Block,
}

/// Where the content of a file goes. Everything that is written, holes too, is counted at the desk
/// ([`Desk::count`]), so a step that fails takes all of it back.
struct Sink<'a> {
    desk: &'a mut dyn Desk,
    writer: &'a mut dyn WriteStream,
    source: &'a VPath,
    tmp: &'a VPath,
    /// Whether the next count is the first of a file larger than one chunk, which gets a
    /// progress event of its own.
    first_of_large: bool,
    /// Hashes what is written, zeros of holes too, when the copy is checked.
    tally: Option<Tally>,
    /// Notes how far the copy is, for a later run to go on from.
    notes: Option<Notes>,
}

impl Sink<'_> {
    /// Writes what is read ahead, to the end of it.
    fn take(&mut self, ahead: &Ahead) -> Result<(), Failed> {
        loop {
            self.desk.check().at(Stage::Write)?;
            match ahead.next() {
                None => {}
                Some(Ok(Read::Some(block, n))) => {
                    self.write(&block[..n])?;
                    self.keep_notes()?;
                    ahead.give_back(block);
                }
                Some(Ok(Read::End)) => return Ok(()),
                Some(Err(e)) => return Err(self.read_error(e)),
            }
        }
    }

    /// Notes how far the copy is, when it is time for that.
    fn keep_notes(&mut self) -> Result<(), Failed> {
        if let Some(notes) = &mut self.notes
            && !notes.keep(self.desk, self.writer)?
        {
            self.notes = None;
        }
        Ok(())
    }

    /// Writes `content` and counts it.
    fn write(&mut self, content: &[u8]) -> Result<(), Failed> {
        self.writer
            .write_all(content)
            .map_err(|e| Failed::new(Stage::Write, Error::io("write", self.tmp.clone(), e)))?;
        self.passed(content);
        Ok(())
    }

    /// Counts `content`, which is in the copy now, and hashes it for the check. Of a copy that is checked
    /// only half of it counts yet.
    fn passed(&mut self, content: &[u8]) {
        if let Some(notes) = &mut self.notes {
            notes.add(content);
        }
        let counted = check::written(&mut self.tally, content);
        self.count(counted);
    }

    /// Counts `n` more bytes of the source as copied.
    fn count(&mut self, n: u64) {
        let first = std::mem::take(&mut self.first_of_large);
        self.desk.count(n, self.source, first);
    }

    /// The failure of reading the source.
    fn read_error(&self, e: io::Error) -> Failed {
        Failed::new(Stage::Read, Error::io("read", self.source.clone(), e))
    }

    /// The failure of a source that ended before the data it was found with: an
    /// `UnexpectedEof` read error with the reason `SourceCutShort`.
    fn cut_short(&self) -> Failed {
        self.read_error(io::ErrorKind::UnexpectedEof.into())
            .because(FailureReason::SourceCutShort)
    }
}

impl Content<'_, '_> {
    /// Copies the rest of the reader, from where it is to its end.
    fn rest(&mut self) -> Result<(), Failed> {
        loop {
            self.sink.desk.check().at(Stage::Write)?;
            let n = match self.reader.read(&mut self.buf) {
                Ok(0) => return Ok(()),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(self.sink.read_error(e)),
            };
            self.sink.write(&self.buf[..n])?;
            self.sink.keep_notes()?;
        }
    }

    /// Copies a source laid out as `layout` says, ranges that passed [`usable`]: each gap before,
    /// between and after its ranges becomes a hole, and each range is read from its start.
    ///
    /// The ranges can be out of date by the time they are read. A source that ends before the
    /// end of a range, or before its length once the ranges are copied, fails with
    /// `UnexpectedEof` as `Stage::Read`, so that a copy longer than its source, or one cut
    /// short, is never committed. What the source has gained past its length is copied after
    /// it, as `rest` copies. The stream got back to its start before this, so a seek that fails
    /// here is an error of the stream, and fails the item too.
    fn sparse(&mut self, layout: &DataRanges) -> Result<(), Failed> {
        let mut at = 0;
        for range in &layout.ranges {
            self.hole(range.start - at)?;
            self.seek(range.start)?;
            self.exactly(range.end - range.start)?;
            at = range.end;
        }
        self.hole(layout.len - at)?;
        let now = self
            .reader
            .seek(SeekFrom::End(0))
            .map_err(|e| self.sink.read_error(e))?;
        if now < layout.len {
            return Err(self.sink.cut_short());
        }
        self.seek(layout.len)?;
        self.rest()
    }

    /// Copies the next `n` bytes of the reader; a reader that ends before them fails with
    /// `UnexpectedEof`.
    fn exactly(&mut self, mut n: u64) -> Result<(), Failed> {
        while n > 0 {
            self.sink.desk.check().at(Stage::Write)?;
            let want = usize::try_from(n).map_or(self.buf.len(), |n| n.min(self.buf.len()));
            let got = match self.reader.read(&mut self.buf[..want]) {
                Ok(0) => return Err(self.sink.cut_short()),
                Ok(got) => got,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(self.sink.read_error(e)),
            };
            self.sink.write(&self.buf[..got])?;
            n -= bytes(got);
        }
        Ok(())
    }

    /// Leaves the next `n` bytes of the copy as a hole (`WriteStream::write_hole`), or writes
    /// them as zeros where the target cannot make holes (FAT and exFAT on Windows).
    fn hole(&mut self, n: u64) -> Result<(), Failed> {
        if n == 0 {
            return Ok(());
        }
        self.sink.desk.check().at(Stage::Write)?;
        let made = self.sink.writer.write_hole(n).at(Stage::Write)?;
        if made && self.sink.tally.is_none() {
            self.sink.count(n);
            return Ok(());
        }
        // The zeros are written, or only hashed: the check reads them back.
        self.buf.fill(0);
        let mut left = n;
        loop {
            let chunk = usize::try_from(left).map_or(self.buf.len(), |n| n.min(self.buf.len()));
            if made {
                self.sink.passed(&self.buf[..chunk]);
            } else {
                self.sink.write(&self.buf[..chunk])?;
            }
            left -= bytes(chunk);
            if left == 0 {
                return Ok(());
            }
            self.sink.desk.check().at(Stage::Write)?;
        }
    }

    /// Moves the reader to `offset`.
    fn seek(&mut self, offset: u64) -> Result<(), Failed> {
        self.reader
            .seek(SeekFrom::Start(offset))
            .map(drop)
            .map_err(|e| self.sink.read_error(e))
    }
}

/// The failure of a source `Provider::open_read` could not open, as `Stage::Read`. Only the
/// open's refusal of an item that is no regular file (`rf_platform::is_not_a_regular_file`)
/// has the reason `NotARegularFile`; any other error, an `Unsupported` of a provider that
/// cannot read at all among them, has none.
pub(crate) fn open_failed(error: Error) -> Failed {
    let not_a_file = matches!(
        &error,
        Error::Io { source, .. } if rf_platform::is_not_a_regular_file(source)
    );
    let failed = Failed::new(Stage::Read, error);
    if not_a_file {
        failed.because(FailureReason::NotARegularFile)
    } else {
        failed
    }
}

/// A byte count as a `u64`; no `usize` this code sees is larger.
fn bytes(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::Duration;

    use rf_core::{ErrorKind, VPath};
    use rf_vfs::Vfs;

    use super::leads_out;
    #[cfg(unix)]
    use crate::testkit::Node;
    use crate::testkit::{Fault, FaultyProvider, temp_files, tree};
    use crate::{
        ExecEnv, ExecEvent, FailureReason, JobId, JobReport, JobSpec, NonInteractive, Outcome,
        Stage, TransferMode, TransferOptions, TransferSpec, execute, temp_name,
    };

    struct Dirs {
        _root: tempfile::TempDir,
        src: PathBuf,
        dst: PathBuf,
    }

    fn dirs() -> Dirs {
        let root = tempfile::tempdir().unwrap();
        let (src, dst) = (root.path().join("src"), root.path().join("dst"));
        std::fs::create_dir(&src).unwrap();
        std::fs::create_dir(&dst).unwrap();
        Dirs {
            _root: root,
            src,
            dst,
        }
    }

    fn v(path: &Path) -> VPath {
        VPath::local(path).unwrap()
    }

    fn copy(id: JobId, source: &Path, dest_dir: &Path, vfs: &Vfs) -> JobReport {
        copy_all(id, &[source], dest_dir, vfs)
    }

    fn copy_all(id: JobId, sources: &[&Path], dest_dir: &Path, vfs: &Vfs) -> JobReport {
        copy_in(id, sources, dest_dir, &ExecEnv::new(vfs, &NonInteractive))
    }

    fn copy_in(id: JobId, sources: &[&Path], dest_dir: &Path, env: &ExecEnv<'_>) -> JobReport {
        let sources: Vec<VPath> = sources.iter().map(|source| v(source)).collect();
        let spec = TransferSpec::into_dir(
            TransferMode::Copy,
            &sources,
            &v(dest_dir),
            TransferOptions::default(),
        )
        .unwrap();
        execute(id, &JobSpec::Transfer(spec), env)
    }

    /// Copies `a` with `faults` while another app cuts it to `len` bytes: right after the copy
    /// has read its first chunk, which a [`Fault::Hold`] on its first write holds back.
    fn copy_cut_short(d: &Dirs, a: &Path, len: u64, mut faults: Vec<Fault>) -> JobReport {
        faults.push(Fault::Hold { file: 0 });
        let p = FaultyProvider::local(faults);
        let vfs = p.vfs();
        std::thread::scope(|scope| {
            let job = scope.spawn(|| copy(JobId::generate(), a, &d.dst, &vfs));
            let held = p.wait_held(Duration::from_secs(10));
            let file = std::fs::OpenOptions::new().write(true).open(a).unwrap();
            file.set_len(len).unwrap();
            drop(file);
            p.release();
            assert!(held, "the copy never reached its first write");
            job.join().unwrap()
        })
    }

    /// Checks that `report` failed its only item reading a source that ended too early, and
    /// left nothing behind: no copy, no temporary file, no byte counted.
    fn assert_cut_short(report: &JobReport, d: &Dirs) {
        assert_eq!(report.outcome, Outcome::CompletedWithErrors);
        assert_eq!(first_failure(report), (Stage::Read, ErrorKind::Other));
        let message = &report.failures[0].message;
        let eof = std::io::Error::from(std::io::ErrorKind::UnexpectedEof).to_string();
        assert!(message.starts_with("read failed for "), "{message}");
        assert!(message.ends_with(&eof), "{message}");
        assert_eq!(report.done.bytes, 0);
        assert_eq!(tree(&d.dst), BTreeMap::new());
    }

    fn first_failure(report: &JobReport) -> (Stage, ErrorKind) {
        (report.failures[0].stage, report.failures[0].kind)
    }

    #[test]
    fn a_link_leads_out_when_it_may_go_above_where_it_started() {
        let inside = [
            ("a", 0),
            ("a/b", 0),
            ("./a", 0),
            ("...a", 0),
            ("..", 1),
            ("../a", 1),
            ("./.././../a/b", 2),
        ];
        for (target, depth) in inside {
            assert!(!leads_out(Path::new(target), depth), "{target}");
        }
        let outside = [
            ("..", 0),
            ("../a", 0),
            ("../..", 1),
            // By where `a` leads, which may be anywhere.
            ("a/..", 5),
            ("../a/../b", 5),
            ("/", 5),
            ("/a", 5),
        ];
        for (target, depth) in outside {
            assert!(leads_out(Path::new(target), depth), "{target}");
        }
        let windows = [
            r"C:\a",
            "C:a",
            "C:",
            r"\a",
            r"\\server\share\a",
            r"\\?\C:\a",
            r"..\..",
            r"a\..",
            "... ",
            ".. /a",
            "a/ ./b",
        ];
        for target in windows {
            let out = leads_out(Path::new(target), 1);
            assert_eq!(out, cfg!(windows), "{target}");
        }
    }

    #[test]
    fn a_failed_file_adds_no_bytes() {
        let d = dirs();
        let (a, b) = (d.src.join("a.bin"), d.src.join("b.bin"));
        std::fs::write(&a, vec![1; 3 << 20]).unwrap();
        std::fs::write(&b, vec![2; 5_000]).unwrap();
        // Two whole chunks of `a` are written and counted before its third write fails.
        let p = FaultyProvider::local(vec![Fault::FailWrite {
            file: 0,
            after: 2 << 20,
        }]);
        let report = copy_all(JobId::generate(), &[&a, &b], &d.dst, &p.vfs());
        assert_eq!(report.outcome, Outcome::CompletedWithErrors);
        assert_eq!(first_failure(&report), (Stage::Write, ErrorKind::Other));
        assert_eq!((report.done.files, report.done.bytes), (1, 5_000));
        assert_eq!(report.planned.bytes, (3 << 20) + 5_000);
        assert_eq!(tree(&d.dst).into_keys().collect::<Vec<_>>(), ["b.bin"]);
    }

    /// The holes a sparse copy counted go back with the rest when it fails: the progress shows
    /// them counted, the report has taken them back.
    #[test]
    fn a_failed_sparse_file_takes_back_its_holes() {
        let d = dirs();
        let (a, b) = (d.src.join("a.bin"), d.src.join("b.bin"));
        let mut content = vec![0; 3 << 20];
        content[2 << 20..].fill(2);
        std::fs::write(&a, &content).unwrap();
        std::fs::write(&b, vec![3; 5_000]).unwrap();
        // The leading hole is the first count of a large file, so it gets a progress event of
        // its own; then the first write of the range fails.
        let p = FaultyProvider::local(vec![
            Fault::DataRanges {
                name: "a.bin".into(),
                ranges: std::iter::once(2 << 20..3 << 20).collect(),
            },
            Fault::FailWrite {
                file: 0,
                after: 1 << 19,
            },
        ]);
        let vfs = p.vfs();
        let most = Mutex::new(0);
        let on = |event: ExecEvent| {
            if let ExecEvent::Progress(progress) = event {
                let mut most = most.lock().unwrap();
                *most = (*most).max(progress.done.bytes);
            }
        };
        let env = ExecEnv::new(&vfs, &NonInteractive).on_event(&on);
        let report = copy_in(JobId::generate(), &[&a, &b], &d.dst, &env);
        assert_eq!(first_failure(&report), (Stage::Write, ErrorKind::Other));
        // Half of it: the other half counts when the file is on the disk.
        assert!(
            *most.lock().unwrap() >= 1 << 20,
            "the hole was never counted"
        );
        assert_eq!((report.done.files, report.done.bytes), (1, 5_000));
        assert_eq!(tree(&d.dst).into_keys().collect::<Vec<_>>(), ["b.bin"]);
    }

    /// Where the target cannot make holes they are written as zeros: before the first range,
    /// between ranges and at the end. The copy is the same and every byte is counted.
    #[test]
    fn holes_the_target_cannot_make_are_written_as_zeros() {
        let d = dirs();
        let a = d.src.join("a.bin");
        let mut content = vec![0; 5 << 20];
        content[1 << 20..2 << 20].fill(7);
        content[3 << 20..(3 << 20) + 10].fill(9);
        std::fs::write(&a, &content).unwrap();
        let p = FaultyProvider::local(vec![
            Fault::DataRanges {
                name: "a.bin".into(),
                ranges: vec![1 << 20..2 << 20, 3 << 20..(3 << 20) + 10],
            },
            Fault::NoHoles,
        ]);
        let report = copy(JobId::generate(), &a, &d.dst, &p.vfs());
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(
            (report.planned.bytes, report.done.bytes),
            (5 << 20, 5 << 20)
        );
        assert_eq!(std::fs::read(d.dst.join("a.bin")).unwrap(), content);
    }

    /// Ranges that are out of order, overlap, hold nothing or reach past the end of the source
    /// are not used, not even in part: the file is copied whole and comes out the same. Used,
    /// each of them would have turned some of the data into a hole of zeros.
    #[test]
    fn ranges_that_break_their_promises_are_not_used() {
        let d = dirs();
        let bad = [
            ("unsorted", vec![50..60, 10..20]),
            ("overlapping", vec![0..30, 20..40]),
            ("empty", vec![0..10, 30..30, 50..60]),
            (
                "backwards",
                vec![0..10, std::ops::Range { start: 40, end: 30 }],
            ),
            ("past-the-end", vec![0..10, 90..200]),
        ];
        let content: Vec<u8> = (1..=100).collect();
        let mut faults = Vec::new();
        let mut sources = Vec::new();
        for (name, ranges) in bad {
            let source = d.src.join(name);
            std::fs::write(&source, &content).unwrap();
            sources.push(source);
            faults.push(Fault::DataRanges {
                name: name.into(),
                ranges,
            });
        }
        let p = FaultyProvider::local(faults);
        let sources: Vec<&Path> = sources.iter().map(PathBuf::as_path).collect();
        let report = copy_all(JobId::generate(), &sources, &d.dst, &p.vfs());
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        for source in sources {
            let copy = d.dst.join(source.file_name().unwrap());
            assert_eq!(std::fs::read(&copy).unwrap(), content, "{}", copy.display());
        }
    }

    /// A stream that cannot seek (a `/proc` file, a pipe-like FUSE file) and has no ranges is
    /// read through without a single seek, as a copy always read it.
    #[test]
    fn a_stream_that_cannot_seek_is_copied_whole() {
        let d = dirs();
        let a = d.src.join("a.bin");
        let content: Vec<u8> = (0..=255).cycle().take(3 << 20).collect();
        std::fs::write(&a, &content).unwrap();
        let p = FaultyProvider::local(vec![Fault::FailSeek {
            name: "a.bin".into(),
        }]);
        let report = copy(JobId::generate(), &a, &d.dst, &p.vfs());
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(std::fs::read(d.dst.join("a.bin")).unwrap(), content);
    }

    /// A stream that gave ranges but cannot get back to its start fails the read: neither a
    /// sparse nor a whole copy could be made of it correctly, and nothing is committed.
    #[test]
    fn a_stream_with_ranges_that_cannot_seek_back_fails_the_read() {
        let d = dirs();
        let a = d.src.join("a.bin");
        std::fs::write(&a, vec![1; 100]).unwrap();
        let p = FaultyProvider::local(vec![
            Fault::DataRanges {
                name: "a.bin".into(),
                ranges: vec![0..10, 50..100],
            },
            Fault::FailSeek {
                name: "a.bin".into(),
            },
        ]);
        let report = copy(JobId::generate(), &a, &d.dst, &p.vfs());
        assert_eq!(first_failure(&report), (Stage::Read, ErrorKind::Other));
        let message = &report.failures[0].message;
        assert!(message.ends_with("injected seek failure"), "{message}");
        assert_eq!(report.done.bytes, 0);
        assert_eq!(tree(&d.dst), BTreeMap::new());
    }

    /// A source cut short inside a range after its ranges were taken fails the read: no copy is
    /// committed, and no byte is counted.
    #[test]
    fn a_source_cut_short_inside_a_range_fails_the_read() {
        let d = dirs();
        let a = d.src.join("a.bin");
        std::fs::write(&a, vec![1; 100]).unwrap();
        let ranges = Fault::DataRanges {
            name: "a.bin".into(),
            ranges: vec![0..10, 50..100],
        };
        assert_cut_short(&copy_cut_short(&d, &a, 60, vec![ranges]), &d);
    }

    /// A source cut short inside its last hole fails the read too, once that hole is written:
    /// the copy would be longer than the source.
    #[test]
    fn a_source_cut_short_inside_its_last_hole_fails_the_read() {
        let d = dirs();
        let a = d.src.join("a.bin");
        std::fs::write(&a, vec![1; 100]).unwrap();
        let ranges = Fault::DataRanges {
            name: "a.bin".into(),
            ranges: std::iter::once(0..10).collect(),
        };
        assert_cut_short(&copy_cut_short(&d, &a, 50, vec![ranges]), &d);
    }

    #[test]
    fn a_taken_temp_name_is_never_removed() {
        let d = dirs();
        std::fs::write(d.src.join("a.txt"), "new").unwrap();
        let id = JobId(7);
        let taken = d.dst.join(temp_name(id, 0));
        std::fs::write(&taken, "not ours").unwrap();
        let report = copy(id, &d.src.join("a.txt"), &d.dst, &Vfs::with_local());
        assert_eq!(
            first_failure(&report),
            (Stage::Write, ErrorKind::AlreadyExists)
        );
        assert_eq!(std::fs::read_to_string(&taken).unwrap(), "not ours");
        assert!(!d.dst.join("a.txt").exists());
    }

    /// The target is free when the item is planned and taken by another program before the
    /// commit: the commit must fail instead of replacing it, and the copy's temporary file
    /// must go.
    #[test]
    fn a_target_made_during_the_copy_fails_the_commit_and_keeps_its_content() {
        let d = dirs();
        std::fs::write(d.src.join("a.txt"), "new").unwrap();
        let p = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
        let vfs = p.vfs();
        let report = std::thread::scope(|scope| {
            let job = scope.spawn(|| copy(JobId::generate(), &d.src.join("a.txt"), &d.dst, &vfs));
            let held = p.wait_held(Duration::from_secs(10));
            std::fs::write(d.dst.join("a.txt"), "theirs").unwrap();
            p.release();
            assert!(held, "the copy never reached its first write");
            job.join().unwrap()
        });
        assert_eq!(report.outcome, Outcome::CompletedWithErrors);
        assert_eq!(
            first_failure(&report),
            (Stage::Commit, ErrorKind::AlreadyExists)
        );
        assert_eq!(
            std::fs::read_to_string(d.dst.join("a.txt")).unwrap(),
            "theirs"
        );
        assert_eq!(temp_files(&d.dst), Vec::<String>::new());
        assert_eq!((report.done.files, report.skipped), (0, 0));
    }

    #[test]
    fn a_panic_is_reported_and_its_temp_file_removed() {
        let d = dirs();
        std::fs::write(d.src.join("a.txt"), "a").unwrap();
        let p = FaultyProvider::local(vec![Fault::Panic { file: 0 }]);
        let report = copy(JobId::generate(), &d.src.join("a.txt"), &d.dst, &p.vfs());
        assert_eq!(report.outcome, Outcome::Aborted);
        assert_eq!(first_failure(&report), (Stage::Internal, ErrorKind::Other));
        assert_eq!(report.failures[0].message, "internal error: injected panic");
        assert_eq!(tree(&d.dst), BTreeMap::new());
    }

    /// A socket stands in for every item that is no file, folder or link: opening it for data
    /// would fail, so a refusal at `Stage::Plan` shows it was never opened.
    #[cfg(unix)]
    #[test]
    fn a_special_file_is_never_opened() {
        let d = dirs();
        let socket = d.src.join("sock");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let report = copy(JobId::generate(), &socket, &d.dst, &Vfs::with_local());
        assert_eq!(
            first_failure(&report),
            (Stage::Plan, ErrorKind::Unsupported)
        );
        assert_eq!(report.planned, crate::Totals::default());
        assert_eq!(tree(&d.dst), BTreeMap::new());
    }

    /// A link is counted as a file of no bytes and copied as a link: nothing is opened for
    /// writing, and what it leads to is not read.
    #[cfg(unix)]
    #[test]
    fn a_link_source_is_copied_as_a_link_without_opening_anything() {
        let d = dirs();
        std::fs::write(d.src.join("a.txt"), "a").unwrap();
        std::os::unix::fs::symlink("a.txt", d.src.join("link")).unwrap();
        let p = FaultyProvider::local(vec![]);
        let report = copy(JobId::generate(), &d.src.join("link"), &d.dst, &p.vfs());
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        let one_link = crate::Totals {
            files: 1,
            dirs: 0,
            bytes: 0,
        };
        assert_eq!((report.planned, report.done), (one_link, one_link));
        assert_eq!(p.opened_writes(), 0);
        assert_eq!(
            tree(&d.dst),
            BTreeMap::from([("link".to_string(), Node::Link("a.txt".into()))])
        );
        assert_eq!(report.outputs, [v(&d.dst.join("link"))]);
    }

    /// A link that cannot be committed is removed, and only the link: the file it leads to is
    /// still there.
    #[cfg(unix)]
    #[test]
    fn a_link_that_fails_its_commit_is_removed_itself() {
        let d = dirs();
        std::fs::write(d.dst.join("keep.txt"), "keep").unwrap();
        std::os::unix::fs::symlink(d.dst.join("keep.txt"), d.src.join("link")).unwrap();
        let p = FaultyProvider::local(vec![Fault::FailRename { call: 0 }]);
        let report = copy(JobId::generate(), &d.src.join("link"), &d.dst, &p.vfs());
        assert_eq!(first_failure(&report), (Stage::Commit, ErrorKind::Other));
        assert_eq!(
            tree(&d.dst),
            BTreeMap::from([("keep.txt".to_string(), Node::File(b"keep".to_vec()))])
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_target_folder_reached_through_a_link_is_accepted() {
        let d = dirs();
        std::fs::write(d.src.join("a.txt"), "a").unwrap();
        let link = d.dst.with_file_name("dst-link");
        std::os::unix::fs::symlink(&d.dst, &link).unwrap();
        let report = copy(
            JobId::generate(),
            &d.src.join("a.txt"),
            &link,
            &Vfs::with_local(),
        );
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(std::fs::read_to_string(d.dst.join("a.txt")).unwrap(), "a");
    }

    /// Only the open's refusal of an item that is no regular file gets `NotARegularFile`; any
    /// other `Unsupported`, as of a provider that cannot read at all, has no reason.
    #[test]
    fn only_an_open_that_found_no_regular_file_says_so() {
        let d = dirs();
        let path = v(&d.src.join("a.txt"));
        let refused = rf_platform::not_a_regular_file();
        let failed = super::open_failed(rf_core::Error::io("open_read", path.clone(), refused));
        assert_eq!(
            (failed.stage, failed.reason.as_deref()),
            (Stage::Read, Some(&FailureReason::NotARegularFile))
        );
        let others = [
            rf_core::Error::Unsupported("open_read is not supported".into()),
            rf_core::Error::io("open_read", path, std::io::ErrorKind::Unsupported.into()),
        ];
        for error in others {
            assert_eq!(error.kind(), ErrorKind::Unsupported);
            let failed = super::open_failed(error);
            assert_eq!((failed.stage, failed.reason), (Stage::Read, None));
        }
    }
}
