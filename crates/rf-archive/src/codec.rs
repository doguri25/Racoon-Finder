//! Unpacking a stream of bytes, whatever archive it is in.

use std::io::{self, BufRead, BufReader, Read};

use bzip2::bufread::BzDecoder;
use flate2::bufread::GzDecoder;
use lz4_flex::frame::FrameDecoder as Lz4Decoder;
use lzma_rust2::XzReader;
use rf_core::ArchiveProblem;
use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};

use crate::stream::damaged;

/// How much is read at once of what is packed.
const BUFFER: usize = 64 << 10;
/// The most memory LZMA may ask for, in KiB. Its strongest usual setting asks for 65 MiB.
pub(crate) const MEMORY: u32 = 1 << 20;

/// How a file that is packed as a whole is packed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Codec {
    Gzip,
    Bzip2,
    Xz,
    Zstd,
    Lz4,
}

impl Codec {
    /// What packed a file that starts with `head`.
    pub(crate) fn of(head: &[u8]) -> Option<Codec> {
        // Zstandard can start with a frame that is a note.
        let note = head.get(1..4) == Some(b"\x2a\x4d\x18") && head[0] & 0xf0 == 0x50;
        Some(match head {
            [0x1f, 0x8b, 8, ..] => Codec::Gzip,
            [b'B', b'Z', b'h', b'1'..=b'9', 0x31, 0x41, ..]
            | [b'B', b'Z', b'h', b'1'..=b'9', 0x17, 0x72, ..] => Codec::Bzip2,
            [0xfd, b'7', b'z', b'X', b'Z', 0, ..] => Codec::Xz,
            [0x28, 0xb5, 0x2f, 0xfd, ..] => Codec::Zstd,
            [0x04, 0x22, 0x4d, 0x18, ..] => Codec::Lz4,
            _ if note => Codec::Zstd,
            _ => return None,
        })
    }

    /// Reads `packed` unpacked. What follows the last packed stream and is none is left out, as
    /// `gzip` does: tapes and some programs fill a file up.
    pub(crate) fn reader(self, packed: impl Read + Send + 'static) -> Box<dyn Read + Send> {
        let packed: Input = BufReader::with_capacity(BUFFER, Box::new(packed));
        let from: Box<dyn Read + Send> = match self {
            Codec::Gzip => Box::new(Joined::<GzDecoder<Input>>::new(packed)),
            Codec::Bzip2 => Box::new(Joined::<BzDecoder<Input>>::new(packed)),
            Codec::Lz4 => Box::new(Joined::<Lz4Decoder<UntilEnd>>::new(packed)),
            Codec::Xz => Box::new(XzReader::new_mem_limit(packed, true, MEMORY)),
            Codec::Zstd => Box::new(Zstd::new(packed)),
        };
        Box::new(Lasting { from, broken: None })
    }
}

type Input = BufReader<Box<dyn Read + Send>>;

/// A decoder whose errors last: what is damaged gives no byte after the first bad one.
struct Lasting {
    from: Box<dyn Read + Send>,
    broken: Option<ArchiveProblem>,
}

impl Read for Lasting {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(problem) = self.broken {
            return Err(problem.into());
        }
        self.from.read(buf).map_err(|error| {
            let error = damaged(error);
            self.broken = ArchiveProblem::of(&error);
            error
        })
    }
}

/// A packed stream that can have another one after it.
trait Member: Read + Sized {
    /// What each starts with.
    const FIRST: u8;

    fn start(from: Input) -> Self;
    /// What follows the end of this one.
    fn rest(self) -> io::Result<Input>;
}

impl Member for GzDecoder<Input> {
    const FIRST: u8 = 0x1f;

    fn start(from: Input) -> Self {
        GzDecoder::new(from)
    }

    fn rest(self) -> io::Result<Input> {
        Ok(self.into_inner())
    }
}

impl Member for BzDecoder<Input> {
    const FIRST: u8 = b'B';

    fn start(from: Input) -> Self {
        BzDecoder::new(from)
    }

    fn rest(self) -> io::Result<Input> {
        Ok(self.into_inner())
    }
}

/// Notes that its reader wanted more than there was.
struct UntilEnd {
    from: Input,
    ended: bool,
}

impl Read for UntilEnd {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.from.read(buf)?;
        self.ended |= read == 0 && !buf.is_empty();
        Ok(read)
    }
}

impl Member for Lz4Decoder<UntilEnd> {
    const FIRST: u8 = 0x04;

