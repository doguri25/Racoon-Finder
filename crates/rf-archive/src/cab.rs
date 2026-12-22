//! CAB, the cabinets of Windows: files in folders, each packed as one stream in blocks of 32 KiB.

use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;

use lzxd::{Lzxd, WindowSize};
use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress};
use rf_core::{ArchiveProblem, EntryKind};
use rf_vfs::{CancelToken, Password};

use crate::fields::Fields;
use crate::index::{Item, Items, RawName};
use crate::pass::{Run, Way};
use crate::relay::{Feed, Relay};
use crate::source::{Parts, Source};
use crate::stream::{Backend, Stoppable, damaged};
use crate::times::dos_time;

/// What a file starts with.
pub(crate) const START: [u8; 4] = *b"MSCF";

/// The most bytes a block unpacks to.
const BLOCK: usize = 32 << 10;
/// How long a name can be, with the zero behind it.
const MAX_NAME: u64 = 1024;
/// Set in a file's attributes when its name is in UTF-8.
const NAME_IS_UTF8: u32 = 0x80;
/// The number of a folder that began in the cabinet before this one, or goes on in the next, starts
/// here.
const IN_ANOTHER: u16 = 0xfffd;

fn broken() -> io::Error {
    ArchiveProblem::Damaged.into()
}

/// A stream of packed files.
#[derive(Debug)]
struct Folder {
    stream: Stream,
    /// The places of its files in the list.
    files: Vec<usize>,
    /// Whether they are in the order of the list, one behind the other.
    in_order: bool,
}

#[derive(Clone, Copy, Debug)]
struct Stream {
    /// Where its first block is, and how many there are.
    at: u64,
    blocks: u16,
    /// How it is packed.
    way: u16,
    /// How many bytes of its own each block has in front.
    extra: u8,
}

/// A file: where it is in what its folder unpacks to.
#[derive(Clone, Copy, Debug)]
struct Body {
    /// `None` when a part of it is in another cabinet.
    folder: Option<usize>,
    from: u64,
    len: u64,
}

impl Body {
    fn end(&self) -> u64 {
        self.from + self.len
    }
}

#[derive(Debug)]
struct Cab {
    parts: Parts,
    folders: Vec<Folder>,
    bodies: Vec<Body>,
}

/// The list of the cabinet in `parts`, and what opens its items.
pub(crate) fn open(parts: Parts, cancel: &CancelToken) -> io::Result<(Items, Arc<dyn Backend>)> {
    let mut source = BufReader::new(Stoppable(parts.reader(), cancel.clone()));
    let mut head = [0; 36];
    source.read_exact(&mut head).map_err(damaged)?;
    let files_at = Fields::at(&head, 16).u32();
    let mut counts = Fields::at(&head, 26);
    let (folder_count, file_count, flags) = (counts.u16(), counts.u16(), counts.u16());
    let mut extra = [0; 4];
    if flags & 4 != 0 {
        source.read_exact(&mut extra).map_err(damaged)?;
    }
    let [_, _, of_folder, of_block] = extra;
    source.seek_relative(Fields(&extra).u16().into())?;
    // The names of the cabinets in front of it and behind it, and of their discs.
    for _ in 0..2 * (flags & 3).count_ones() {
        text(&mut source)?;
    }
    let mut folders = Vec::new();
    for _ in 0..folder_count {
        let mut bytes = [0; 8];
        source.read_exact(&mut bytes).map_err(damaged)?;
        source.seek_relative(of_folder.into())?;
        let mut said = Fields(&bytes);
        folders.push(Folder {
            stream: Stream {
                at: said.u32().into(),
                blocks: said.u16(),
                way: said.u16(),
                extra: of_block,
            },
            files: Vec::new(),
            in_order: true,
        });
    }
    source.seek(SeekFrom::Start(files_at.into()))?;
    let mut items = Items::default();
    let mut bodies: Vec<Body> = Vec::new();
    for at in 0..usize::from(file_count) {
        let mut bytes = [0; 16];
        source.read_exact(&mut bytes).map_err(damaged)?;
        let mut said = Fields(&bytes);
        let (len, from, folder) = (said.u32(), said.u32(), said.u16());
        let (date, time, attributes) = (said.u16(), said.u16(), u32::from(said.u16()));
        let name = text(&mut source)?;
        let name = match String::from_utf8(name) {
            Ok(name) if attributes & NAME_IS_UTF8 != 0 => RawName::Text(name.into()),
            Ok(name) => RawName::Bytes(name.into_bytes().into()),
            Err(error) => RawName::Bytes(error.into_bytes().into()),
        };
        let mut item = Item::new(name, EntryKind::File);
        item.backslash = true;
        item.size = len.into();
        item.modified = dos_time(date, time);
        item.set_dos_attributes(attributes);
        items.push(item)?;
        let mut body = Body {
            folder: None,
            from: from.into(),
            len: len.into(),
        };
        if folder < IN_ANOTHER {
            let folder = usize::from(folder);
            let of = folders.get_mut(folder).ok_or_else(broken)?;
            let end = of.files.last().map_or(0, |&last| bodies[last].end());
            of.in_order &= body.from >= end;
            of.files.push(at);
            body.folder = Some(folder);
        }
        bodies.push(body);
    }
    let cab = Cab {
        parts,
        folders,
        bodies,
    };
    Ok((items, Arc::new(cab)))
}

