//! An answer that comes bit by bit: the lines of a stream, put together into its events.

use crate::Trouble;

/// The longest event. The longest known one is the last of `ChatGPT`, which repeats the whole answer.
const LONGEST: usize = 1024 * 1024;

/// Puts events together from bytes that are cut anywhere, in the middle of a letter too.
///
/// What ends without the empty line behind an event was no whole event, and is not told.
#[derive(Default)]
pub(crate) struct Events {
    /// The line that has not ended yet.
    line: Vec<u8>,
    /// The data of the event so far: of each of its lines, with a line break behind it.
    data: Vec<u8>,
}

impl Events {
    /// Takes the next bytes, and gives `each` the data of every event that ends in them. The names of the
    /// events are passed over, as the data repeats them.
    pub fn take(&mut self, bytes: &[u8], each: &mut dyn FnMut(&str)) -> Result<(), Trouble> {
        let mut rest = bytes;
        while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
            self.grow(&rest[..end])?;
            rest = &rest[end + 1..];
            self.end_line(each)?;
        }
        self.grow(rest)
    }

    /// Adds to the line, as long as the event does not get too long.
    fn grow(&mut self, bytes: &[u8]) -> Result<(), Trouble> {
        if self.line.len() + self.data.len() + bytes.len() > LONGEST {
            return Err(Trouble::Broken);
        }
        self.line.extend_from_slice(bytes);
        Ok(())
    }

    fn end_line(&mut self, each: &mut dyn FnMut(&str)) -> Result<(), Trouble> {
        let line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
        if line.is_empty() {
            if let Some((_, data)) = self.data.split_last() {
                each(std::str::from_utf8(data).map_err(|_| Trouble::Broken)?);
            }
            self.data.clear();
        } else if let Some(data) = line.strip_prefix(b"data:") {
            self.data
                .extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
            self.data.push(b'\n');
        }
        self.line.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The events in `pieces`.
    fn events<'a>(pieces: impl IntoIterator<Item = &'a [u8]>) -> Result<Vec<String>, Trouble> {
        let (mut events, mut told) = (Events::default(), Vec::new());
        for piece in pieces {
            events.take(piece, &mut |data| told.push(data.to_owned()))?;
        }
        Ok(told)
    }

    #[test]
    fn events_split_anywhere_are_whole() {
        let stream = "event: a\ndata: {\"t\":\"가정 😀\"}\n\n: a word aside\nid: 7\r\ndata:one\r\n\
                      data: two\r\ndata\r\n\r\n\n\nevent: nothing\n\ndata:  c\n\ndata: lost";
        let meant = ["{\"t\":\"가정 😀\"}", "one\ntwo", " c"];
        let bytes = stream.as_bytes();
        assert_eq!(events([bytes]).expect("a stream"), meant);
        assert_eq!(events(bytes.chunks(1)).expect("a stream"), meant);
        for at in 0..bytes.len() {
            let (first, second) = bytes.split_at(at);
            assert_eq!(events([first, second]).expect("a stream"), meant, "{at}");
        }
    }

    #[test]
    fn the_streams_of_the_three_are_read() {
        for (stream, count) in [
            (include_str!("fixtures/claude-stream.txt"), 7),
            (include_str!("fixtures/chatgpt-stream.txt"), 10),
            (include_str!("fixtures/gemini-stream.txt"), 8),
        ] {
            let told = events([stream.as_bytes()]).expect("a stream");
            assert_eq!(told.len(), count);
            assert!(told.iter().all(|data| data.ends_with('}')));
        }
    }

    #[test]
    fn an_event_without_end_is_refused() {
        // One line that goes on and on.
        let piece = [b'x'; 1000];
        let endless = std::iter::repeat_n(piece.as_slice(), 2_000);
        assert_eq!(events(endless), Err(Trouble::Broken));
        // One event of more and more lines.
        let line = [b"data: ".as_slice(), &piece, b"\n"].concat();
        let endless = std::iter::repeat_n(line.as_slice(), 2_000);
        assert_eq!(events(endless), Err(Trouble::Broken));
        // A stream as long of events that end is none.
        let event = [b"data: ".as_slice(), &piece, b"\n\n"].concat();
        let long = std::iter::repeat_n(event.as_slice(), 2_000);
        assert_eq!(events(long).expect("a stream").len(), 2_000);
    }

    #[test]
    fn what_is_no_text_is_refused() {
        assert_eq!(
            events([b"data: \xff\xfe\n\n".as_slice()]),
            Err(Trouble::Broken)
        );
        // An error is no stream, and has no events.
        assert_eq!(
            events([b"{\"error\":\n{\"data\": 1}}\n\n".as_slice()]),
            Ok(Vec::new())
        );
    }
}
