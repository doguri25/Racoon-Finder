//! The content of files. An answer takes as long as the way there and back, so many pieces are under way at
//! once: they come in any order, come short, or never come.
//!
//! Only the server says where a file ends. That a piece is short, that the size is reached or that the
//! connection is gone says nothing of it. And a piece counts as written once the server has said so.

use std::collections::VecDeque;
use std::fmt;
use std::future::{Future, poll_fn};
use std::io::{self, Read, Write};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use russh_sftp::client::rawsession::{PendingWrite, RawSftpSession};
use russh_sftp::protocol::{FileAttributes, SftpHandle};

use super::files::{Fail, Files, OVERLAP, USUAL};
use crate::session::{Download, Session, Upload};

/// What is under way at the start, and at least.
const BEGIN: usize = 128 * 1024;
const LEAST: usize = 64 * 1024;

/// A server that gives less at a time than this is asked for so much all the same.
const SHORTEST: usize = 1024;

/// An answer after less than this leaves room for more under way, and one after more than the other time
/// says that it is too much: who is stopped, and who asks for something else on the same connection, waits
/// for all of it.
const QUICK: Duration = Duration::from_secs(1);
const LATE: Duration = Duration::from_secs(4);

/// How much is asked for at once. It begins with little, and goes by how long the answers take.
struct Pace {
    /// The longest piece that the server takes.
    longest: usize,
    under_way: usize,
    /// What was asked for before that has nothing to say about what is under way now.
    slowed: Option<Instant>,
}

impl Pace {
    fn new(longest: usize) -> Pace {
        Pace {
            longest,
            under_way: BEGIN,
            slowed: None,
        }
    }

    /// How long the next piece is.
    fn piece(&self) -> usize {
        (self.under_way / OVERLAP).clamp(USUAL.min(self.longest), self.longest)
    }

    /// The answer to what was `asked` for with `len` bytes has come after `took`.
    fn answered(&mut self, len: usize, asked: Instant, took: Duration) {
        if took < QUICK {
            let most = self.longest.saturating_mul(OVERLAP).max(LEAST);
            self.under_way = self.under_way.saturating_add(len).min(most);
        } else if took > LATE && self.slowed.is_none_or(|slowed| asked > slowed) {
            self.under_way = (self.under_way / 2).max(LEAST);
            self.slowed = Some(asked + took);
        }
    }
}

type Answer = Result<Vec<u8>, Fail>;

/// A piece that was asked for.
struct Piece {
    from: u64,
    len: usize,
    asked: Instant,
    coming: Pin<Box<dyn Future<Output = Answer> + Send>>,
    /// What came while it was asked for.
    here: Option<Answer>,
}

impl Piece {
    fn ask(
        raw: &Arc<RawSftpSession>,
        handle: &SftpHandle,
        from: u64,
        len: usize,
        context: &mut Context<'_>,
    ) -> Piece {
        let (raw, handle) = (Arc::clone(raw), handle.clone());
        let wanted = u32::try_from(len).unwrap_or(u32::MAX);
        let mut coming: Pin<Box<dyn Future<Output = Answer> + Send>> = Box::pin(async move {
            let came = raw.read(handle, from, wanted).await;
            came.map(|came| came.data).map_err(Fail::from)
        });
        // Only this sends it.
        let here = match coming.as_mut().poll(context) {
            Poll::Ready(answer) => Some(answer),
            Poll::Pending => None,
        };
        Piece {
            from,
            len,
            asked: Instant::now(),
            coming,
            here,
        }
    }

    /// The answer, and how long it took where that is known: one that was there already came at any time.
    async fn answer(&mut self) -> (Answer, Option<Duration>) {
        if let Some(answer) = self.here.take() {
            return (answer, None);
        }
        let mut has_waited = false;
        let answer = poll_fn(|context| {
            let answer = self.coming.as_mut().poll(context);
            has_waited |= answer.is_pending();
            answer
        });
        let answer = answer.await;
        (answer, has_waited.then(|| self.asked.elapsed()))
    }
}

/// What comes of a file.
pub(super) struct Inbox {
    raw: Arc<RawSftpSession>,
    handle: SftpHandle,
    /// In their order in the file, one behind the other.
    pieces: VecDeque<Piece>,
    /// Where the next one begins.
    next: u64,
    /// How long the file is, as the server says.
    len: Option<u64>,
    /// Set when the file seems to end here, before the end of a piece: the next one has to say so.
    seems_over: Option<u64>,
    is_over: bool,
    failed: Option<Fail>,
    pace: Pace,
    /// What has come and was not taken yet.
    here: Vec<u8>,
    taken: usize,
}

