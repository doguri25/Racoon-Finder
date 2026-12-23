//! The worker that reads the photos of the photo viewer ([`ReadPhotos`], VIEW-04), one at a time,
//! the most wanted first.
//!
//! A request takes the place of the one before: what of that one still waits is dropped, and what
//! is being read stops, unless the new request wants it too and nothing more urgent. After a move
//! to a photo that is not read yet, that is the photo itself alone: the ones beside it wait for it.
//! Nothing a viewer waits for is lost: a read that panics, or that no thread can be started for,
//! says that the photo cannot be read.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use rf_core::VPath;
use rf_vfs::CancelToken;

use crate::state::photo::{NoPhoto, Read};
use crate::state::viewer::ReadPhotos;

/// What reads a photo; `None` when its token stopped it.
type Work = dyn Fn(&VPath, &CancelToken) -> Option<Read> + Send + Sync;
/// Takes what came of the photo with a place in the list of a viewer, by its number.
type Deliver = dyn Fn(u64, usize, Read) + Send + Sync;

/// Hands photos to its worker, which gives what came of each to `deliver` on its own thread (on the
/// caller's when no thread can be started). The worker starts with the first photo and ends when
/// this goes.
pub struct PhotoReader {
    shared: Arc<Shared>,
    work: Arc<Work>,
    deliver: Arc<Deliver>,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

struct Queue {
    /// The viewer that asked, and its photos that wait, the most wanted first.
    viewer: u64,
    waiting: VecDeque<(usize, VPath)>,
    /// When the first of them may start.
    due: Instant,
    /// What is being read: the viewer, the photo's place, and what stops it.
    running: Option<(u64, usize, CancelToken)>,
    started: bool,
    closed: bool,
}

impl Queue {
    /// Stops what is being read: what comes of it is dropped.
    fn stop_running(&mut self) {
        if let Some((_, _, token)) = self.running.take() {
            token.cancel();
        }
    }
}

impl PhotoReader {
    /// A reader that reads with `work` and gives what came of each photo to `deliver`.
    pub fn new(
        work: impl Fn(&VPath, &CancelToken) -> Option<Read> + Send + Sync + 'static,
        deliver: impl Fn(u64, usize, Read) + Send + Sync + 'static,
    ) -> PhotoReader {
        PhotoReader {
            shared: Arc::new(Shared {
                queue: Mutex::new(Queue {
                    viewer: 0,
                    waiting: VecDeque::new(),
                    due: Instant::now(),
                    running: None,
                    started: false,
                    closed: false,
                }),
                wake: Condvar::new(),
            }),
            work: Arc::new(work),
            deliver: Arc::new(deliver),
        }
    }

    /// Reads the photos of `request`, in the place of those asked for before.
    pub fn read(&self, request: ReadPhotos) {
        let mut queue = lock(&self.shared);
        let mut waiting: VecDeque<_> = request.photos.into();
        let kept = queue.running.as_ref().and_then(|(viewer, index, _)| {
            // What is on screen waits for nothing else.
            let wanted = if request.waited_for { 1 } else { waiting.len() };
            let mut wanted = waiting.iter().take(wanted);
            wanted.position(|(at, _)| *viewer == request.viewer && at == index)
        });
        match kept {
            Some(place) => {
                waiting.remove(place);
            }
            None => queue.stop_running(),
        }
        queue.viewer = request.viewer;
        queue.waiting = waiting;
        queue.due = Instant::now() + request.rest;
        if !queue.started && !queue.waiting.is_empty() {
            let shared = Arc::clone(&self.shared);
            let (work, deliver) = (Arc::clone(&self.work), Arc::clone(&self.deliver));
            let spawned = std::thread::Builder::new()
                .name("rf-ui-photos".to_owned())
                .spawn(move || run(&shared, &*work, &*deliver));
            if spawned.is_err() {
                let failed = std::mem::take(&mut queue.waiting);
                drop(queue);
                for (index, _) in failed {
                    (self.deliver)(request.viewer, index, Err(NoPhoto::Unavailable));
                }
                return;
            }
            queue.started = true;
        }
        drop(queue);
        self.shared.wake.notify_one();
    }

