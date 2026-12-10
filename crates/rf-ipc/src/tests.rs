//! The transport over real pipes and sockets, each with a name of its test's own: never the
//! app's.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rf_core::{BaseDirs, Os};

use super::*;

/// A wait for a reply that comes.
const WAIT: Duration = Duration::from_secs(10);

/// An endpoint that no other test, and no app, uses.
pub(crate) fn unique(tag: &str) -> Endpoint {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    Endpoint::named(&format!("t{}-{n}-{tag}", std::process::id()))
}

fn open(path: &str) -> Request {
    Request::Open(OpenRequest {
        target: OpenTarget::Path(PathBuf::from(path)),
        select: vec![PathBuf::from(format!("{path}/a b.txt"))],
        source: Source::Launcher,
    })
}

/// A client that speaks raw bytes.
#[cfg(unix)]
pub(crate) fn raw(endpoint: &Endpoint) -> std::os::unix::net::UnixStream {
    std::os::unix::net::UnixStream::connect(&endpoint.0).unwrap()
}

/// A client that speaks raw bytes, once the server listens again.
#[cfg(windows)]
pub(crate) fn raw(endpoint: &Endpoint) -> std::fs::File {
    const ERROR_PIPE_BUSY: i32 = 231;
    for _ in 0..1000 {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&endpoint.0)
        {
            Ok(pipe) => return pipe,
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("{error}"),
        }
    }
    panic!("the pipe stayed busy");
}

/// What a raw client reads up to the first `\n`, or until the server closes.
fn reply_line(client: &mut impl Read) -> String {
    let mut line = Vec::new();
    let mut byte = [0_u8; 1];
    while !line.ends_with(b"\n") {
        match client.read(&mut byte) {
            Ok(1) => line.push(byte[0]),
            _ => break,
        }
    }
    String::from_utf8(line).unwrap()
}

#[test]
fn a_request_reaches_the_server_and_its_reply_comes_back() {
    let endpoint = unique("reach");
    let (seen, requests) = mpsc::channel();
    let (give, replies) = mpsc::channel::<Reply>();
    let server = serve(&endpoint, move |request| {
        seen.send(request).unwrap();
        // The handler waits for the test to give its reply.
        replies
            .recv_timeout(Duration::from_secs(30))
            .unwrap_or(Reply::Ok)
    })
    .unwrap();
    // Bound after `server`, so dropped before it when an assert fails: the handler's wait then
    // ends at once, and so does the server's drop, which waits for the handler.
    let give = give;

    // The handler gets the request as it was sent, and its reply comes back as it gave it.
    for (request, reply) in [
        (open("/srv/새 폴더"), Reply::Ok),
        (Request::Show, Reply::Ending),
        (
            Request::Open(OpenRequest {
                target: OpenTarget::ThisPc,
                select: Vec::new(),
                source: Source::WinE,
            }),
            Reply::Refused("busy".to_owned()),
        ),
    ] {
        give.send(reply.clone()).unwrap();
        assert_eq!(send(&endpoint, &request, WAIT).unwrap(), reply);
        assert_eq!(requests.recv_timeout(WAIT).unwrap(), request);
    }

    // Ten requests in a row are handled, in their order.
    let ten: Vec<Request> = (0..10).map(|i| open(&format!("/srv/{i}"))).collect();
    for request in &ten {
        give.send(Reply::Ok).unwrap();
        assert_eq!(send(&endpoint, request, WAIT).unwrap(), Reply::Ok);
    }
    let handled: Vec<Request> = (0..10)
        .map(|_| requests.recv_timeout(WAIT).unwrap())
        .collect();
    assert_eq!(handled, ten);

    // A handler that does not answer: the sender gives up once its wait is over, without
    // waiting for the handler.
    let wait = Duration::from_millis(300);
    let sent = Instant::now();
    let result = send(&endpoint, &Request::Show, wait);
    let took = sent.elapsed();
    assert!(matches!(result, Err(SendError::TimedOut)), "{result:?}");
    assert!(took >= wait, "{took:?}");
    assert!(took < Duration::from_secs(20), "{took:?}");
    assert_eq!(requests.recv_timeout(WAIT).unwrap(), Request::Show);
    // Once the handler has answered, to nobody, the server takes requests again.
    give.send(Reply::Ok).unwrap();
    give.send(Reply::Ending).unwrap();
    assert_eq!(
        send(&endpoint, &Request::Show, WAIT).unwrap(),
        Reply::Ending
    );
    assert_eq!(requests.recv_timeout(WAIT).unwrap(), Request::Show);

    // Nothing serves another endpoint: the sender knows at once, not at the end of its wait.
    let sent = Instant::now();
    let result = send(&unique("none"), &Request::Show, WAIT);
    assert!(matches!(result, Err(SendError::NoServer)), "{result:?}");
    assert!(sent.elapsed() < WAIT / 2, "{:?}", sent.elapsed());

    // A dropped server serves no more.
    drop(server);
    let result = send(&endpoint, &Request::Show, WAIT);
    assert!(matches!(result, Err(SendError::NoServer)), "{result:?}");
}