impl Inbox {
    pub(super) fn new(
        raw: Arc<RawSftpSession>,
        handle: SftpHandle,
        from: u64,
        longest: usize,
    ) -> Inbox {
        Inbox {
            raw,
            handle,
            pieces: VecDeque::new(),
            next: from,
            len: None,
            seems_over: None,
            is_over: false,
            failed: None,
            pace: Pace::new(longest),
            here: Vec::new(),
            taken: 0,
        }
    }

    /// Waits for what the server says of the file, and asks for the first pieces meanwhile. They come behind
    /// that: to a slow server all of them together take longer than one answer may.
    pub(super) async fn begin(&mut self) -> Result<FileAttributes, Fail> {
        let raw = Arc::clone(&self.raw);
        let mut found = pin!(raw.fstat(self.handle.clone()));
        // Only this sends it.
        let here = poll_fn(|context| Poll::Ready(found.as_mut().poll(context))).await;
        self.ask_for_more().await;
        let found = match here {
            Poll::Ready(found) => found,
            Poll::Pending => found.await,
        };
        found.map(|found| found.attrs).map_err(Fail::from)
    }

    pub(super) fn expect(&mut self, len: Option<u64>) {
        self.len = len;
    }

    async fn ask_for_more(&mut self) {
        poll_fn(|context| {
            while let Some(len) = self.wanted() {
                let piece = Piece::ask(&self.raw, &self.handle, self.next, len, context);
                self.pieces.push_back(piece);
                self.next = self.next.saturating_add(len as u64);
            }
            Poll::Ready(())
        })
        .await;
    }

    /// How long a piece is to be asked for now.
    fn wanted(&self) -> Option<usize> {
        let piece = self.pace.piece();
        if self.pieces.is_empty() {
            return Some(self.up_to_the_end(piece));
        }
        let under_way: usize = self.pieces.iter().map(|piece| piece.len).sum();
        // Behind the end one is enough, to hear that it is one.
        let is_behind = self.len.is_some_and(|len| self.next > len);
        let has_room = under_way + piece <= self.pace.under_way && self.pieces.len() < OVERLAP;
        (has_room && !is_behind).then(|| self.up_to_the_end(piece))
    }

    fn up_to_the_end(&self, piece: usize) -> usize {
        let left = self.len.and_then(|len| len.checked_sub(self.next));
        match left {
            None | Some(0) => piece,
            Some(left) => usize::try_from(left).map_or(piece, |left| left.min(piece)),
        }
    }

    /// Waits for what comes next, where nothing is left of what has come.
    async fn more(&mut self) -> Result<(), Fail> {
        while self.taken == self.here.len() && !self.is_over {
            if let Some(fail) = self.failed {
                return Err(fail);
            }
            if let Err(fail) = self.take_next().await {
                self.failed = Some(fail);
            }
        }
        Ok(())
    }

    async fn take_next(&mut self) -> Result<(), Fail> {
        self.ask_for_more().await;
        let mut piece = self.pieces.pop_front().ok_or(Fail::ODD)?;
        let (answer, took) = piece.answer().await;
        let bytes = match answer {
            Ok(bytes) => bytes,
            Err(fail) if fail.is_end() => {
                self.is_over = true;
                self.pieces.clear();
                return Ok(());
            }
            Err(fail) => return Err(fail),
        };
        if let Some(end) = self.seems_over.take() {
            // It has grown in the meantime.
            self.begin_again(end);
            return Ok(());
        }
        // Nothing is no answer: there is another one for the end.
        if bytes.is_empty() || bytes.len() > piece.len {
            return Err(Fail::ODD);
        }
        if let Some(took) = took {
            self.pace.answered(bytes.len(), piece.asked, took);
        }
        if bytes.len() < piece.len {
            let end = piece.from.saturating_add(bytes.len() as u64);
            if self.len == Some(end) && !self.pieces.is_empty() {
                self.seems_over = Some(end);
            } else {
                // It may give no more at a time. What was asked for behind it comes too early now.
                self.pace.longest = bytes.len().max(SHORTEST).min(self.pace.longest);
                self.begin_again(end);
            }
        }
        self.here = bytes;
        self.taken = 0;
        Ok(())
    }

