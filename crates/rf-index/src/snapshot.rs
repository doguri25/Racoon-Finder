//! A [`Store`] in a file, so that the names are there at once when the app starts again.
//!
//! The file is a cache: whatever is wrong with it, it is deleted and the folder is read anew. It has what
//! tells it apart, the [`Header`], the columns of the store block by block, all numbers with their lower
//! byte first, and at the end a digest (xxh3) of everything before. Nothing that it says is trusted before
//! that is checked, and no memory is taken for more than the file has.
//!
//! What is gone from the store is not written. The names of files are private: on Unix only the user may
//! read it, and on Windows it is in the folder of the user.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use xxhash_rust::xxh3::{Xxh3Default, xxh3_64};

use crate::names::{from_raw, raw};
use crate::store::{BLOCK, Block, NONE, Store};

/// What the file begins with.
const MAGIC: [u8; 8] = *b"names\r\n\0";

/// It goes up when the file has another form, and when names are folded otherwise. Every version has its
/// digest at the end.
const VERSION: u32 = 1;

/// The fewest bytes that an item takes: the 0 behind its name and the columns.
const LEAST: u64 = 1 + 4 * 4 + 2;

/// What a snapshot is of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub root: PathBuf,
    /// The id of the volume (`rf_platform::Mount::id`): another disk may be in the same place.
    pub volume: String,
    /// What was left out, as a hash.
    pub rules: u64,
    /// The folders that the user had left out, as a hash. With others the store is still of use, but may
    /// not have all.
    pub left_out: u64,
    /// When all folders were looked at last.
    pub checked: Option<SystemTime>,
    /// How far the journal of the file system was read for what the store holds: the number of the last
    /// change, and the id of the journal.
    pub mark: Option<(u64, [u8; 16])>,
    /// The folders that could not be read, by their paths.
    pub closed: Vec<PathBuf>,
}

/// Why there is no store to be had from a file. All but the first and the last were deleted.
#[derive(Debug)]
pub enum Unusable {
    Missing,
    /// It was cut off, changed, or is something else.
    Damaged,
    /// A newer version of the app wrote it.
    Newer,
    /// It is of another volume, by other rules, or of an older version.
    Other,
    Io(io::Error),
}

impl From<io::Error> for Unusable {
    fn from(error: io::Error) -> Unusable {
        match error.kind() {
            io::ErrorKind::NotFound => Unusable::Missing,
            io::ErrorKind::UnexpectedEof => Unusable::Damaged,
            _ => Unusable::Io(error),
        }
    }
}

/// Where the snapshot of the store for `root` is in `shelf`.
pub fn file_for(shelf: &Path, root: &Path) -> PathBuf {
    shelf.join(format!("{:016x}.names", xxh3_64(&raw(root.as_os_str()))))
}

/// Where a file is written until it is whole.
fn beside(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".new");
    name.into()
}

/// Writes `store` to `file` and tells how many bytes that are. What is there stays until the new one is
/// whole, and if it fails.
pub fn write(store: &Store, header: &Header, file: &Path) -> io::Result<u64> {
    if let Some(shelf) = file.parent() {
        fs::create_dir_all(shelf)?;
    }
    let new = beside(file);
    // One that was left half written. If it cannot be deleted, the next step says so.
    let _ = fs::remove_file(&new);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let out = options.open(&new)?;
    let written = write_to(out, store, header).and_then(|bytes| {
        fs::rename(&new, file)?;
        Ok(bytes)
    });
    if written.is_err() {
        // The error of the writing is the one to tell.
        let _ = fs::remove_file(&new);
    }
    written
}

fn write_to(out: File, store: &Store, header: &Header) -> io::Result<u64> {
    let mut out = BufWriter::with_capacity(1 << 18, out);
    let blocks = store.packing();
    let bytes = encode(&mut out, header, blocks.len(), blocks)?;
    let out = out.into_inner().map_err(io::IntoInnerError::into_error)?;
    out.sync_all()?;
    Ok(bytes)
}

/// Reads the store that [`write`] has written. `volume` and `rules` are those it has to be of. A file that
/// is of no use is deleted.
pub fn read(file: &Path, volume: &str, rules: u64) -> Result<(Store, Header), Unusable> {
    let open = || {
        let from = File::open(file)?;
        let length = from.metadata()?.len();
        decode(BufReader::new(from), length, volume, rules)
    };
    let found = open();
    if matches!(
        found,
        Err(Unusable::Damaged | Unusable::Newer | Unusable::Other)
    ) {
        // The next one is written over it anyway.
        let _ = fs::remove_file(file);
    }
    found
}