#[test]
fn a_silent_client_or_a_bad_line_does_not_hold_the_server() {
    let endpoint = unique("hold");
    let handled = Arc::new(AtomicUsize::new(0));
    let handler = {
        let handled = Arc::clone(&handled);
        Box::new(move |_| {
            handled.fetch_add(1, Ordering::SeqCst);
            Reply::Ok
        })
    };
    let _server = serve_with(&endpoint, handler, Duration::from_millis(500)).unwrap();

    // A client that connects and says nothing is dropped after the server's timeout, and the
    // client after it is served.
    let mut silent = raw(&endpoint);
    assert_eq!(send(&endpoint, &Request::Show, WAIT).unwrap(), Reply::Ok);
    assert_eq!(reply_line(&mut silent), "");
    drop(silent);

    // A line longer than 64 KiB is refused without the handler, and so is a line that is not
    // a request; the next client is served.
    let mut long = raw(&endpoint);
    long.write_all(&vec![b'a'; MAX_LINE]).unwrap();
    let reply = reply_line(&mut long);
    assert_eq!(
        Reply::parse(&reply),
        Ok(Reply::Refused(DecodeError::TooLong.to_string()))
    );
    drop(long);
    for bad in [&b"{\"v\":1,\"cmd\":\"fly\"}\n"[..], b"\xff\n", b"\n"] {
        let mut client = raw(&endpoint);
        client.write_all(bad).unwrap();
        let reply = reply_line(&mut client);
        assert!(
            matches!(Reply::parse(&reply), Ok(Reply::Refused(_))),
            "{reply:?}"
        );
    }
    assert_eq!(send(&endpoint, &open("/srv"), WAIT).unwrap(), Reply::Ok);
    assert_eq!(handled.load(Ordering::SeqCst), 2);
}

#[test]
fn a_client_that_says_more_after_its_line_still_gets_its_reply() {
    let endpoint = unique("more");
    let _server = serve_with(&endpoint, Box::new(|_| Reply::Ok), Duration::from_secs(5)).unwrap();
    let mut client = raw(&endpoint);
    client.write_all(b"{\"v\":1,\"cmd\":\"show\"}\n").unwrap();
    // The pause lets the server read the line, write the reply and begin to wait for the client
    // to close. The bytes that follow come in that wait, and must not end it before the client
    // has read its reply: on Windows, disconnecting throws away what the client has not read.
    std::thread::sleep(Duration::from_millis(200));
    // On Unix the server closes once it has written, and this write may fail.
    let _ = client.write_all(b"more");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(reply_line(&mut client), "OK\n");
}

#[test]
fn a_client_that_keeps_sending_nothing_is_dropped_at_its_deadline() {
    let endpoint = unique("nothing");
    let _server = serve_with(
        &endpoint,
        Box::new(|_| Reply::Ok),
        Duration::from_millis(300),
    )
    .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let mut client = raw(&endpoint);
    // Zero-byte writes, as fast as they go, until the server drops the client or the test is
    // over. On Windows each one ends a read of the server's at once, with nothing.
    let writer = std::thread::spawn({
        let stop = Arc::clone(&stop);
        move || while !stop.load(Ordering::SeqCst) && client.write(&[]).is_ok() {}
    });
    // The next client is served once the first one's time is up, though the writes go on until
    // this send returns.
    let result = send(&endpoint, &Request::Show, WAIT);
    stop.store(true, Ordering::SeqCst);
    writer.join().unwrap();
    assert!(matches!(result, Ok(Reply::Ok)), "{result:?}");
}