/// The bytes up to the next zero, which is read as well.
fn text(source: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let mut text = Vec::new();
    source
        .take(MAX_NAME)
        .read_until(0, &mut text)
        .map_err(damaged)?;
    text.pop_if(|last| *last == 0).ok_or_else(broken)?;
    Ok(text)
}

impl Cab {
    /// Unpacks `files`, which are in `stream` in this order.
    fn unpack(&self, stream: Stream, files: &[usize]) -> io::Result<Relay> {
        let mut source = self.parts.reader();
        let files: Vec<_> = files.iter().map(|&at| (at, self.bodies[at])).collect();
        // On a thread of its own: what unpacks LZX may panic over bytes that nobody packed.
        Relay::start(move |feed: &Feed| {
            source.seek(SeekFrom::Start(stream.at))?;
            let mut unpacked = Blocks::new(source, stream)?;
            let mut now = 0;
            for (at, body) in files {
                feed.item(at)?;
                let before = body.from - now;
                if io::copy(&mut unpacked.by_ref().take(before), &mut io::sink())? < before {
                    return Err(broken());
                }
                feed.all_of(&mut unpacked.by_ref().take(body.len))?;
                now = body.end();
            }
            Ok(())
        })
    }
}

impl Backend for Cab {
    fn way(&self, at: usize) -> Way {
        match self.bodies[at].folder {
            Some(run) if self.folders[run].in_order => Way::In { run, at },
            _ => Way::Alone,
        }
    }

    fn open(&self, at: usize, _: &[Password]) -> io::Result<Box<dyn Read + Send>> {
        let folder = self.bodies[at].folder.ok_or(io::ErrorKind::Unsupported)?;
        let mut relay = self.unpack(self.folders[folder].stream, &[at])?;
        relay.advance()?;
        Ok(Box::new(relay))
    }

    fn start(&self, run: usize, _: &[Password]) -> io::Result<Box<dyn Run>> {
        let folder = &self.folders[run];
        Ok(Box::new(self.unpack(folder.stream, &folder.files)?))
    }
}

enum Packing {
    Stored,
    MsZip(Box<DecompressorOxide>),
    Lzx(Box<Lzxd>),
}

/// Unpacks a stream block by block.
struct Blocks {
    source: Source,
    /// How many are still to come.
    left: u16,
    extra: u8,
    packing: Packing,
    packed: Vec<u8>,
    /// [`BLOCK`] bytes that came before the block, and the block.
    window: Vec<u8>,
    /// How long that is, and how much of it was read.
    len: usize,
    read: usize,
}

