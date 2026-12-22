//! Unpacking a stream of bytes, whatever archive it is in.

use std::io::{self, Read};

use rf_core::ArchiveProblem;
use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};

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
    use ruzstd::encoding::{CompressionLevel, compress_to_vec};

    use super::*;

    fn unpacked(packed: &[u8]) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        Zstd::new(packed).read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    #[test]
    fn frames_follow_one_another() {
        let text = b"the quick brown fox ".repeat(20_000);
        let frame = |bytes: &[u8]| compress_to_vec(bytes, CompressionLevel::Fastest);
        let note = [
            &0x184d_2a53_u32.to_le_bytes()[..],
            &3_u32.to_le_bytes(),
            b"abc",
        ]
        .concat();
        let packed = [note.clone(), frame(&text), note, frame(b""), frame(b"end")].concat();
        assert!(unpacked(&packed).expect("read") == [&text[..], b"end"].concat());
        assert_eq!(unpacked(b"").expect("nothing"), b"");
        for cut in [1, 7, 10, 40, packed.len() - 1] {
            assert!(unpacked(&packed[..cut]).is_err(), "cut at {cut}");
        }
        assert!(unpacked(b"not packed at all").is_err());
    }
}
