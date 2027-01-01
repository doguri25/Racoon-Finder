//! The heads of an answer, which curl writes before its body (`-i`): the one that counts is the last.

use std::time::Duration;

use jiff::Timestamp;
use jiff::fmt::rfc2822::DateTimeParser;

use super::Head;
use crate::Trouble;

/// The most bytes of all the heads together.
const MOST: usize = 256 * 1024;

/// How every head begins. The body of no answer of the three does: it is JSON, or a stream of events.
const BEGINNING: &[u8] = b"HTTP/";

/// Takes the heads off the front of what curl writes, however that is cut.
///
/// A proxy has a head of its own (`200 Connection established`), and a server can send one that says to go
/// on (`100 Continue`). Behind each of them comes another.
pub(crate) struct Heads {
    stage: Stage,
    /// The line, or the first bytes behind a head, that came so far.
    begun: Vec<u8>,
    size: usize,
    head: Head,
    /// Asked for in thousandths of a second, which is then the more exact.
    has_exact: bool,
    /// What a date in a head is counted from.
    now: Timestamp,
}

#[derive(PartialEq)]
enum Stage {
    Status,
    Headers,
    /// Behind a head, where another can follow.
    Between,
    Body,
}

impl Heads {
    pub fn new(now: Timestamp) -> Heads {
        Heads {
            stage: Stage::Status,
            begun: Vec::new(),
            size: 0,
            head: Head::default(),
            has_exact: false,
            now,
        }
    }

    /// Takes the next bytes, and gives `hear` those of the body.
    pub fn take(&mut self, bytes: &[u8], hear: &mut dyn FnMut(&[u8])) -> Result<(), Trouble> {
        let mut rest = bytes;
        while !rest.is_empty() {
            match self.stage {
                Stage::Body => {
                    hear(rest);
                    break;
                }
                Stage::Between => {
                    self.begun.push(rest[0]);
                    rest = &rest[1..];
                    if self.begun == BEGINNING {
                        self.stage = Stage::Status;
                    } else if !BEGINNING.starts_with(&self.begun) {
                        self.stage = Stage::Body;
                        hear(&std::mem::take(&mut self.begun));
                    }
                }
                Stage::Status | Stage::Headers => {
                    let end = rest.iter().position(|byte| *byte == b'\n');
                    let (line, behind) = rest.split_at(end.map_or(rest.len(), |end| end + 1));
                    self.size += line.len();
                    if self.size > MOST {
                        return Err(Trouble::Broken);
                    }
                    self.begun.extend_from_slice(line);
                    rest = behind;
                    if end.is_some() {
                        let line = std::mem::take(&mut self.begun);
                        self.end_line(line.trim_ascii_end())?;
                    }
                }
            }
        }
        Ok(())
    }

    /// The head that counts, once all has come.
    pub fn finish(self, hear: &mut dyn FnMut(&[u8])) -> Result<Head, Trouble> {
        match self.stage {
            Stage::Status | Stage::Headers => Err(Trouble::Broken),
            Stage::Body => Ok(self.head),
            Stage::Between => {
                if !self.begun.is_empty() {
                    hear(&self.begun);
                }
                Ok(self.head)
            }
        }
    }

    fn end_line(&mut self, line: &[u8]) -> Result<(), Trouble> {
        if self.stage == Stage::Status {
            self.head = Head {
                status: status(line).ok_or(Trouble::Broken)?,
                retry_after: None,
            };
            self.has_exact = false;
            self.stage = Stage::Headers;
        } else if line.is_empty() {
            self.stage = Stage::Between;
        } else if let Some((name, value)) = header(line) {
            if name.eq_ignore_ascii_case("retry-after-ms") {
                if let Ok(time) = value.parse() {
                    self.head.retry_after = Some(Duration::from_millis(time));
                    self.has_exact = true;
                }
            } else if name.eq_ignore_ascii_case("retry-after") && !self.has_exact {
                self.head.retry_after = self.time_of(value);
            }
        }
        Ok(())
    }

    /// A time to wait, which is given in seconds or as the moment when it is over.
    fn time_of(&self, value: &str) -> Option<Duration> {
        if let Ok(seconds) = value.parse() {
            return Some(Duration::from_secs(seconds));
        }
        let over = DateTimeParser::new().parse_timestamp(value).ok()?;
        Some(Duration::try_from(over.duration_since(self.now)).unwrap_or_default())
    }
}

/// The number in `HTTP/2 200` or `HTTP/1.1 200 OK`.
fn status(line: &[u8]) -> Option<u16> {
    let line = line.strip_prefix(BEGINNING)?;
    let mut words = line.split(|byte| *byte == b' ');
    let number = words.nth(1).filter(|number| number.len() == 3)?;
    std::str::from_utf8(number).ok()?.parse().ok()
}