impl Blocks {
    /// `source` is at the first block.
    fn new(source: Source, stream: Stream) -> io::Result<Blocks> {
        let packing = match (stream.way & 0xf, stream.way >> 8 & 0x1f) {
            (0, _) => Packing::Stored,
            (1, _) => Packing::MsZip(Box::default()),
            (3, bits) => Packing::Lzx(Box::new(Lzxd::new(match bits {
                15 => WindowSize::KB32,
                16 => WindowSize::KB64,
                17 => WindowSize::KB128,
                18 => WindowSize::KB256,
                19 => WindowSize::KB512,
                20 => WindowSize::MB1,
                21 => WindowSize::MB2,
                _ => return Err(broken()),
            }))),
            _ => return Err(io::ErrorKind::Unsupported.into()),
        };
        Ok(Blocks {
            source,
            left: stream.blocks,
            extra: stream.extra,
            packing,
            packed: Vec::new(),
            window: vec![0; 2 * BLOCK],
            len: 0,
            read: 0,
        })
    }

    /// Unpacks the next block.
    fn next(&mut self) -> io::Result<()> {
        let mut head = [0; 8];
        self.source.read_exact(&mut head).map_err(damaged)?;
        self.source.seek(SeekFrom::Current(self.extra.into()))?;
        let mut said = Fields(&head);
        let (sum, packed, len) = (said.u32(), said.u16().into(), said.u16().into());
        if len == 0 {
            // The rest of it is in the next cabinet.
            return Err(io::ErrorKind::Unsupported.into());
        }
        self.packed.resize(packed, 0);
        self.source.read_exact(&mut self.packed).map_err(damaged)?;
        // The bytes of its own would count, and nobody has seen any.
        let checked = sum != 0 && self.extra == 0;
        if len > BLOCK || (checked && sum_of(&self.packed) ^ sum_of(&head[4..]) != sum) {
            return Err(broken());
        }
        self.window.copy_within(self.len..self.len + BLOCK, 0);
        (self.len, self.read) = (len, 0);
        let end = BLOCK + len;
        match &mut self.packing {
            Packing::Stored if packed == len => {
                self.window[BLOCK..end].copy_from_slice(&self.packed);
            }
            Packing::Stored => return Err(broken()),
            Packing::MsZip(state) => {
                let packed = self.packed.strip_prefix(b"CK").ok_or_else(broken)?;
                state.init();
                let flags = TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
                let to = &mut self.window[..end];
                let (status, _, written) = decompress(state, packed, to, BLOCK, flags);
                if status != TINFLStatus::Done || written != len {
                    return Err(broken());
                }
            }
            Packing::Lzx(state) => {
                let unpacked = state.decompress_next(&self.packed, len);
                let unpacked = unpacked.ok().filter(|it| it.len() == len);
                self.window[BLOCK..end].copy_from_slice(unpacked.ok_or_else(broken)?);
            }
        }
        self.left -= 1;
        Ok(())
    }
}

impl Read for Blocks {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.read == self.len {
            if self.left == 0 {
                return Ok(0);
            }
            self.next()?;
        }
        let read = buf.len().min(self.len - self.read);
        let from = BLOCK + self.read;
        buf[..read].copy_from_slice(&self.window[from..from + read]);
        self.read += read;
        Ok(read)
    }
}

/// The sum of a block: its numbers of four bytes, one over the other. What is left at the end
/// counts from the other side.
fn sum_of(bytes: &[u8]) -> u32 {
    let (numbers, rest) = bytes.as_chunks::<4>();
    let last = rest.iter().fold(0, |sum, &byte| sum << 8 | u32::from(byte));
    numbers
        .iter()
        .fold(last, |sum, &number| sum ^ u32::from_le_bytes(number))
}