    /// Reads nothing more, and stops what is being read.
    pub fn stop(&self) {
        let mut queue = lock(&self.shared);
        queue.waiting.clear();
        queue.stop_running();
    }
}

impl Drop for PhotoReader {
    fn drop(&mut self) {
        self.stop();
        lock(&self.shared).closed = true;
        self.shared.wake.notify_one();
    }
}

impl std::fmt::Debug for PhotoReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhotoReader").finish_non_exhaustive()
    }
}

fn lock(shared: &Shared) -> MutexGuard<'_, Queue> {
    shared.queue.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Marks the worker as no longer running when its thread ends, however it ends, so that the next
/// request starts another one.
struct Ended<'a>(&'a Shared);

impl Drop for Ended<'_> {
    fn drop(&mut self) {
        let mut queue = lock(self.0);
        queue.started = false;
        queue.running = None;
    }
}

/// The worker: the photos that wait, each in turn, until the [`PhotoReader`] goes.
fn run(shared: &Shared, work: &Work, deliver: &Deliver) {
    let _ended = Ended(shared);
    while let Some((viewer, index, path, token)) = next(shared) {
        let read = catch_unwind(AssertUnwindSafe(|| work(&path, &token)))
            .unwrap_or(Some(Err(NoPhoto::Unavailable)));
        let wanted = {
            let mut queue = lock(shared);
            let wanted = !token.is_cancelled();
            if wanted {
                queue.running = None;
            }
            wanted
        };
        if let Some(read) = read.filter(|_| wanted) {
            let _ = catch_unwind(AssertUnwindSafe(|| deliver(viewer, index, read)));
        }
    }
}