/// Deletes all files in `shelf` but those of `keep`: of places that are gone, and files left half written.
/// It goes on after one that cannot be deleted, and tells of the first. A shelf that is not there has none.
pub fn tidy(shelf: &Path, keep: &[PathBuf]) -> io::Result<()> {
    let entries = match fs::read_dir(shelf) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    let mut result = Ok(());
    for entry in entries {
        let deleted = entry.and_then(|entry| {
            let name = entry.file_name();
            let is_kept = keep.iter().any(|one| one.file_name() == Some(&name));
            // No folder is made here: what somebody else put there is theirs.
            if is_kept || entry.file_type()?.is_dir() {
                return Ok(());
            }
            fs::remove_file(entry.path())
        });
        result = result.and(deleted);
    }
    result
}

/// Writes, and sums up what it wrote.
struct Out<W> {
    to: W,
    digest: Xxh3Default,
    bytes: u64,
    /// For the numbers of a column.
    column: Vec<u8>,
}

impl<W: Write> Out<W> {
    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.digest.update(bytes);
        self.bytes += bytes.len() as u64;
        self.to.write_all(bytes)
    }

    /// Writes how many bytes there are, and them.
    fn put_text(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.put(&count_of(bytes.len())?)?;
        self.put(bytes)
    }

    fn put_column<const N: usize, T: Copy>(
        &mut self,
        column: &[T],
        bytes: impl Fn(T) -> [u8; N],
    ) -> io::Result<()> {
        let mut all = std::mem::take(&mut self.column);
        all.clear();
        all.extend(column.iter().flat_map(|value| bytes(*value)));
        let put = self.put(&all);
        self.column = all;
        put
    }
}

fn count_of(count: usize) -> io::Result<[u8; 4]> {
    let count = u32::try_from(count).map_err(|_| io::ErrorKind::FileTooLarge)?;
    Ok(count.to_le_bytes())
}

/// Writes `blocks`, which have `count` items together, and tells how many bytes that are.
fn encode(
    to: impl Write,
    header: &Header,
    count: u32,
    blocks: impl Iterator<Item = Block>,
) -> io::Result<u64> {
    let mut out = Out {
        to,
        digest: Xxh3Default::new(),
        bytes: 0,
        column: Vec::new(),
    };
    out.put(&MAGIC)?;
    out.put(&VERSION.to_le_bytes())?;
    out.put_text(&raw(header.root.as_os_str()))?;
    out.put_text(header.volume.as_bytes())?;
    out.put(&header.rules.to_le_bytes())?;
    out.put(&header.left_out.to_le_bytes())?;
    let since = |time: SystemTime| time.duration_since(UNIX_EPOCH).ok();
    let checked = header.checked.and_then(since);
    let seconds = checked.unwrap_or_default();
    out.put(&[u8::from(checked.is_some())])?;
    out.put(&seconds.as_secs().to_le_bytes())?;
    out.put(&seconds.subsec_nanos().to_le_bytes())?;
    let (number, journal) = header.mark.unwrap_or_default();
    out.put(&[u8::from(header.mark.is_some())])?;
    out.put(&number.to_le_bytes())?;
    out.put(&journal)?;
    out.put(&count_of(header.closed.len())?)?;
    for folder in &header.closed {
        out.put_text(&raw(folder.as_os_str()))?;
    }
    out.put(&count.to_le_bytes())?;
    for block in blocks {
        out.put_text(&block.names.folded)?;
        out.put(&count_of(block.names.own_of.len())?)?;
        out.put_text(&block.names.own)?;
        out.put(&count_of(block.large.len())?)?;
        for column in [&block.parent, &block.size, &block.modified, &block.created] {
            out.put_column(column, u32::to_le_bytes)?;
        }
        out.put_column(&block.flags, u16::to_le_bytes)?;
        out.put_column(&block.names.own_of, u16::to_le_bytes)?;
        out.put_column(&block.names.own_at, u32::to_le_bytes)?;
        out.put_column(&block.large, |(at, _)| at.to_le_bytes())?;
        out.put_column(&block.large, |(_, size)| size.to_le_bytes())?;
    }
    let digest = out.digest.digest();
    out.to.write_all(&digest.to_le_bytes())?;
    out.to.flush()?;
    Ok(out.bytes + 8)
}

