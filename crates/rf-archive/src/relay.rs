//! What a library hands out by itself, one item after the other, as a [`Run`].
//!
//! The library works on a thread of its own, which waits while nobody reads: a few pieces are ready
//! at most. It ends with the [`Relay`], also in the middle of an item.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};

use rf_core::ArchiveProblem;

use crate::pass::Run;

/// How much is handed over at once.
const PIECE: usize = 64 << 10;
/// How many pieces can wait for the reader.
const READY: usize = 4;

enum Message {
    /// The item that starts: its place in the list.
    Item(usize),
    Bytes(Vec<u8>),
    /// The bytes of the item it is at are not the ones that were packed. The next one may be right.
    Bad,
    End(io::Result<()>),
}

/// The side of the library. Each call fails when nobody reads any more: the work is to end then.
pub(crate) struct Feed(SyncSender<Message>);

impl Feed {
    fn send(&self, message: Message) -> io::Result<()> {
        self.0
            .send(message)
            .map_err(|_| io::Error::other("nobody reads"))
    }

    /// The bytes that come next are of the item `at` of the list.
    pub(crate) fn item(&self, at: usize) -> io::Result<()> {
        self.send(Message::Item(at))
    }

    /// Hands over all of `from`. The piece in which it fails is not: what is damaged gives no byte
    /// that may be wrong, as far as that is known by then.
    pub(crate) fn all_of(&self, from: &mut dyn Read) -> io::Result<()> {
        self.all_right(from, |_| true).map(drop)
    }

    /// Hands over the pieces of `from` for as long as `is_right` says that they are; `false` when
    /// it did not of one, which is not handed over.
    pub(crate) fn all_right(
        &self,
        from: &mut dyn Read,
        mut is_right: impl FnMut(&[u8]) -> bool,
    ) -> io::Result<bool> {
        loop {
            let mut piece = Vec::with_capacity(PIECE);
            let read = from
                .take(PIECE.try_into().unwrap_or(u64::MAX))
                .read_to_end(&mut piece)?;
            if !is_right(&piece) {
                return Ok(false);
            }
            if read > 0 {
                self.send(Message::Bytes(piece))?;
            }
            if read < PIECE {
                return Ok(true);
            }
        }
    }

    /// The item it is at is damaged, and only that one.
    pub(crate) fn bad(&self) -> io::Result<()> {
        self.send(Message::Bad)
    }

    /// Takes the bytes of the item it is at. The last of them go on their way with a flush.
    pub(crate) fn writer(&self) -> Writer {
        Writer {
            feed: Feed(self.0.clone()),
            piece: Vec::new(),
        }
    }
}

/// See [`Feed::writer`].
pub(crate) struct Writer {
    feed: Feed,
    piece: Vec<u8>,
}

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let taken = buf.len().min(PIECE - self.piece.len());
        self.piece.extend_from_slice(&buf[..taken]);
        if self.piece.len() == PIECE {
            self.flush()?;
        }
        Ok(taken)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.piece.is_empty() {
            return Ok(());
        }
        let piece = std::mem::take(&mut self.piece);
        self.feed.send(Message::Bytes(piece))
    }
}

/// How the work ended.
enum End {
    Well,
    /// What a later call says again.
    Badly(io::ErrorKind, Option<ArchiveProblem>),
}

/// The side of the reader.
pub(crate) struct Relay {
    /// There until it is dropped.
    from: Option<Receiver<Message>>,
    thread: Option<JoinHandle<()>>,
    /// What was taken and is still to be looked at.
    ahead: VecDeque<Message>,
    /// The piece it is in, and how much of it was read.
    piece: Vec<u8>,
    read: usize,
    /// Whether the item it is at is damaged.
    bad: bool,
    end: Option<End>,
}