    fn start(from: Input) -> Self {
        Lz4Decoder::new(UntilEnd { from, ended: false })
    }

    fn rest(self) -> io::Result<Input> {
        let UntilEnd { from, ended } = self.into_inner();
        if ended {
            // The decoder takes the end of the file for the end of the stream, which says itself
            // where it ends.
            return Err(ArchiveProblem::Damaged.into());
        }
        Ok(from)
    }
}

/// Packed streams one after the other, as one.
struct Joined<M>(Option<M>);

impl<M: Member> Joined<M> {
    fn new(from: Input) -> Joined<M> {
        Joined(Some(M::start(from)))
    }
}

impl<M: Member> Read for Joined<M> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        while let Some(member) = &mut self.0 {
            let read = member.read(buf)?;
            if read > 0 {
                return Ok(read);
            }
            if let Some(member) = self.0.take() {
                let mut rest = member.rest()?;
                if rest.fill_buf()?.first() == Some(&M::FIRST) {
                    self.0 = Some(M::start(rest));
                }
            }
        }
        Ok(0)
    }
}

/// A reader that keeps the error it failed with, for the reader around it, which only says that
/// something failed.
struct Remembering<R> {
    from: R,
    error: Option<io::Error>,
}

impl<R: Read> Read for Remembering<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.from.read(buf).map_err(|error| {
            let kind = error.kind();
            if kind != io::ErrorKind::Interrupted {
                self.error = Some(error);
            }
            kind.into()
        })
    }
}

/// Unpacks Zstandard: any number of frames, one after the other. A frame that needs more than
/// 128 MiB to unpack is refused, as its own program does.
pub(crate) struct Zstd<R> {
    from: Remembering<R>,
    frame: FrameDecoder,
    in_frame: bool,
}

impl<R: Read> Zstd<R> {
    pub(crate) fn new(from: R) -> Zstd<R> {
        Zstd {
            from: Remembering { from, error: None },
            frame: FrameDecoder::new(),
            in_frame: false,
        }
    }

    /// What failed: the reading, or else what was read.
    fn failed(&mut self) -> io::Error {
        self.from
            .error
            .take()
            .unwrap_or_else(|| ArchiveProblem::Damaged.into())
    }

    /// Starts the next frame; `false` when there is none.
    fn next_frame(&mut self) -> io::Result<bool> {
        loop {
            let mut magic = [0; 4];
            let mut read = 0;
            while read < magic.len() {
                match self.from.read(&mut magic[read..]) {
                    Ok(0) if read == 0 => return Ok(false),
                    Ok(0) => return Err(self.failed()),
                    Ok(more) => read += more,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => return Err(self.failed()),
                }
            }
            // A frame with something in it for some program, not for the reader of the data.
            if u32::from_le_bytes(magic) & 0xffff_fff0 == 0x184d_2a50 {
                let mut len = [0; 4];
                self.from.read_exact(&mut len).map_err(|_| self.failed())?;
                let len = u64::from(u32::from_le_bytes(len));
                let skipped = io::copy(&mut (&mut self.from).take(len), &mut io::sink());
                if !skipped.is_ok_and(|skipped| skipped == len) {
                    return Err(self.failed());
                }
                continue;
            }
            return match self.frame.init(magic.chain(&mut self.from)) {
                Ok(()) => Ok(true),
                Err(_) => Err(self.failed()),
            };
        }
    }
}

