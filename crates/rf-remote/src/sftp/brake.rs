//! Where this crate, in which every call blocks, meets the runtime of `russh`, in which none may.
//!
//! What waits in there is ended by a [`Brake`]: the call of a thread, and the tasks that read and write a
//! connection. Those would go on for as long as the server wants otherwise, as one that has to send
//! something to a server that takes nothing.

use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::{io, mem};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::runtime::{Builder, Handle, Runtime};

/// The runtime, with one thread for all servers. It is there for as long as somebody holds it: who makes no
/// connection has none, and it ends with the last one.
pub(super) struct Engine {
    handle: Handle,
    runtime: Option<Runtime>,
}

impl Engine {
    pub(super) fn start() -> io::Result<Engine> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("rf-remote-sftp")
            .enable_io()
            .enable_time()
            .build()?;
        Ok(Engine {
            handle: runtime.handle().clone(),
            runtime: Some(runtime),
        })
    }

    /// Blocks this thread until `work` is done, or `brake` is pulled. What is left of it is dropped inside
    /// the runtime, where it may have to start something to clean up.
    pub(super) fn wait<T>(
        &self,
        brake: &Brake,
        work: impl Future<Output = io::Result<T>>,
    ) -> io::Result<T> {
        self.handle.block_on(async {
            let mut work = pin!(work);
            let either = poll_fn(|context| match brake.hold(Who::Caller, context) {
                Ok(()) => work.as_mut().poll(context),
                Err(error) => Poll::Ready(Err(error)),
            });
            either.await
        })
    }

    /// Goes on with `work` while nobody waits for it.
    pub(super) fn leave(&self, work: impl Future<Output = ()> + Send + 'static) {
        self.handle.spawn(work);
    }

    /// Begins with `work`, which sends something, and does not wait for what comes of it.
    pub(super) fn post(&self, work: impl Future) {
        self.handle.block_on(async {
            let mut work = pin!(work);
            let begin = poll_fn(|context| {
                drop(work.as_mut().poll(context));
                Poll::Ready(())
            });
            begin.await;
        });
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            // What is still in there is dropped there, and nobody waits for it.
            runtime.shutdown_background();
        }
    }
}

/// Ends what waits with it, once and for all.
#[derive(Clone, Default)]
pub(super) struct Brake(Arc<Mutex<Held>>);

#[derive(Default)]
struct Held {
    is_pulled: bool,
    /// One of each kind waits with a brake at a time.
    waiting: [Option<Waker>; 3],
}

#[derive(Clone, Copy)]
enum Who {
    Caller,
    Reader,
    Writer,
}

impl Brake {
    /// This waits for nothing.
    pub(super) fn pull(&self) {
        let waiting = {
            let mut held = self.lock();
            held.is_pulled = true;
            mem::take(&mut held.waiting)
        };
        for waker in waiting.into_iter().flatten() {
            waker.wake();
        }
    }

    /// Fails when it was pulled, and has `who` woken when it is.
    fn hold(&self, who: Who, context: &Context<'_>) -> io::Result<()> {
        let mut held = self.lock();
        if held.is_pulled {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        let waiting = &mut held.waiting[who as usize];
        if !matches!(waiting, Some(waker) if waker.will_wake(context.waker())) {
            *waiting = Some(context.waker().clone());
        }
        Ok(())
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Pulls a [`Brake`] when it is dropped.
pub(super) struct Pulls(pub(super) Brake);

impl Drop for Pulls {
    fn drop(&mut self) {
        self.0.pull();
    }
}

/// A stream that fails once its [`Brake`] is pulled.
pub(super) struct Cut<S> {
    stream: S,
    brake: Brake,
}

impl<S> Cut<S> {
    pub(super) fn new(stream: S, brake: &Brake) -> Cut<S> {
        Cut {
            stream,
            brake: brake.clone(),
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Cut<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.brake.hold(Who::Reader, context)?;
        Pin::new(&mut self.stream).poll_read(context, buffer)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Cut<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.brake.hold(Who::Writer, context)?;
        Pin::new(&mut self.stream).poll_write(context, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.brake.hold(Who::Writer, context)?;
        Pin::new(&mut self.stream).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.brake.hold(Who::Writer, context)?;
        Pin::new(&mut self.stream).poll_shutdown(context)
    }
}

#[cfg(test)]
mod tests {
    use std::future::pending;
    use std::sync::Weak;
    use std::thread;
    use std::time::{Duration, Instant};

    use tokio::sync::oneshot;

    use super::*;

    /// A stream on which nothing ever happens.
    struct Nothing;

    impl AsyncRead for Nothing {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    impl AsyncWrite for Nothing {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Pending
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    fn pull_later(brake: &Brake) -> thread::JoinHandle<()> {
        let brake = brake.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            brake.pull();
        })
    }

    #[test]
    fn what_waits_ends_when_the_brake_is_pulled() {
        let (engine, brake) = (Engine::start().unwrap(), Brake::default());
        assert_eq!(engine.wait(&brake, async { Ok(1) }).unwrap(), 1);
        let (begun, puller) = (Instant::now(), pull_later(&brake));
        assert!(engine.wait(&brake, pending::<io::Result<()>>()).is_err());
        assert!(begun.elapsed() < Duration::from_secs(5));
        puller.join().unwrap();
        // And nothing that comes after it begins.
        assert!(engine.wait(&brake, async { Ok(1) }).is_err());
    }

    #[test]
    fn a_task_that_is_stuck_ends_when_the_brake_is_pulled() {
        for writes in [false, true] {
            let (engine, brake) = (Engine::start().unwrap(), Brake::default());
            let (tell, told) = oneshot::channel();
            let mut stream = Cut::new(Nothing, &brake);
            engine.handle.spawn(async move {
                let ended = poll_fn(|context| {
                    let stream = Pin::new(&mut stream);
                    if writes {
                        stream.poll_write(context, b"x").map(|done| done.is_err())
                    } else {
                        let mut space = [0];
                        let mut buffer = ReadBuf::new(&mut space);
                        stream
                            .poll_read(context, &mut buffer)
                            .map(|done| done.is_err())
                    }
                });
                tell.send(ended.await).unwrap();
            });
            let puller = pull_later(&brake);
            let ended = engine.wait(&Brake::default(), async { Ok(told.await) });
            assert_eq!(ended.unwrap(), Ok(true));
            puller.join().unwrap();
        }
    }

    #[test]
    fn nothing_runs_after_the_last_has_let_go() {
        let engine = Arc::new(Engine::start().unwrap());
        let inside = Arc::new(());
        let left: Weak<()> = Arc::downgrade(&inside);
        engine.handle.spawn(async move {
            pending::<()>().await;
            drop(inside);
        });
        let other = Arc::clone(&engine);
        drop(engine);
        thread::sleep(Duration::from_millis(50));
        assert!(left.upgrade().is_some());
        drop(other);
        for _ in 0..1_000 {
            if left.upgrade().is_none() {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("the task is still there");
    }
}