impl Relay {
    /// Starts `work`, which says what it comes to, and waits for the first bytes, or for the end of
    /// an item that has none: from there on the archive's file is open, and an error in front of
    /// them, which is where a wrong password shows, is given back here.
    pub(crate) fn start(
        work: impl FnOnce(&Feed) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Relay> {
        let (to, from) = mpsc::sync_channel(READY);
        let thread = thread::Builder::new()
            .name("archive".to_owned())
            .spawn(move || {
                let feed = Feed(to);
                let done = work(&feed);
                // Nobody may be there to hear it.
                let _ = feed.send(Message::End(done));
            })?;
        let relay = Relay {
            from: Some(from),
            thread: Some(thread),
            ahead: VecDeque::new(),
            piece: Vec::new(),
            read: 0,
            bad: false,
            end: None,
        };
        relay.begun()
    }

    fn begun(mut self) -> io::Result<Relay> {
        let mut items = 0;
        while let Some(message) = self.receive()? {
            let is_item = matches!(message, Message::Item(_));
            items += usize::from(is_item);
            self.ahead.push_back(message);
            if !is_item || items == 2 {
                break;
            }
        }
        Ok(self)
    }

    /// The next message; `None` at the end.
    fn receive(&mut self) -> io::Result<Option<Message>> {
        match self.end {
            Some(End::Well) => return Ok(None),
            Some(End::Badly(_, Some(problem))) => return Err(problem.into()),
            Some(End::Badly(kind, None)) => return Err(kind.into()),
            None => {}
        }
        let received = self.from.as_ref().and_then(|from| from.recv().ok());
        // Without an end the library gave up on what it read, in a panic.
        let done = match received {
            Some(Message::End(done)) => done,
            Some(message) => return Ok(Some(message)),
            None => Err(ArchiveProblem::Damaged.into()),
        };
        self.end = Some(match &done {
            Ok(()) => End::Well,
            Err(error) => End::Badly(error.kind(), ArchiveProblem::of(error)),
        });
        done.map(|()| None)
    }

    fn next(&mut self) -> io::Result<Option<Message>> {
        match self.ahead.pop_front() {
            Some(message) => Ok(Some(message)),
            None => self.receive(),
        }
    }
}

impl Read for Relay {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.read == self.piece.len() && !buf.is_empty() {
            if self.bad {
                return Err(ArchiveProblem::Damaged.into());
            }
            match self.next()? {
                Some(Message::Bad) => self.bad = true,
                Some(Message::Bytes(piece)) => {
                    self.piece = piece;
                    self.read = 0;
                }
                Some(other) => {
                    self.ahead.push_front(other);
                    return Ok(0);
                }
                None => return Ok(0),
            }
        }
        let ready = &self.piece[self.read..];
        let taken = ready.len().min(buf.len());
        buf[..taken].copy_from_slice(&ready[..taken]);
        self.read += taken;
        Ok(taken)
    }
}