/// An empty list with room for `count` values. All the memory that a number in the file asks for is given
/// here, where the tests see how much that is.
fn room_for<T>(count: usize) -> Vec<T> {
    #[cfg(test)]
    tests::is_asked_for(count.saturating_mul(size_of::<T>()));
    Vec::with_capacity(count)
}

/// Reads, and sums up what it read.
struct In<R> {
    from: R,
    digest: Xxh3Default,
    /// How many bytes there are before the digest.
    left: u64,
}

impl<R: Read> In<R> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], Unusable> {
        let mut bytes = [0; N];
        self.fill(&mut bytes)?;
        Ok(bytes)
    }

    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), Unusable> {
        self.left = self
            .left
            .checked_sub(bytes.len() as u64)
            .ok_or(Unusable::Damaged)?;
        self.from.read_exact(bytes)?;
        self.digest.update(bytes);
        Ok(())
    }

    fn take_count(&mut self) -> Result<u32, Unusable> {
        self.take().map(u32::from_le_bytes)
    }

    /// `count` bytes. So many have to be there before they are given any memory.
    fn take_bytes(&mut self, count: u64) -> Result<Vec<u8>, Unusable> {
        if count > self.left {
            return Err(Unusable::Damaged);
        }
        let count = usize::try_from(count).map_err(|_| Unusable::Damaged)?;
        let mut bytes = room_for(count);
        bytes.resize(count, 0);
        self.fill(&mut bytes)?;
        Ok(bytes)
    }

    fn take_text(&mut self) -> Result<Vec<u8>, Unusable> {
        let count = self.take_count()?;
        self.take_bytes(count.into())
    }

    fn take_column<const N: usize, T>(
        &mut self,
        count: u32,
        value: impl Fn([u8; N]) -> T,
    ) -> Result<Vec<T>, Unusable> {
        let bytes = self.take_bytes(u64::from(count) * N as u64)?;
        let (values, _) = bytes.as_chunks();
        Ok(values.iter().map(|bytes| value(*bytes)).collect())
    }

    /// Reads to the end, and tells whether the file is as it was written.
    fn finish(mut self) -> Result<(), Unusable> {
        let mut bytes = [0; 1 << 13];
        while self.left > 0 {
            let some = usize::try_from(self.left).map_or(bytes.len(), |left| left.min(bytes.len()));
            self.fill(&mut bytes[..some])?;
        }
        let mut digest = [0; 8];
        self.from.read_exact(&mut digest)?;
        if u64::from_le_bytes(digest) == self.digest.digest() {
            Ok(())
        } else {
            Err(Unusable::Damaged)
        }
    }
}

fn decode(
    from: impl Read,
    length: u64,
    volume: &str,
    rules: u64,
) -> Result<(Store, Header), Unusable> {
    let mut from = In {
        from,
        digest: Xxh3Default::new(),
        left: length.checked_sub(8).ok_or(Unusable::Damaged)?,
    };
    if from.take()? != MAGIC {
        return Err(Unusable::Damaged);
    }
    let version = from.take_count()?;
    if version != VERSION {
        from.finish()?;
        return Err(if version > VERSION {
            Unusable::Newer
        } else {
            Unusable::Other
        });
    }
    let header = take_header(&mut from)?;
    if header.volume != volume || header.rules != rules {
        from.finish()?;
        return Err(Unusable::Other);
    }
    let count = from.take_count()?;
    if count == 0 || count == NONE || u64::from(count) * LEAST > from.left {
        return Err(Unusable::Damaged);
    }
    let mut blocks = room_for(count as usize / BLOCK + 1);
    let mut left = count;
    while left > 0 {
        let items = left.min(1 << BLOCK.ilog2());
        blocks.push(take_block(&mut from, items)?);
        left -= items;
    }
    // Nothing comes behind them.
    if from.left > 0 {
        return Err(Unusable::Damaged);
    }
    from.finish()?;
    if !Store::is_a_tree(&blocks) {
        return Err(Unusable::Damaged);
    }
    Ok((Store::of_blocks(header.root.clone(), blocks), header))
}