fn header(line: &[u8]) -> Option<(&str, &str)> {
    let (name, value) = std::str::from_utf8(line).ok()?.split_once(':')?;
    Some((name, value.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2027-01-01, 12:00:00 in UTC.
    fn now() -> Timestamp {
        "2027-01-01T12:00:00Z".parse().expect("a moment")
    }

    /// The head and the body in `pieces`.
    fn read<'a>(pieces: impl IntoIterator<Item = &'a [u8]>) -> Result<(Head, String), Trouble> {
        let (mut heads, mut body) = (Heads::new(now()), Vec::new());
        let mut hear = |bytes: &[u8]| body.extend_from_slice(bytes);
        for piece in pieces {
            heads.take(piece, &mut hear)?;
        }
        let head = heads.finish(&mut hear)?;
        Ok((head, String::from_utf8(body).expect("text")))
    }

    fn head(status: u16, seconds: Option<u64>) -> Head {
        Head {
            status,
            retry_after: seconds.map(Duration::from_secs),
        }
    }

    #[test]
    fn heads_before_the_last_are_passed_over() {
        let answer = b"HTTP/1.1 200 Connection established\r\nRetry-After: 9\r\n\r\n\
                       HTTP/1.1 100 Continue\r\n\r\n\
                       HTTP/2 429 \r\ncontent-type: application/json\r\nretry-after: 7\r\n\r\n\
                       {\"error\":1}";
        assert_eq!(
            read([answer.as_slice()]),
            Ok((head(429, Some(7)), "{\"error\":1}".to_owned()))
        );
        // What was asked of an earlier one is not asked by the last.
        let answer = b"HTTP/1.1 200 OK\r\nRetry-After: 9\r\n\r\nHTTP/1.1 503 Busy\r\n\r\n";
        assert_eq!(
            read([answer.as_slice()]),
            Ok((head(503, None), String::new()))
        );
    }

    #[test]
    fn a_head_in_pieces_is_read() {
        let answer: &[u8] =
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nRETRY-AFTER:  3 \r\n\r\nHT\r\n\r\nx";
        let meant = Ok((head(200, Some(3)), "HT\r\n\r\nx".to_owned()));
        assert_eq!(read([answer]), meant);
        assert_eq!(read(answer.chunks(1)), meant);
        for at in 0..answer.len() {
            let (first, second) = answer.split_at(at);
            assert_eq!(read([first, second]), meant, "{at}");
        }
        // A body that ends where it could have been another head.
        let short = b"HTTP/2 200\n\nHTT".as_slice();
        assert_eq!(
            read(short.chunks(1)),
            Ok((head(200, None), "HTT".to_owned()))
        );
    }

    #[test]
    fn a_time_to_wait_has_three_forms() {
        for (lines, meant) in [
            ("retry-after: 20", Some(Duration::from_secs(20))),
            ("retry-after-ms: 1500", Some(Duration::from_millis(1_500))),
            (
                "retry-after-ms: 1500\r\nretry-after: 2",
                Some(Duration::from_millis(1_500)),
            ),
            (
                "retry-after: 2\r\nretry-after-ms: 1500",
                Some(Duration::from_millis(1_500)),
            ),
            (
                "retry-after: Fri, 01 Jan 2027 12:00:30 GMT",
                Some(Duration::from_secs(30)),
            ),
            // Over already.
            (
                "retry-after: Fri, 01 Jan 2027 11:00:00 GMT",
                Some(Duration::ZERO),
            ),
            ("retry-after: soon", None),
            ("retry-after: -5", None),
            ("retry-after:", None),
            ("x-retry-after: 5", None),
            ("no header", None),
        ] {
            let answer = format!("HTTP/2 429\r\n{lines}\r\n\r\n");
            let (head, _) = read([answer.as_bytes()]).expect("a head");
            assert_eq!(head.retry_after, meant, "{lines}");
        }
    }

    #[test]
    fn what_is_no_head_is_broken() {
        for answer in [
            b"".as_slice(),
            b"<html>",
            b"<html>\n",
            b"HTTP/1.1\r\n\r\n",
            b"HTTP/1.1 2000 OK\r\n\r\n",
            b"HTTP/1.1 abc\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nno: end",
        ] {
            assert_eq!(read([answer]), Err(Trouble::Broken));
        }
        let endless = std::iter::once(b"HTTP/1.1 200 OK\r\n".as_slice()).chain(
            std::iter::repeat_n(b"more: and more\r\n".as_slice(), 100_000),
        );
        assert_eq!(read(endless), Err(Trouble::Broken));
    }
}