impl Run for Relay {
    fn advance(&mut self) -> io::Result<Option<usize>> {
        self.piece.clear();
        self.read = 0;
        self.bad = false;
        loop {
            match self.next()? {
                Some(Message::Item(at)) => return Ok(Some(at)),
                Some(_) => {}
                None => return Ok(None),
            }
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        // The next word of the library finds nobody.
        self.from = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn text(relay: &mut Relay) -> String {
        let mut text = String::new();
        relay.read_to_string(&mut text).expect("read");
        text
    }

    #[test]
    fn items_come_one_after_the_other() {
        let mut relay = Relay::start(|feed| {
            feed.item(3)?;
            feed.all_of(&mut &b"three"[..])?;
            feed.item(4)?;
            feed.item(7)?;
            let mut writer = feed.writer();
            writer.write_all(b"sev")?;
            writer.write_all(b"en")?;
            writer.flush()?;
            feed.item(9)?;
            feed.all_of(&mut &b"nine"[..])
        })
        .expect("started");
        assert_eq!(text(&mut relay), "", "in front of the first");
        assert_eq!(relay.advance().expect("read"), Some(3));
        assert_eq!(text(&mut relay), "three");
        assert_eq!(text(&mut relay), "");
        assert_eq!(relay.advance().expect("read"), Some(4));
        assert_eq!(text(&mut relay), "");
        // What is not read is passed over.
        assert_eq!(relay.advance().expect("read"), Some(7));
        assert_eq!(relay.advance().expect("read"), Some(9));
        let mut two = [0; 2];
        relay.read_exact(&mut two).expect("read");
        assert_eq!(two, *b"ni");
        assert_eq!(relay.advance().expect("read"), None);
        assert_eq!(relay.advance().expect("read"), None);
        assert_eq!(text(&mut relay), "");
    }

    #[test]
    fn an_error_lasts_and_comes_after_what_was_right() {
        let start = |bytes: usize| {
            Relay::start(move |feed| {
                feed.item(0)?;
                feed.all_of(&mut io::repeat(1).take(bytes as u64))?;
                Err(ArchiveProblem::PasswordWrong.into())
            })
        };
        let wrong = Some(ArchiveProblem::PasswordWrong);
        let early = start(0).map(drop);
        assert_eq!(ArchiveProblem::of(&early.expect_err("wrong")), wrong);
        let mut late = start(3 * PIECE).expect("started");
        assert_eq!(late.advance().expect("read"), Some(0));
        let mut bytes = Vec::new();
        let error = late.read_to_end(&mut bytes).expect_err("wrong");
        assert_eq!(ArchiveProblem::of(&error), wrong);
        assert_eq!(bytes.len(), 3 * PIECE);
        assert_eq!(
            ArchiveProblem::of(&late.advance().expect_err("again")),
            wrong
        );
    }

    #[test]
    fn the_items_behind_a_damaged_one_are_right() {
        let mut relay = Relay::start(|feed| {
            feed.item(0)?;
            let whole = feed.all_right(&mut io::repeat(1).take(PIECE as u64 + 5), |piece| {
                piece.len() == PIECE
            })?;
            assert!(!whole);
            feed.bad()?;
            feed.item(1)?;
            feed.all_of(&mut &b"right"[..])
        })
        .expect("started");
        assert_eq!(relay.advance().expect("read"), Some(0));
        let mut bytes = Vec::new();
        for _ in 0..2 {
            let error = relay.read_to_end(&mut bytes).expect_err("damaged");
            assert_eq!(ArchiveProblem::of(&error), Some(ArchiveProblem::Damaged));
        }
        assert_eq!(bytes.len(), PIECE);
        assert_eq!(relay.advance().expect("read"), Some(1));
        assert_eq!(text(&mut relay), "right");
    }

    #[test]
    fn a_library_that_panics_read_a_damaged_archive() {
        let damaged = Some(ArchiveProblem::Damaged);
        let started = Relay::start(|_| panic!("the test's")).map(drop);
        assert_eq!(ArchiveProblem::of(&started.expect_err("damaged")), damaged);
        let late = Relay::start(|feed| {
            feed.item(0)?;
            feed.item(1)?;
            panic!("the test's")
        });
        let mut relay = late.expect("started");
        relay.advance().expect("read");
        relay.advance().expect("read");
        let error = relay.advance().expect_err("damaged");
        assert_eq!(ArchiveProblem::of(&error), damaged);
    }

    #[test]
    fn a_reader_that_leaves_ends_the_work() {
        let sent = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&sent);
        let mut relay = Relay::start(move |feed| {
            loop {
                feed.item(0)?;
                count.fetch_add(1, Ordering::Relaxed);
            }
        })
        .expect("started");
        relay.advance().expect("read");
        // It waits for the end of the thread.
        drop(relay);
        assert_eq!(Arc::strong_count(&sent), 1);
        assert!(sent.load(Ordering::Relaxed) <= READY + 3);
    }
}
