//! A stream that is packed as a whole, for the tars.
//!
//! It is written as one packed stream behind another where that is needed (every reader of `gzip`,
//! `xz` and `zstd` takes them for one), so that what was written since a place can be taken back.

use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::num::NonZeroU64;

use flate2::Compression;
use flate2::write::GzEncoder;
use lzma_rust2::{XzOptions, XzWriterMt};
use rf_vfs::{MakeStream, PackFormat, Strength};
use ruzstd::encoding::{CompressionLevel, compress_to_vec};

use super::{CHUNK, Lzma, threads};

/// How much goes into one frame of zstd.
const FRAME: usize = 4 << 20;
/// How many threads pack zstd at most.
const THREADS: usize = 8;

type Out = BufWriter<Box<dyn MakeStream>>;

/// How the stream is packed.
#[derive(Clone, Copy, Debug)]
enum Way {
    Plain,
    Gzip(Compression),
    Xz(Strength),
    Zstd,
}

enum Stream {
    Plain(Out),
    Gzip(Box<GzEncoder<Out>>),
    Xz(Box<XzWriterMt<Out>>),
    Zstd(Frames),
}

impl Way {
    fn start(self, out: Out) -> io::Result<Stream> {
        Ok(match self {
            Way::Plain => Stream::Plain(out),
            Way::Gzip(level) => Stream::Gzip(Box::new(GzEncoder::new(out, level))),
            Way::Xz(strength) => {
                let how = Lzma::of(strength);
                let mut options = XzOptions::with_preset(how.level);
                options.lzma_options.dict_size = how.dict;
                options.set_block_size(NonZeroU64::new(how.piece));
                Stream::Xz(Box::new(XzWriterMt::new(out, options, how.threads)?))
            }
            Way::Zstd => Stream::Zstd(Frames {
                out,
                waiting: Vec::new(),
            }),
        })
    }
}

impl Stream {
    fn to(&mut self) -> &mut dyn Write {
        match self {
            Stream::Plain(out) => out,
            Stream::Gzip(out) => out,
            Stream::Xz(out) => out,
            Stream::Zstd(out) => out,
        }
    }

    /// Writes what is left of it.
    fn end(self) -> io::Result<Out> {
        match self {
            Stream::Plain(out) => Ok(out),
            Stream::Gzip(out) => out.finish(),
            Stream::Xz(out) => out.finish(),
            Stream::Zstd(mut frames) => {
                frames.pack()?;
                Ok(frames.out)
            }
        }
    }

    /// Gives up what is left of it.
    fn leave(self) -> io::Result<Out> {
        match self {
            Stream::Xz(out) => Ok(out.into_inner()),
            Stream::Zstd(frames) => Ok(frames.out),
            other => other.end(),
        }
    }
}

/// Zstd as frames of [`FRAME`] bytes, which several threads pack at once: the library packs a frame
/// from its start to its end alone.
struct Frames {
    out: Out,
    waiting: Vec<u8>,
}

impl Frames {
    fn pack(&mut self) -> io::Result<()> {
        let frames: Vec<Vec<u8>> = std::thread::scope(|scope| {
            let pack =
                |bytes| scope.spawn(move || compress_to_vec(bytes, CompressionLevel::Fastest));
            let packing: Vec<_> = self.waiting.chunks(FRAME).map(pack).collect();
            let packed = packing.into_iter().map(std::thread::ScopedJoinHandle::join);
            packed.collect::<Result<_, _>>()
        })
        .map_err(|_| io::Error::other("zstd failed"))?;
        for frame in frames {
            self.out.write_all(&frame)?;
        }
        self.waiting.clear();
        Ok(())
    }
}

impl Write for Frames {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let room = FRAME * threads().min(THREADS) - self.waiting.len();
        let len = buf.len().min(room);
        self.waiting.extend_from_slice(&buf[..len]);
        if len == room {
            self.pack()?;
        }
        Ok(len)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A file being written through one of the ways to pack.
pub(super) struct Packed {
    way: Way,
    /// `None` once writing has failed.
    stream: Option<Stream>,
    /// Where in the file the stream starts.
    start: u64,
    /// Whether anything was written into it.
    begun: bool,
}

fn failed() -> io::Error {
    io::Error::other("the archive could not be written")
}

impl Packed {
    pub(super) fn new(
        into: Box<dyn MakeStream>,
        format: PackFormat,
        strength: Strength,
    ) -> io::Result<Packed> {
        let level = match strength {
            Strength::Store => 0,
            Strength::Fast => 1,
            Strength::Normal => 6,
            Strength::Best => 9,
        };
        let way = match format {
            PackFormat::TarGz => Way::Gzip(Compression::new(level)),
            PackFormat::TarXz => Way::Xz(strength),
            PackFormat::TarZst => Way::Zstd,
            PackFormat::Zip | PackFormat::SevenZ | PackFormat::Tar => Way::Plain,
        };
        Ok(Packed {
            way,
            stream: Some(way.start(BufWriter::with_capacity(CHUNK, into))?),
            start: 0,
            begun: false,
        })
    }

    /// Makes the place reached the one that [`Packed::back`] goes back to.
    pub(super) fn mark(&mut self) -> io::Result<()> {
        if self.begun {
            let mut out = self.stream.take().ok_or_else(failed)?.end()?;
            self.start = out.stream_position()?;
            self.stream = Some(self.way.start(out)?);
            self.begun = false;
        }
        Ok(())
    }

    /// Takes back all that was written since the last [`Packed::mark`].
    pub(super) fn back(&mut self) -> io::Result<()> {
        let mut out = self.stream.take().ok_or_else(failed)?.leave()?;
        out.seek(SeekFrom::Start(self.start))?;
        self.stream = Some(self.way.start(out)?);
        self.begun = false;
        Ok(())
    }

    /// Writes what is left, and cuts off what was taken back.
    pub(super) fn finish(self) -> io::Result<Box<dyn MakeStream>> {
        let out = self.stream.ok_or_else(failed)?.end()?;
        let mut made = out.into_inner().map_err(io::IntoInnerError::into_error)?;
        made.cut()?;
        Ok(made)
    }
}

impl Write for Packed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let len = self.stream.as_mut().ok_or_else(failed)?.to().write(buf)?;
        self.begun |= len > 0;
        Ok(len)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