fn take_header(from: &mut In<impl Read>) -> Result<Header, Unusable> {
    let root = from_raw(&from.take_text()?).into();
    let volume = String::from_utf8(from.take_text()?).map_err(|_| Unusable::Damaged)?;
    let rules = from.take().map(u64::from_le_bytes)?;
    let left_out = from.take().map(u64::from_le_bytes)?;
    let [is_checked] = from.take()?;
    let seconds = from.take().map(u64::from_le_bytes)?;
    let nanos = from.take().map(u32::from_le_bytes)?;
    let checked = Duration::from_secs(seconds)
        .checked_add(Duration::from_nanos(nanos.into()))
        .and_then(|since| UNIX_EPOCH.checked_add(since));
    let [is_marked] = from.take()?;
    let mark = (from.take().map(u64::from_le_bytes)?, from.take()?);
    // No room is made for as many as it says there are: each has to be there first.
    let mut closed = Vec::new();
    for _ in 0..from.take_count()? {
        closed.push(from_raw(&from.take_text()?).into());
    }
    Ok(Header {
        root,
        volume,
        rules,
        left_out,
        checked: checked.filter(|_| is_checked != 0),
        mark: (is_marked != 0).then_some(mark),
        closed,
    })
}

/// A block of `items` items.
fn take_block(from: &mut In<impl Read>, items: u32) -> Result<Block, Unusable> {
    let mut block = Block::default();
    block.names.folded = from.take_text()?;
    let owns = from.take_count()?;
    block.names.own = from.take_text()?;
    let larges = from.take_count()?;
    block.parent = from.take_column(items, u32::from_le_bytes)?;
    block.size = from.take_column(items, u32::from_le_bytes)?;
    block.modified = from.take_column(items, u32::from_le_bytes)?;
    block.created = from.take_column(items, u32::from_le_bytes)?;
    block.flags = from.take_column(items, u16::from_le_bytes)?;
    block.names.own_of = from.take_column(owns, u16::from_le_bytes)?;
    block.names.own_at = from.take_column(owns, u32::from_le_bytes)?;
    let of = from.take_column(larges, u16::from_le_bytes)?;
    let sizes = from.take_column(larges, u64::from_le_bytes)?;
    block.large = of.into_iter().zip(sizes).collect();
    if block.make_whole(items as usize) {
        Ok(block)
    } else {
        Err(Unusable::Damaged)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::ffi::OsString;

    use super::*;
    use crate::{Item, ItemKind};

    thread_local! {
        /// The most bytes that may be asked for at once.
        static MOST: Cell<usize> = const { Cell::new(usize::MAX) };
    }

    /// It fails before the memory is taken. To wait for that to fail would not do: a system gives much more
    /// than it has, as long as nobody writes to it.
    pub(super) fn is_asked_for(bytes: usize) {
        assert!(bytes <= MOST.get(), "{bytes} bytes are asked for");
    }

    /// Reads `bytes`, for which no more memory may be asked at once than they take themselves, or a block
    /// without its items.
    fn decoded_in_little(bytes: &[u8]) -> Result<Store, Unusable> {
        MOST.set(bytes.len().max(size_of::<Block>()));
        let found = decoded(bytes);
        MOST.set(usize::MAX);
        found
    }

    fn header() -> Header {
        Header {
            root: PathBuf::from("top"),
            volume: "disk".into(),
            rules: 7,
            left_out: 8,
            checked: None,
            mark: None,
            closed: vec![PathBuf::from("top").join("One")],
        }
    }

    fn item(name: &str, kind: ItemKind) -> Item {
        Item {
            name: OsString::from(name),
            kind,
            size: 1,
            modified: None,
            created: None,
            hidden: false,
            away: false,
        }
    }

    /// Two folders, one in the other, and a file in that.
    fn blocks() -> Vec<Block> {
        let mut store = Store::new(PathBuf::from("top"));
        let one = store.put(store.root_id(), item("One", ItemKind::Folder));
        let two = store.put(one.unwrap(), item("two", ItemKind::Folder));
        store.put(two.unwrap(), item("three", ItemKind::File));
        store.packing().collect()
    }

    fn encoded(blocks: Vec<Block>) -> Vec<u8> {
        let count = blocks.iter().map(Block::len).sum::<usize>();
        let mut bytes = Vec::new();
        let count = u32::try_from(count).unwrap();
        let written = encode(&mut bytes, &header(), count, blocks.into_iter()).unwrap();
        assert_eq!(written, bytes.len() as u64);
        bytes
    }

    fn decoded(bytes: &[u8]) -> Result<Store, Unusable> {
        decode(bytes, bytes.len() as u64, "disk", 7).map(|(store, _)| store)
    }

    /// Makes the digest right again after a change.
    fn summed(mut bytes: Vec<u8>) -> Vec<u8> {
        let end = bytes.len() - 8;
        let digest = xxh3_64(&bytes[..end]);
        bytes[end..].copy_from_slice(&digest.to_le_bytes());
        bytes
    }

    #[test]
    fn a_parent_that_leads_in_a_ring_is_damage() {
        assert_eq!(decoded(&encoded(blocks())).unwrap().len(), 3);
        // The folder of each: itself, the other one, a file, and one that there is not.
        for (item, parent) in [(1, 1), (1, 2), (2, 2), (3, 3), (2, 3), (1, 4), (3, NONE)] {
            let mut blocks = blocks();
            blocks[0].parent[item] = parent;
            let found = decoded(&encoded(blocks));
            assert!(matches!(found, Err(Unusable::Damaged)), "{item} {parent}");
        }
    }

    #[test]
    fn what_no_store_has_is_damage() {
        let changes: [fn(&mut Block); 10] = [
            |block| block.flags[0] = 0,
            |block| block.flags[0] = 1,
            |block| block.flags[1] |= crate::store::IS_TOP,
            |block| block.flags[2] |= crate::store::REMOVED,
            |block| block.flags[3] |= 1 << 15,
            |block| block.names.folded.push(0),
            |block| block.names.folded.push(b'a'),
            |block| block.names.own_of[0] = 4,
            |block| block.names.own_at[0] = 4,
            |block| block.large = vec![(3, 1 << 32), (3, 1 << 32)],
        ];
        for (at, change) in changes.into_iter().enumerate() {
            let mut blocks = blocks();
            change(&mut blocks[0]);
            let found = decoded(&encoded(blocks));
            assert!(matches!(found, Err(Unusable::Damaged)), "{at}");
        }
    }

    #[test]
    fn a_huge_count_does_not_take_memory() {
        let whole = encoded(blocks());
        // Any four bytes may be a count. None of them makes it read behind the end, or ask for more memory
        // than the file has bytes.
        for at in 0..whole.len() - 12 {
            for count in [u32::MAX, u32::MAX - 1, 1 << 31, 1 << 24] {
                let mut bytes = whole.clone();
                bytes[at..at + 4].copy_from_slice(&count.to_le_bytes());
                if let Ok(store) = decoded_in_little(&summed(bytes)) {
                    assert_eq!(store.len(), 3);
                }
            }
        }
        // Behind the count: the lengths, the names, the columns, one name of its own, and the digest.
        let names = "\0one\0two\0three\0".len() + "One".len();
        let behind = 4 * 4 + names + 4 * 18 + 6 + 8;
        let at = whole.len() - behind - 4;
        assert_eq!(whole[at..at + 4], 4_u32.to_le_bytes());
        let mut bytes = whole;
        bytes[at..at + 4].copy_from_slice(&(u32::MAX - 1).to_le_bytes());
        let found = decoded_in_little(&summed(bytes));
        assert!(matches!(found, Err(Unusable::Damaged)));
    }

    #[test]
    fn a_newer_version_is_told_apart() {
        let mut bytes = encoded(blocks());
        bytes[8..12].copy_from_slice(&(VERSION + 1).to_le_bytes());
        // Changed by chance it is damage.
        assert!(matches!(decoded(&bytes), Err(Unusable::Damaged)));
        // One with another form, of which only the end is known.
        bytes.truncate(40);
        assert!(matches!(
            decoded(&summed(bytes.clone())),
            Err(Unusable::Newer)
        ));
        bytes[8..12].copy_from_slice(&(VERSION - 1).to_le_bytes());
        assert!(matches!(decoded(&summed(bytes)), Err(Unusable::Other)));
    }

    #[test]
    fn a_failed_write_keeps_the_old_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = file_for(folder.path(), Path::new("top"));
        let mut store = Store::new(PathBuf::from("top"));
        store.put(store.root_id(), item("old", ItemKind::File));
        write(&store, &header(), &file).unwrap();
        // A folder with something in it stands where the new one is to be written.
        let new = beside(&file);
        fs::create_dir_all(new.join("in the way")).unwrap();
        store.put(store.root_id(), item("new", ItemKind::File));
        write(&store, &header(), &file).unwrap_err();
        assert_eq!(read(&file, "disk", 7).unwrap().0.len(), 1);
        fs::remove_dir_all(&new).unwrap();
        // And one where the old file is to be: nothing is left of the new one.
        let other = folder.path().join("other");
        fs::create_dir_all(other.join("in the way")).unwrap();
        write(&store, &header(), &other).unwrap_err();
        assert!(!beside(&other).exists());
        // What was left half written is written over.
        fs::write(&new, "half").unwrap();
        write(&store, &header(), &file).unwrap();
        assert!(!new.exists());
        assert_eq!(read(&file, "disk", 7).unwrap().0.len(), 2);
    }
}