    /// Asks for what comes from `next` on, whatever is under way.
    fn begin_again(&mut self, next: u64) {
        self.pieces.clear();
        self.next = next;
    }

    fn take(&mut self, buffer: &mut [u8]) -> usize {
        let here = &self.here[self.taken..];
        let n = here.len().min(buffer.len());
        buffer[..n].copy_from_slice(&here[..n]);
        self.taken += n;
        n
    }
}

/// A file on its way here. Dropped, it goes before its channel.
pub(super) struct Reading {
    inbox: Inbox,
    len: Option<u64>,
    files: Box<Files>,
}

impl Reading {
    pub(super) fn new(mut files: Box<Files>, inbox: Inbox) -> Reading {
        files.is_at_file(true);
        Reading {
            len: inbox.len,
            inbox,
            files,
        }
    }
}

impl fmt::Debug for Reading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Reading")
    }
}

impl Read for Reading {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        self.files.ask(self.inbox.more())?;
        Ok(self.inbox.take(buffer))
    }
}

impl Download for Reading {
    fn len(&self) -> Option<u64> {
        self.len
    }

    fn finish(mut self: Box<Self>) -> io::Result<Box<dyn Session>> {
        self.files.ask(self.inbox.more())?;
        if self.inbox.taken < self.inbox.here.len() {
            return Err(Fail::ODD.into());
        }
        let Reading {
            inbox, mut files, ..
        } = *self;
        files.is_at_file(false);
        files.close(inbox.handle);
        Ok(files)
    }
}

/// A piece that was sent.
struct Sent {
    len: usize,
    asked: Instant,
    answer: PendingWrite,
}

/// What goes into a file.
pub(super) struct Outbox {
    raw: Arc<RawSftpSession>,
    handle: SftpHandle,
    /// Where the next piece goes.
    at: u64,
    /// What is too short for a piece.
    gathered: Vec<u8>,
    sent: VecDeque<Sent>,
    /// The length of those together.
    under_way: usize,
    failed: Option<Fail>,
    pace: Pace,
}

impl Outbox {
    pub(super) fn new(
        raw: Arc<RawSftpSession>,
        handle: SftpHandle,
        at: u64,
        longest: usize,
    ) -> Outbox {
        Outbox {
            raw,
            handle,
            at,
            gathered: Vec::new(),
            sent: VecDeque::new(),
            under_way: 0,
            failed: None,
            pace: Pace::new(longest),
        }
    }

    /// Takes some of `bytes`. That they are there is not said with it.
    async fn take(&mut self, bytes: &[u8]) -> Result<usize, Fail> {
        let piece = self.pace.piece();
        if self.gathered.len() >= piece {
            self.send_gathered().await?;
        }
        if self.gathered.is_empty() && bytes.len() >= piece {
            self.send(&bytes[..piece]).await?;
            return Ok(piece);
        }
        let n = bytes.len().min(piece - self.gathered.len());
        self.gathered.extend_from_slice(&bytes[..n]);
        if self.gathered.len() == piece {
            self.send_gathered().await?;
        }
        Ok(n)
    }

    async fn send_gathered(&mut self) -> Result<(), Fail> {
        let mut gathered = std::mem::take(&mut self.gathered);
        if !gathered.is_empty() {
            self.send(&gathered).await?;
            gathered.clear();
        }
        self.gathered = gathered;
        Ok(())
    }

    async fn send(&mut self, bytes: &[u8]) -> Result<(), Fail> {
        let room = self.pace.under_way.saturating_sub(bytes.len());
        self.hear(room, OVERLAP - 1).await?;
        let sent = self.raw.write_nowait(&self.handle, self.at, bytes);
        let answer = sent.map_err(|error| self.fails(error.into()))?;
        self.sent.push_back(Sent {
            len: bytes.len(),
            asked: Instant::now(),
            answer,
        });
        self.at = self.at.saturating_add(bytes.len() as u64);
        self.under_way += bytes.len();
        Ok(())
    }

