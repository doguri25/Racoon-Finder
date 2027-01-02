//! Sockets that a [`Stop`] ends.
//!
//! A name is looked up, and a server is waited for, by calls of the system that nothing can end. They are
//! made on a thread of their own, which is left behind when nobody waits for them any more.

use std::io;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use rf_core::RemoteProblem;
use rf_platform::sockets;

use crate::stop::{OnPull, Stop};
use crate::wait::CONNECT;

/// A server with more addresses than this does not get less time for each.
const ADDRESSES: u32 = 4;

/// Does `work` on a thread of its own, and waits for it until `stop` is pulled.
pub(crate) fn aside<T: Send + 'static>(
    stop: &Stop,
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let (tell, told) = mpsc::channel();
    let ends = tell.clone();
    let on_pull = stop.on_pull(move || drop(ends.send(None)));
    let named = thread::Builder::new().name("rf-remote-wait".to_owned());
    named.spawn(move || drop(tell.send(Some(work()))))?;
    let done = told.recv();
    drop(on_pull);
    match done {
        Ok(Some(done)) => done,
        _ => Err(io::ErrorKind::ConnectionAborted.into()),
    }
}

/// Connects to the port `port` of `host`. Nobody there is `ConnectionRefused`.
pub(crate) fn dial(host: &str, port: u16, stop: &Stop) -> io::Result<TcpStream> {
    let host = host.to_owned();
    aside(stop, move || {
        let found = (host.as_str(), port).to_socket_addrs();
        let addresses: Vec<SocketAddr> = found.map_err(|_| RemoteProblem::NoHost)?.collect();
        // One that does not answer, as where there is no IPv6 after all, leaves time for the next.
        let many = u32::try_from(addresses.len()).unwrap_or(ADDRESSES);
        let time = CONNECT / many.clamp(1, ADDRESSES);
        let mut error = io::Error::from(RemoteProblem::NoHost);
        for address in addresses {
            match connect(address, time) {
                Ok(socket) => return Ok(socket),
                Err(why) => error = why,
            }
        }
        Err(error)
    })
}

/// Connects to `address`.
#[cfg(feature = "ftp")]
pub(crate) fn dial_at(address: SocketAddr, stop: &Stop) -> io::Result<TcpStream> {
    aside(stop, move || connect(address, CONNECT))
}

fn connect(address: SocketAddr, time: Duration) -> io::Result<TcpStream> {
    let socket = TcpStream::connect_timeout(&address, time)?;
    // Commands are short, and the next one waits for the answer.
    socket.set_nodelay(true)?;
    Ok(socket)
}

/// Shuts `socket` once `stop` is pulled, for as long as the answer is held. What reads from it then wakes
/// up; what writes to it does not on every system. The socket stays open until then, whoever else drops it.
pub(crate) fn shut_by(stop: &Stop, socket: &TcpStream) -> io::Result<OnPull> {
    let socket = socket.try_clone()?;
    Ok(stop.on_pull(move || sockets::shut(&socket)))
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::net::{Ipv4Addr, TcpListener};
    use std::time::Instant;

    use super::*;
    use crate::stop::Why;

    #[test]
    fn what_nothing_can_end_is_left_behind() {
        let (stop, pulls) = (Stop::default(), Stop::default());
        let other = stop.clone();
        let (_held, holds) = mpsc::channel::<()>();
        let puller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            other.pull(Why::Cancelled);
        });
        let begun = Instant::now();
        let waited = aside(&stop, move || {
            // It is never told.
            let _ = holds.recv();
            Ok(())
        });
        assert!(waited.is_err());
        assert!(begun.elapsed() < Duration::from_secs(5));
        puller.join().unwrap();

        // Too late to begin with it.
        assert!(aside(&stop, || Ok(1)).is_err_and(|error| error.get_ref().is_none()));
        assert_eq!(aside(&pulls, || Ok(1)).unwrap(), 1);
    }

    #[test]
    fn a_socket_that_is_read_wakes_up() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let stop = Stop::default();
        let port = listener.local_addr().unwrap().port();
        let mut socket = dial("127.0.0.1", port, &stop).unwrap();
        let _shut = shut_by(&stop, &socket).unwrap();
        let other = stop.clone();
        let puller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            other.pull(Why::Slow);
        });
        let (begun, mut byte) = (Instant::now(), [0]);
        // An error or the end, as the system has it.
        assert!(!matches!(socket.read(&mut byte), Ok(1)));
        assert!(begun.elapsed() < Duration::from_secs(5));
        puller.join().unwrap();
    }

    #[test]
    fn a_name_that_is_none_has_no_host() {
        // The system is not even asked about it.
        let error = dial("a\0b", 21, &Stop::default()).unwrap_err();
        assert_eq!(RemoteProblem::of(&error), Some(RemoteProblem::NoHost));
    }
}