/// The next photo to read, once its time has come; `None` when the [`PhotoReader`] is gone.
fn next(shared: &Shared) -> Option<(u64, usize, VPath, CancelToken)> {
    let mut queue = lock(shared);
    loop {
        if queue.closed {
            return None;
        }
        let now = Instant::now();
        if queue.waiting.is_empty() {
            queue = shared
                .wake
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        } else if queue.due > now {
            let rest = queue.due - now;
            queue = shared
                .wake
                .wait_timeout(queue, rest)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        } else if let Some((index, path)) = queue.waiting.pop_front() {
            let token = CancelToken::new();
            let viewer = queue.viewer;
            queue.running = Some((viewer, index, token.clone()));
            return Some((viewer, index, path, token));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::Duration;

    use super::*;

    const LONG: Duration = Duration::from_secs(10);

    fn request(viewer: u64, indices: &[usize], waited_for: bool) -> ReadPhotos {
        let folder = std::env::temp_dir();
        ReadPhotos {
            viewer,
            photos: indices
                .iter()
                .map(|index| {
                    let path = folder.join(format!("{index}.jpg"));
                    (*index, VPath::local(path).expect("a local path"))
                })
                .collect(),
            waited_for,
            rest: Duration::ZERO,
        }
    }

    /// A reader whose photos cannot be read, each once the test lets it go on; it tells what it
    /// starts and whether it was stopped, and what it answers.
    struct Bench {
        reader: PhotoReader,
        starts: Receiver<String>,
        go_on: Sender<()>,
        stopped: Receiver<String>,
        answers: Receiver<(u64, usize)>,
    }

    fn bench() -> Bench {
        let (started, starts) = mpsc::channel();
        let (go_on, gate) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let (answered, answers) = mpsc::channel();
        let (started, gate) = (Mutex::new(started), Mutex::new(gate));
        let (stop, answered) = (Mutex::new(stop), Mutex::new(answered));
        let reader = PhotoReader::new(
            move |path, token| {
                let name = path.file_name()?.to_string_lossy().into_owned();
                let _ = started.lock().ok()?.send(name.clone());
                // The decoder's bug below ends one read with the lock held.
                let gate = gate.lock().unwrap_or_else(PoisonError::into_inner);
                let until = Instant::now() + LONG;
                while Instant::now() < until {
                    if gate.recv_timeout(Duration::from_millis(2)).is_ok() {
                        assert!(name != "13.jpg", "a decoder's bug");
                        return Some(Err(NoPhoto::NoCodec));
                    }
                    if token.is_cancelled() {
                        let _ = stop.lock().ok()?.send(name);
                        return None;
                    }
                }
                None
            },
            move |viewer, index, _| {
                if let Ok(answered) = answered.lock() {
                    let _ = answered.send((viewer, index));
                }
            },
        );
        Bench {
            reader,
            starts,
            go_on,
            stopped,
            answers,
        }
    }

    impl Bench {
        fn starts(&self, name: &str) {
            let started = self.starts.recv_timeout(LONG).expect("a photo is read");
            assert_eq!(started, name);
        }

        fn finish(&self, viewer: u64, index: usize) {
            self.go_on.send(()).expect("the worker is there");
            let answer = self.answers.recv_timeout(LONG).expect("an answer");
            assert_eq!(answer, (viewer, index));
        }
    }

    #[test]
    fn the_photos_are_read_in_their_order() {
        let bench = bench();
        bench.reader.read(request(1, &[4, 5, 3], true));
        for index in [4, 5, 3] {
            bench.starts(&format!("{index}.jpg"));
            bench.finish(1, index);
        }
    }

    #[test]
    fn what_is_on_screen_stops_what_was_read_ahead() {
        let bench = bench();
        bench.reader.read(request(1, &[4, 5, 6], true));
        bench.starts("4.jpg");
        bench.finish(1, 4);
        bench.starts("5.jpg");
        // On to the photo being read: it goes on.
        bench.reader.read(request(1, &[5, 6, 7], true));
        bench.finish(1, 5);
        bench.starts("6.jpg");
        // Far away: the one being read is of no use now, though it is wanted after that one.
        bench.reader.read(request(1, &[9, 6], true));
        assert_eq!(bench.stopped.recv_timeout(LONG).expect("stopped"), "6.jpg");
        bench.starts("9.jpg");
        bench.finish(1, 9);
        bench.starts("6.jpg");
        // While what is on screen is read already, what is being read goes on.
        bench.reader.read(request(1, &[8, 6], false));
        bench.finish(1, 6);
        bench.starts("8.jpg");
        // Another viewer's photo with the same place is another photo.
        bench.reader.read(request(2, &[8], true));
        assert_eq!(bench.stopped.recv_timeout(LONG).expect("stopped"), "8.jpg");
        bench.starts("8.jpg");
        bench.finish(2, 8);
        assert!(bench.answers.try_recv().is_err());
    }

    #[test]
    fn stopping_reads_nothing_more() {
        let bench = bench();
        bench.reader.read(request(1, &[4, 5], true));
        bench.starts("4.jpg");
        bench.reader.stop();
        assert_eq!(bench.stopped.recv_timeout(LONG).expect("stopped"), "4.jpg");
        assert!(
            bench
                .starts
                .recv_timeout(Duration::from_millis(50))
                .is_err()
        );
        // It goes on with the next request, and so it does after a decoder's bug.
        bench.reader.read(request(1, &[13, 14], true));
        bench.starts("13.jpg");
        bench.finish(1, 13);
        bench.starts("14.jpg");
        bench.finish(1, 14);
    }

    #[test]
    fn a_key_held_down_starts_nothing_until_it_rests() {
        let bench = bench();
        for index in 0..20 {
            let quick = ReadPhotos {
                rest: Duration::from_millis(200),
                ..request(1, &[index, index + 1], true)
            };
            bench.reader.read(quick);
        }
        bench.starts("19.jpg");
        bench.finish(1, 19);
        bench.starts("20.jpg");
    }
}