/// The client's side of the same: a server that writes nothing over and over, and never a
/// reply, does not keep the client past its wait. The writes stop by themselves after [`WAIT`],
/// so that a client held by them ends the test, late, rather than hang it.
#[cfg(unix)]
#[test]
fn a_server_that_keeps_sending_nothing_does_not_hold_the_client() {
    let endpoint = unique("mute");
    let listener = std::os::unix::net::UnixListener::bind(&endpoint.0).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let server = std::thread::spawn({
        let stop = Arc::clone(&stop);
        move || {
            let (mut stream, _) = listener.accept().unwrap();
            let until = Instant::now() + WAIT;
            while !stop.load(Ordering::SeqCst)
                && Instant::now() < until
                && stream.write(&[]).is_ok()
            {}
        }
    });
    let started = Instant::now();
    let result = send(&endpoint, &Request::Show, Duration::from_millis(300));
    let took = started.elapsed();
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    std::fs::remove_file(&endpoint.0).unwrap();
    assert!(matches!(result, Err(SendError::TimedOut)), "{result:?}");
    assert!(took < WAIT, "the client was held for {took:?}");
}

/// And a server that takes the line a byte at a time does not keep the client past its wait
/// either, however long the line: the socket's buffer is small on macOS (8 KiB), so most of the
/// line waits for room there. The reads stop by themselves after [`WAIT`].
#[cfg(unix)]
#[test]
fn a_server_that_reads_a_byte_at_a_time_does_not_hold_the_client() {
    let endpoint = unique("slow");
    let listener = std::os::unix::net::UnixListener::bind(&endpoint.0).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let server = std::thread::spawn({
        let stop = Arc::clone(&stop);
        move || {
            let (mut stream, _) = listener.accept().unwrap();
            let until = Instant::now() + WAIT;
            let mut byte = [0_u8; 1];
            while !stop.load(Ordering::SeqCst)
                && Instant::now() < until
                && stream.read(&mut byte).is_ok_and(|read| read == 1)
            {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    });
    // A line of about 60 KiB, under the longest one.
    let long = Request::Open(OpenRequest {
        target: OpenTarget::Path(PathBuf::from(format!("/{}", "a".repeat(60 * 1024)))),
        select: Vec::new(),
        source: Source::Launcher,
    });
    let started = Instant::now();
    let result = send(&endpoint, &long, Duration::from_millis(300));
    let took = started.elapsed();
    stop.store(true, Ordering::SeqCst);
    // Wakes the server should the client not have connected, so that the test fails, not hangs.
    drop(std::os::unix::net::UnixStream::connect(&endpoint.0));
    server.join().unwrap();
    std::fs::remove_file(&endpoint.0).unwrap();
    assert!(matches!(result, Err(SendError::TimedOut)), "{result:?}");
    assert!(took < WAIT, "the client was held for {took:?}");
}

/// A wait longer than one `poll` may be (`i32::MAX` milliseconds, some 25 days, on macOS, which
/// refuses more with `EINVAL`) still gets the reply, which comes at once.
#[test]
fn a_wait_of_a_month_still_gets_its_reply() {
    let endpoint = unique("month");
    let _server = serve(&endpoint, |_| Reply::Ok).unwrap();
    let month = Duration::from_hours(24 * 30);
    assert_eq!(send(&endpoint, &Request::Show, month).unwrap(), Reply::Ok);
    assert_eq!(send(&endpoint, &open("/srv"), month).unwrap(), Reply::Ok);
}

#[test]
fn a_handler_that_panics_answers_no_and_the_server_goes_on() {
    let endpoint = unique("panic");
    let server = serve(&endpoint, |request| match request {
        // On purpose, and without the panic hook, which would only print.
        Request::Show => panic::resume_unwind(Box::new("the handler failed")),
        Request::Open(_) => Reply::Ok,
    })
    .unwrap();
    assert!(server.is_running());
    assert_eq!(
        send(&endpoint, &Request::Show, WAIT).unwrap(),
        Reply::Refused("internal".to_owned())
    );
    assert_eq!(send(&endpoint, &open("/srv"), WAIT).unwrap(), Reply::Ok);
    assert!(server.is_running());
}

#[test]
fn dropping_the_server_stops_it_at_once() {
    let endpoint = unique("drop");
    let server = serve_with(&endpoint, Box::new(|_| Reply::Ok), Duration::from_secs(60)).unwrap();
    // A client the server would wait a minute for. The pause lets the server take it, so that
    // the drop finds the server waiting on it; a server slower than that is found waiting for
    // a client, which must end at once as well.
    let mut silent = raw(&endpoint);
    std::thread::sleep(Duration::from_millis(200));
    let dropping = Instant::now();
    drop(server);
    let took = dropping.elapsed();
    assert!(took < Duration::from_secs(20), "{took:?}");
    assert_eq!(reply_line(&mut silent), "");
    drop(silent);
    let result = send(&endpoint, &Request::Show, WAIT);
    assert!(matches!(result, Err(SendError::NoServer)), "{result:?}");
}

#[test]
fn a_second_server_for_an_endpoint_is_refused() {
    let endpoint = unique("twice");
    let first = serve(&endpoint, |_| Reply::Ok).unwrap();
    assert!(serve(&endpoint, |_| Reply::Ending).is_err());
    assert_eq!(send(&endpoint, &Request::Show, WAIT).unwrap(), Reply::Ok);
    drop(first);
    let result = send(&endpoint, &Request::Show, WAIT);
    assert!(matches!(result, Err(SendError::NoServer)), "{result:?}");
}

#[test]
fn a_line_is_gathered_from_its_chunks_up_to_64_kib() {
    let mut reader = LineReader::default();
    assert_eq!(reader.push(b"ab"), Line::More);
    assert_eq!(reader.push(b"c\nrest"), Line::Whole(b"abc".to_vec()));

    let longest = vec![b'a'; MAX_LINE - 1];
    let mut reader = LineReader::default();
    assert_eq!(reader.push(&longest), Line::More);
    assert_eq!(reader.push(b"\n"), Line::Whole(longest.clone()));
    let mut reader = LineReader::default();
    assert_eq!(reader.push(&longest), Line::More);
    assert_eq!(reader.push(b"a"), Line::TooLong);
    let mut reader = LineReader::default();
    assert_eq!(reader.push(&[&longest[..], b"a\n"].concat()), Line::TooLong);
}

#[test]
fn the_app_pipe_name_holds_the_session_id() {
    assert_eq!(
        app_pipe_name(1),
        format!(r"\\.\pipe\{DATA_DIR_NAME}-open-1")
    );
    assert_eq!(
        app_pipe_name(42),
        format!(r"\\.\pipe\{DATA_DIR_NAME}-open-42")
    );
    assert_eq!(
        named_pipe_name("t1"),
        format!(r"\\.\pipe\{DATA_DIR_NAME}-t1")
    );

    #[cfg(unix)]
    assert_eq!(
        Endpoint::named("t1").0,
        std::env::temp_dir().join(format!("{DATA_DIR_NAME}-t1.sock"))
    );

    // The app's endpoint is the pipe of this session. Only its name is looked at: nothing
    // serves it or connects to it.
    #[cfg(windows)]
    {
        let base = BaseDirs {
            app_data: Some(PathBuf::from(r"C:\nowhere\roaming")),
            local_app_data: Some(PathBuf::from(r"C:\nowhere\local")),
            temp: PathBuf::from(r"C:\nowhere\temp"),
            ..BaseDirs::default()
        };
        let paths =
            AppPaths::resolve(Os::Windows, Path::new(r"C:\nowhere\app.exe"), &base).unwrap();
        let session = imp::session_id().unwrap();
        assert_eq!(
            Endpoint::for_app(&paths).unwrap().to_string(),
            app_pipe_name(session)
        );
        assert_eq!(Endpoint::named("t1").to_string(), named_pipe_name("t1"));
    }
}

#[cfg(unix)]
#[test]
fn the_socket_is_the_users_alone_and_goes_with_its_server() {
    use std::os::unix::fs::PermissionsExt;

    let endpoint = unique("file");
    // A socket left by an app that ended without removing it.
    drop(std::os::unix::net::UnixListener::bind(&endpoint.0).unwrap());
    assert!(endpoint.0.exists());
    let server = serve(&endpoint, |_| Reply::Ok).unwrap();
    let mode = std::fs::metadata(&endpoint.0).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    assert_eq!(send(&endpoint, &Request::Show, WAIT).unwrap(), Reply::Ok);
    drop(server);
    assert!(!endpoint.0.exists());
}

#[cfg(unix)]
#[test]
fn the_socket_is_made_where_no_other_user_can_reach_it() {
    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt;
    use std::rc::Rc;

    let endpoint = unique("made");
    // What another user could reach at the moment the socket is bound: where it is, whether its
    // folder lets anyone else in, and whether anything is at the socket's path yet.
    let seen = Rc::new(RefCell::new(None));
    imp::ON_BIND.set(Some(Box::new({
        let seen = Rc::clone(&seen);
        let path = endpoint.0.clone();
        move |bound: &Path| {
            let folder = std::fs::metadata(bound.parent().unwrap()).unwrap();
            *seen.borrow_mut() = Some((
                bound.to_path_buf(),
                folder.permissions().mode(),
                path.exists(),
            ));
        }
    })));
    let server = serve(&endpoint, |_| Reply::Ok);
    imp::ON_BIND.set(None);
    let server = server.unwrap();
    let (bound, folder_mode, there) = seen.take().unwrap();
    assert_ne!(bound, endpoint.0);
    assert_eq!(folder_mode & 0o077, 0, "{folder_mode:o}");
    assert!(!there);
    // The path it is bound at is no longer than the app's socket path in the same folder would
    // be, so it fits in `sun_path` whenever that does.
    let folder = bound.parent().unwrap();
    let inner = folder.file_name().unwrap().len() + 1 + bound.file_name().unwrap().len();
    assert!(inner <= SOCKET_FILE.len(), "{bound:?}");

    // Then it is in its place, the user's alone, and answers there; its folder is gone.
    let mode = std::fs::metadata(&endpoint.0).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    assert!(!folder.exists());
    assert_eq!(send(&endpoint, &Request::Show, WAIT).unwrap(), Reply::Ok);
    drop(server);
    assert!(!endpoint.0.exists());

    // A file that is not a socket, where the socket goes, is left as it is, and nothing serves.
    std::fs::write(&endpoint.0, b"keep").unwrap();
    assert!(serve(&endpoint, |_| Reply::Ok).is_err());
    assert_eq!(std::fs::read(&endpoint.0).unwrap(), b"keep");
    std::fs::remove_file(&endpoint.0).unwrap();
}

#[cfg(unix)]
#[test]
fn the_app_socket_is_in_the_data_folder_unless_its_path_is_too_long() {
    let paths = |home: &str| {
        let base = BaseDirs {
            home: Some(PathBuf::from(home)),
            temp: PathBuf::from("/tmp"),
            ..BaseDirs::default()
        };
        AppPaths::resolve(Os::Other, Path::new("/nowhere/app"), &base).unwrap()
    };
    let short = paths("/home/u");
    assert_eq!(
        Endpoint::for_app(&short),
        Some(Endpoint(short.data_dir().join(SOCKET_FILE)))
    );

    // The longest socket path that fits in `sun_path` with its NUL, and one byte more.
    let home = |len: usize| format!("/{}", "h".repeat(len - 1));
    let socket = |paths: &AppPaths| paths.data_dir().join(SOCKET_FILE);
    let around = socket(&paths("/h")).as_os_str().len() - 2;
    let longest = paths(&home(imp::SUN_PATH - 1 - around));
    assert_eq!(socket(&longest).as_os_str().len(), imp::SUN_PATH - 1);
    assert_eq!(
        Endpoint::for_app(&longest),
        Some(Endpoint(socket(&longest)))
    );
    let over = paths(&home(imp::SUN_PATH - around));
    assert_eq!(socket(&over).as_os_str().len(), imp::SUN_PATH);
    assert_eq!(Endpoint::for_app(&over), None);
}