impl<R: Read> Read for Zstd<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if !self.in_frame {
                if !self.next_frame()? {
                    return Ok(0);
                }
                self.in_frame = true;
            }
            while self.frame.can_collect() == 0 && !self.frame.is_finished() {
                let blocks = BlockDecodingStrategy::UptoBlocks(1);
                if self.frame.decode_blocks(&mut self.from, blocks).is_err() {
                    return Err(self.failed());
                }
            }
            let read = self.frame.read(buf)?;
            if read > 0 {
                return Ok(read);
            }
            self.in_frame = false;
            let said = self.frame.get_checksum_from_data();
            if said.is_some() && said != self.frame.get_calculated_checksum() {
                return Err(self.failed());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use ruzstd::encoding::{CompressionLevel, compress_to_vec};

    use super::*;

    const CODECS: [Codec; 5] = [
        Codec::Gzip,
        Codec::Bzip2,
        Codec::Xz,
        Codec::Zstd,
        Codec::Lz4,
    ];

    fn pack(codec: Codec, bytes: &[u8]) -> Vec<u8> {
        fn written<W: Write>(mut to: W, bytes: &[u8]) -> W {
            to.write_all(bytes).expect("packed");
            to
        }
        match codec {
            Codec::Gzip => {
                let level = flate2::Compression::default();
                let to = flate2::write::GzEncoder::new(Vec::new(), level);
                written(to, bytes).finish().expect("packed")
            }
            Codec::Bzip2 => {
                let level = bzip2::Compression::default();
                let to = bzip2::write::BzEncoder::new(Vec::new(), level);
                written(to, bytes).finish().expect("packed")
            }
            Codec::Xz => {
                let options = lzma_rust2::XzOptions::with_preset(1);
                let to = lzma_rust2::XzWriter::new(Vec::new(), options).expect("options");
                written(to, bytes).finish().expect("packed")
            }
            Codec::Zstd => compress_to_vec(bytes, CompressionLevel::Fastest),
            Codec::Lz4 => {
                let to = lz4_flex::frame::FrameEncoder::new(Vec::new());
                written(to, bytes).finish().expect("packed")
            }
        }
    }

    fn unpacked(codec: Codec, packed: &[u8]) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut reader = codec.reader(io::Cursor::new(packed.to_vec()));
        reader.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    fn problem(result: io::Result<Vec<u8>>) -> Option<ArchiveProblem> {
        ArchiveProblem::of(&result.expect_err("refused"))
    }

    #[test]
    fn streams_follow_one_another() {
        let text = b"the quick brown fox ".repeat(20_000);
        for codec in CODECS {
            let one = pack(codec, &text);
            assert_eq!(Codec::of(&one), Some(codec));
            assert!(unpacked(codec, &one).expect("read") == text, "{codec:?}");
            let two = [one.clone(), pack(codec, b""), pack(codec, b"end")].concat();
            let both = [&text[..], b"end"].concat();
            assert!(unpacked(codec, &two).expect("read") == both, "{codec:?}");
            // As a tape fills it up; `xz` counts these bytes by four.
            let filled = [&one[..], &[0; 512]].concat();
            if codec != Codec::Zstd {
                assert!(unpacked(codec, &filled).expect("read") == text, "{codec:?}");
            }
        }
    }

    #[test]
    fn a_stream_that_is_cut_off_is_damaged() {
        let text = b"the quick brown fox ".repeat(20_000);
        for codec in CODECS {
            let packed = pack(codec, &text);
            for cut in [7, packed.len() / 2, packed.len() - 6, packed.len() - 1] {
                let cut_off = unpacked(codec, &packed[..cut]);
                assert_eq!(problem(cut_off), Some(ArchiveProblem::Damaged), "{codec:?}");
            }
            let mut bad = packed.clone();
            let middle = bad.len() / 2;
            bad[middle] ^= 0x55;
            assert!(unpacked(codec, &bad).is_err(), "{codec:?}");
            // And it stays so.
            let mut reader = codec.reader(io::Cursor::new(packed[..packed.len() / 2].to_vec()));
            assert!(io::copy(&mut reader, &mut io::sink()).is_err(), "{codec:?}");
            assert!(reader.read(&mut [0; 8]).is_err(), "{codec:?}");
        }
    }

    #[test]
    fn a_note_in_zstandard_is_passed_over() {
        let note = [
            &0x184d_2a53_u32.to_le_bytes()[..],
            &3_u32.to_le_bytes(),
            b"abc",
        ]
        .concat();
        let packed = [note.clone(), pack(Codec::Zstd, b"text"), note].concat();
        assert_eq!(Codec::of(&packed), Some(Codec::Zstd));
        assert_eq!(unpacked(Codec::Zstd, &packed).expect("read"), b"text");
        assert_eq!(unpacked(Codec::Zstd, b"").expect("nothing"), b"");
        assert!(unpacked(Codec::Zstd, b"not packed at all").is_err());
    }

    #[test]
    fn a_failing_file_is_not_a_damaged_one() {
        struct Gone;
        impl Read for Gone {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::from_raw_os_error(5))
            }
        }
        for codec in CODECS {
            let packed = pack(codec, b"text");
            for cut in [2, 5, 9] {
                let half = io::Cursor::new(packed[..cut].to_vec());
                let error = codec.reader(half.chain(Gone)).read(&mut [0; 8]);
                let error = error.expect_err("gone");
                assert_eq!(error.raw_os_error(), Some(5), "{codec:?} {cut}");
            }
        }
    }
}