    /// Hears the answers that are there, and waits until no more than so many bytes in so many pieces are
    /// without one. What has failed once has failed.
    async fn hear(&mut self, bytes: usize, pieces: usize) -> Result<(), Fail> {
        if let Some(fail) = self.failed {
            return Err(fail);
        }
        loop {
            let has_to_wait = self.under_way > bytes || self.sent.len() > pieces;
            let Some(first) = self.sent.front_mut() else {
                return Ok(());
            };
            let mut has_waited = false;
            let answer = poll_fn(|context| match Pin::new(&mut first.answer).poll(context) {
                Poll::Ready(answer) => Poll::Ready(Some(answer)),
                Poll::Pending if has_to_wait => {
                    has_waited = true;
                    Poll::Pending
                }
                Poll::Pending => Poll::Ready(None),
            });
            let Some(answer) = answer.await else {
                return Ok(());
            };
            if has_waited {
                let took = first.asked.elapsed();
                self.pace.answered(first.len, first.asked, took);
            }
            self.under_way -= first.len;
            self.sent.pop_front();
            answer.map_err(|error| self.fails(error.into()))?;
        }
    }

    fn fails(&mut self, fail: Fail) -> Fail {
        *self.failed.get_or_insert(fail)
    }

    /// Sends what is left and waits for the next answer that is missing. Gives how much was answered, and 0
    /// when nothing is under way any more.
    async fn settle_some(&mut self) -> Result<usize, Fail> {
        let left = self.under_way + self.gathered.len();
        self.send_gathered().await?;
        // To find room for it may have taken an answer already.
        if self.under_way == left {
            self.hear(left.saturating_sub(1), usize::MAX).await?;
        }
        Ok(left - self.under_way)
    }

    /// Waits until the server has said of everything that it is written.
    async fn settle(&mut self) -> Result<(), Fail> {
        self.send_gathered().await?;
        self.hear(0, 0).await
    }
}

/// A file on its way there. Dropped, it goes before its channel.
pub(super) struct Writing {
    outbox: Outbox,
    files: Box<Files>,
}

impl Writing {
    pub(super) fn new(mut files: Box<Files>, outbox: Outbox) -> Writing {
        files.is_at_file(true);
        Writing { outbox, files }
    }
}

impl fmt::Debug for Writing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Writing")
    }
}

impl Write for Writing {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        Ok(self.files.ask(self.outbox.take(bytes))?)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(self.files.ask(self.outbox.settle())?)
    }
}

impl Upload for Writing {
    fn checkpoint(&mut self) -> io::Result<bool> {
        self.flush()?;
        Ok(true)
    }

    fn settle(&mut self) -> io::Result<u64> {
        Ok(self.files.ask(self.outbox.settle_some())? as u64)
    }

    /// Much may be under way, and to a slow server all of it together takes longer than one answer may.
    fn push(&mut self) -> io::Result<u64> {
        self.settle()
    }

    fn finish(mut self: Box<Self>) -> io::Result<Box<dyn Session>> {
        self.flush()?;
        let Writing { outbox, mut files } = *self;
        // A disk of the network says only now that it is full.
        files.ask(outbox.raw.close(outbox.handle))?;
        files.is_at_file(false);
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONGEST: usize = 255 * 1024;

    #[test]
    fn what_is_under_way_goes_by_how_long_it_takes() {
        let (mut pace, now) = (Pace::new(LONGEST), Instant::now());
        assert_eq!(pace.piece(), 32 * 1024);
        for _ in 0..1_000 {
            pace.answered(pace.piece(), now, Duration::from_millis(30));
            assert!(pace.under_way <= LONGEST * OVERLAP);
        }
        assert_eq!(pace.piece(), LONGEST);
        assert_eq!(pace.under_way, LONGEST * OVERLAP);

        // All that was under way then is late, and that is one reason and not sixteen.
        let late = Duration::from_secs(9);
        for _ in 0..OVERLAP {
            pace.answered(LONGEST, now, late);
        }
        assert_eq!(pace.under_way, LONGEST * OVERLAP / 2);
        for round in 1..20 {
            pace.answered(LONGEST, now + late * 2 * round, late);
        }
        assert_eq!(pace.under_way, LEAST);
        assert_eq!(pace.piece(), 32 * 1024);

        // Neither quick nor late.
        pace.answered(LONGEST, now + late * 100, Duration::from_secs(2));
        assert_eq!(pace.under_way, LEAST);
    }

    #[test]
    fn a_server_that_takes_little_gets_little() {
        let mut pace = Pace::new(4_096);
        for _ in 0..100 {
            assert_eq!(pace.piece(), 4_096);
            pace.answered(4_096, Instant::now(), Duration::ZERO);
        }
        assert!(pace.under_way >= 4_096 * OVERLAP);
    }
}
