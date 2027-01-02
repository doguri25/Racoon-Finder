//! Ends what another thread waits for at a socket.

use std::net::{Shutdown, TcpStream};

/// Shuts `socket`, and wakes up who reads from it on another thread: with an error, or as at the end.
/// Whoever reads from it later does not wait either. It does not wait itself.
///
/// On Windows a read that waits already goes on waiting after the socket was shut, until the other side has
/// closed too, or for two minutes where it does not. So what waits there is taken back as well.
pub fn shut(socket: &TcpStream) {
    // One that the other side has closed cannot be shut, and nobody waits at it.
    drop(socket.shutdown(Shutdown::Both));
    #[cfg(windows)]
    imp::take_back(socket);
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "CancelIoEx FFI")]

    use std::net::TcpStream;
    use std::os::windows::io::AsRawSocket;
    use std::ptr;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::IO::CancelIoEx;

    /// Ends every read and write that waits at `socket`, whatever thread began it, also through another
    /// handle of the same socket.
    pub(super) fn take_back(socket: &TcpStream) {
        let handle = HANDLE(ptr::with_exposed_provenance_mut(
            usize::try_from(socket.as_raw_socket()).unwrap_or_default(),
        ));
        // SAFETY: `socket` is open for as long as the call takes, which does not wait. Without an address
        // everything is ended that the socket waits for. That there is nothing is an error like any other.
        drop(unsafe { CancelIoEx(handle, None) });
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::net::{Ipv4Addr, TcpListener};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    /// Shuts a socket whose other side says nothing and stays, `after` a read on it has begun, and gives
    /// how long that took to end.
    fn read_until_shut(after: Duration) -> Duration {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let _silent = listener.accept().unwrap();
        let other = socket.try_clone().unwrap();
        let reader = thread::spawn(move || {
            let read = socket.read(&mut [0]);
            assert!(!matches!(read, Ok(1)));
            // Nor does the next one wait.
            assert!(!matches!(socket.read(&mut [0]), Ok(1)));
        });
        thread::sleep(after);
        let begun = Instant::now();
        shut(&other);
        reader.join().unwrap();
        begun.elapsed()
    }

    #[test]
    fn who_reads_wakes_up() {
        // Half a second, and what a busy machine needs beside that.
        let most = Duration::from_secs(5);
        assert!(read_until_shut(Duration::from_millis(100)) < most);
        // Also where the read and the end of it meet.
        for _ in 0..200 {
            assert!(read_until_shut(Duration::ZERO) < most);
        }
    }
}
