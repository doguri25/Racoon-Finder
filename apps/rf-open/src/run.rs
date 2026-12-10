//! The launcher's run ([`run`]): hand the request to the app that runs, or start the app with it,
//! within the wait. Anything else ends in the fallback. Every path ends in exactly one of the
//! three: the request delivered, the app started with it, or one fallback.
//!
//! The run reaches the world through [`World`], so that its tests run it against a fake one with
//! a clock of its own.

use std::ffi::OsString;
use std::time::{Duration, Instant};

use rf_ipc::{OpenRequest, OpenTarget, Reply, Request, SendError, Source};

/// The longest wait of each [`Request::Show`] to an app that starts: the polls go on until the
/// whole wait is over, so one that hangs costs no more than this.
pub(crate) const POLL_WAIT: Duration = Duration::from_millis(200);

/// The pause between two polls of an app that has no server yet.
pub(crate) const POLL_PAUSE: Duration = Duration::from_millis(20);

/// What the run needs of the world.
pub(crate) trait World {
    /// Sends `request` to the app's endpoint and waits at most `wait` for the reply.
    fn send(&mut self, request: &Request, wait: Duration) -> Result<Reply, SendError>;
    /// Starts the app with `args`; false when it could not be started.
    fn start_app(&mut self, args: &[OsString]) -> bool;
    /// Whether the app that [`World::start_app`] started has ended.
    fn app_ended(&mut self) -> bool;
    /// The time now.
    fn now(&self) -> Instant;
    /// Waits `time`.
    fn pause(&mut self, time: Duration);
}

/// How a run ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The app that runs took the request.
    Delivered,
    /// The app was started with the request on its command line, and answers.
    Started,
    /// Neither: the folder goes to the system's file manager.
    Fallback,
}

/// Runs `request` within `wait`, which counts from the start: the app that runs has all of it
/// to answer, and an app the run starts has what is left.
///
/// - The app answers `OK`: [`Outcome::Delivered`].
/// - It is ending, refuses, does not answer within the wait (it hangs), the connection breaks,
///   or the request cannot be sent: [`Outcome::Fallback`]. The app is not started again.
/// - No app serves: with time left, the run starts the app with the place on its command line,
///   then asks it to [`Request::Show`] until it answers; with none, it falls back at once. `OK` is [`Outcome::Started`] (an app that has ended
///   but answers handed the place on to the app that does). The run falls back when the app
///   cannot start, answers anything else, has ended with no server answering, or the wait is
///   over.
///
/// A fallback does not mean the app never got the request (a known limit). An app that hangs
/// past the wait has the request in its pipe or socket: once it resumes it reads it late, and
/// opens the place that the fallback opened too. So does an app whose reply is lost after it
/// read the request (the connection breaks, or its handler fails and it refuses).
pub(crate) fn run(request: &OpenRequest, wait: Duration, world: &mut impl World) -> Outcome {
    let deadline = world.now() + wait;
    match world.send(&Request::Open(request.clone()), wait) {
        Ok(Reply::Ok) => return Outcome::Delivered,
        Err(SendError::NoServer) => {}
        Ok(Reply::Ending | Reply::Refused(_)) | Err(_) => return Outcome::Fallback,
    }
    // An app started with no time left would come up after the fallback and open the place a
    // second time.
    if time_left(deadline, world.now()).is_none() || !world.start_app(&app_args(request)) {
        return Outcome::Fallback;
    }
    loop {
        let Some(left) = time_left(deadline, world.now()) else {
            return Outcome::Fallback;
        };
        // Read before the poll: an app that ended before a poll that finds no server will not
        // serve, while one that ends after it may have handed the place on in the meantime.
        let ended = world.app_ended();
        match world.send(&Request::Show, left.min(POLL_WAIT)) {
            Ok(Reply::Ok) => return Outcome::Started,
            Ok(Reply::Ending | Reply::Refused(_)) => return Outcome::Fallback,
            Err(_) if ended => return Outcome::Fallback,
            Err(_) => {}
        }
        if let Some(left) = time_left(deadline, world.now()) {
            world.pause(left.min(POLL_PAUSE));
        }
    }
}

/// The time from `now` to `deadline`, or `None` once it has come.
fn time_left(deadline: Instant, now: Instant) -> Option<Duration> {
    let left = deadline.saturating_duration_since(now);
    (!left.is_zero()).then_some(left)
}

/// The app's command line for `request` (`[--select <path>]… [--wine | --place
/// home|this-pc|trash|last | <path>]`). Win+E passes `--wine`, and the app opens what its setting
/// `win_e_opens` says, as it does for a Win+E request it serves.
pub(crate) fn app_args(request: &OpenRequest) -> Vec<OsString> {
    let mut args = Vec::new();
    for path in &request.select {
        args.push("--select".into());
        args.push(path.clone().into_os_string());
    }
    let place = match &request.target {
        _ if request.source == Source::WinE => {
            args.push("--wine".into());
            return args;
        }
        OpenTarget::Path(path) => {
            args.push(path.clone().into_os_string());
            return args;
        }
        OpenTarget::Home => "home",
        OpenTarget::ThisPc => "this-pc",
        OpenTarget::Trash => "trash",
        OpenTarget::Last => "last",
    };
    args.extend(["--place".into(), place.into()]);
    args
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::io;
    use std::path::PathBuf;

    use rf_ipc::EncodeError;

    use super::*;

    /// What the fake app answers to one send.
    #[derive(Clone, Copy, Debug)]
    enum Answer {
        Ok,
        Ending,
        Refused,
        NoServer,
        /// The app took the connection and did not answer: the send takes its whole wait.
        Hangs,
        Broken,
        NotUnicode,
    }

    /// A world with a clock of its own: a send that hangs takes its wait, the others none.
    struct Fake {
        start: Instant,
        elapsed: Duration,
        /// The answers to the sends, in turn; then `then` for every one after.
        answers: VecDeque<Answer>,
        then: Answer,
        /// Every send: the request, its wait and when it began.
        sent: Vec<(Request, Duration, Duration)>,
        /// Whether the app can be started, and the command lines it was started with.
        can_start: bool,
        started: Vec<Vec<OsString>>,
        /// The app ends as soon as it starts (it fails, or hands its place on to another).
        ends_at_once: bool,
        pauses: Vec<Duration>,
    }

    impl Fake {
        fn new(answers: &[Answer], then: Answer) -> Fake {
            Fake {
                start: Instant::now(),
                elapsed: Duration::ZERO,
                answers: answers.iter().copied().collect(),
                then,
                sent: Vec::new(),
                can_start: true,
                started: Vec::new(),
                ends_at_once: false,
                pauses: Vec::new(),
            }
        }

        fn shows(&self) -> usize {
            self.sent
                .iter()
                .filter(|(request, ..)| *request == Request::Show)
                .count()
        }
    }

    impl World for Fake {
        fn send(&mut self, request: &Request, wait: Duration) -> Result<Reply, SendError> {
            self.sent.push((request.clone(), wait, self.elapsed));
            let answer = self.answers.pop_front().unwrap_or(self.then);
            match answer {
                Answer::Ok => Ok(Reply::Ok),
                Answer::Ending => Ok(Reply::Ending),
                Answer::Refused => Ok(Reply::Refused("busy".to_owned())),
                Answer::NoServer => Err(SendError::NoServer),
                Answer::Hangs => {
                    self.elapsed += wait;
                    Err(SendError::TimedOut)
                }
                Answer::Broken => Err(SendError::Io(io::Error::from(io::ErrorKind::UnexpectedEof))),
                Answer::NotUnicode => Err(SendError::Encode(EncodeError::NotUnicode(
                    PathBuf::from("odd"),
                ))),
            }
        }

        fn start_app(&mut self, args: &[OsString]) -> bool {
            self.started.push(args.to_vec());
            self.can_start
        }

        fn app_ended(&mut self) -> bool {
            !self.started.is_empty() && self.ends_at_once
        }

        fn now(&self) -> Instant {
            self.start + self.elapsed
        }

        fn pause(&mut self, time: Duration) {
            self.pauses.push(time);
            self.elapsed += time;
        }
    }

    const WAIT: Duration = Duration::from_millis(3000);

    fn request(target: OpenTarget, select: &[&str], source: Source) -> OpenRequest {
        OpenRequest {
            target,
            select: select.iter().map(PathBuf::from).collect(),
            source,
        }
    }

    fn a_folder() -> OpenRequest {
        request(
            OpenTarget::Path(PathBuf::from("/d/새 폴더")),
            &[],
            Source::Launcher,
        )
    }

    fn run_with(fake: &mut Fake) -> Outcome {
        run(&a_folder(), WAIT, fake)
    }

    #[test]
    fn the_run_ends_in_one_delivery_or_one_fallback() {
        an_app_that_runs_takes_the_request();
        an_app_that_ends_hangs_or_refuses_is_not_started_again();
        with_no_app_the_app_starts_with_the_place();
        an_app_that_does_not_come_up_in_time_falls_back();
        an_app_that_cannot_start_or_ends_falls_back_at_once();
        the_app_gets_the_place_on_its_command_line();
    }

    fn an_app_that_runs_takes_the_request() {
        let mut fake = Fake::new(&[Answer::Ok], Answer::Ok);
        assert_eq!(run_with(&mut fake), Outcome::Delivered);
        assert_eq!(fake.sent.len(), 1);
        let (sent, wait, _) = &fake.sent[0];
        assert_eq!(*sent, Request::Open(a_folder()));
        // The app that runs has the whole wait to answer.
        assert_eq!(*wait, WAIT);
        assert_eq!(fake.started, Vec::<Vec<OsString>>::new());
    }

    fn an_app_that_ends_hangs_or_refuses_is_not_started_again() {
        for answer in [
            Answer::Ending,
            Answer::Refused,
            Answer::Hangs,
            Answer::Broken,
            Answer::NotUnicode,
        ] {
            let mut fake = Fake::new(&[answer], Answer::Ok);
            assert_eq!(run_with(&mut fake), Outcome::Fallback, "{answer:?}");
            assert_eq!(fake.sent.len(), 1, "{answer:?}");
            assert!(fake.started.is_empty(), "{answer:?}");
        }
        // A hung app is given up on after the wait, not before.
        let mut fake = Fake::new(&[Answer::Hangs], Answer::Ok);
        run_with(&mut fake);
        assert_eq!(fake.elapsed, WAIT);
    }

    fn with_no_app_the_app_starts_with_the_place() {
        // No server, then the app starts: it has no server for a while, then answers `Show`.
        let mut fake = Fake::new(
            &[Answer::NoServer, Answer::NoServer, Answer::NoServer],
            Answer::Ok,
        );
        assert_eq!(run_with(&mut fake), Outcome::Started);
        assert_eq!(fake.started, vec![vec![OsString::from("/d/새 폴더")]]);
        assert_eq!(fake.shows(), 3);
        // The place went on the command line: what follows only asks whether the app is up.
        assert!(
            fake.sent[1..]
                .iter()
                .all(|(sent, ..)| *sent == Request::Show)
        );
        // A `Show` that hangs costs one poll, not the wait: the app may yet come up.
        let mut fake = Fake::new(&[Answer::NoServer, Answer::Hangs], Answer::Ok);
        assert_eq!(run_with(&mut fake), Outcome::Started);
        assert_eq!(fake.sent[1].1, POLL_WAIT);
        // An app that has ended, but whose `Show` is answered, handed its place to the app that
        // answers (a second start).
        let mut fake = Fake::new(&[Answer::NoServer], Answer::Ok);
        fake.ends_at_once = true;
        assert_eq!(run_with(&mut fake), Outcome::Started);
    }

    fn an_app_that_does_not_come_up_in_time_falls_back() {
        for then in [Answer::NoServer, Answer::Hangs, Answer::Broken] {
            let mut fake = Fake::new(&[Answer::NoServer], then);
            assert_eq!(run_with(&mut fake), Outcome::Fallback, "{then:?}");
            assert_eq!(fake.started.len(), 1, "{then:?}");
            // It waited the whole wait, and not a moment past it: no send and no pause reaches
            // beyond it.
            assert_eq!(fake.elapsed, WAIT, "{then:?}");
            for (_, wait, began) in &fake.sent {
                assert!(*began + *wait <= WAIT, "{then:?}: {began:?} + {wait:?}");
            }
            assert!(fake.pauses.iter().all(|pause| *pause <= POLL_PAUSE));
        }
        // The app answers, but it is ending, or refuses.
        for then in [Answer::Ending, Answer::Refused] {
            let mut fake = Fake::new(&[Answer::NoServer], then);
            assert_eq!(run_with(&mut fake), Outcome::Fallback, "{then:?}");
            assert_eq!(fake.shows(), 1, "{then:?}");
        }
        // With no time left once no server answers (a wait of nothing), the app is not started:
        // it would come up after the fallback and open the place a second time.
        let mut fake = Fake::new(&[Answer::NoServer], Answer::Ok);
        assert_eq!(
            run(&a_folder(), Duration::ZERO, &mut fake),
            Outcome::Fallback
        );
        assert_eq!(fake.started, Vec::<Vec<OsString>>::new());
        assert_eq!(fake.shows(), 0);
    }

    fn an_app_that_cannot_start_or_ends_falls_back_at_once() {
        let mut fake = Fake::new(&[Answer::NoServer], Answer::NoServer);
        fake.can_start = false;
        assert_eq!(run_with(&mut fake), Outcome::Fallback);
        assert_eq!(fake.sent.len(), 1);
        assert_eq!(fake.elapsed, Duration::ZERO);
        // An app that ended with no server answering has not opened the place, and will not.
        let mut fake = Fake::new(&[Answer::NoServer], Answer::NoServer);
        fake.ends_at_once = true;
        assert_eq!(run_with(&mut fake), Outcome::Fallback);
        assert_eq!(fake.shows(), 1);
        assert!(fake.elapsed < WAIT);
    }

    fn the_app_gets_the_place_on_its_command_line() {
        let args = |request: OpenRequest| -> Vec<String> {
            app_args(&request)
                .into_iter()
                .map(|arg| arg.into_string().unwrap())
                .collect()
        };
        assert_eq!(
            args(request(
                OpenTarget::Path(PathBuf::from(r"C:\")),
                &[],
                Source::Launcher
            )),
            [r"C:\"]
        );
        assert_eq!(
            args(request(
                OpenTarget::Path(PathBuf::from("/d/새 폴더")),
                &["/d/새 폴더/보고서 한글.txt"],
                Source::Launcher
            )),
            ["--select", "/d/새 폴더/보고서 한글.txt", "/d/새 폴더"]
        );
        assert_eq!(
            args(request(OpenTarget::ThisPc, &[], Source::Launcher)),
            ["--place", "this-pc"]
        );
        assert_eq!(
            args(request(OpenTarget::Trash, &[], Source::Launcher)),
            ["--place", "trash"]
        );
        assert_eq!(
            args(request(OpenTarget::Home, &[], Source::Launcher)),
            ["--place", "home"]
        );
        assert_eq!(
            args(request(OpenTarget::Last, &[], Source::Launcher)),
            ["--place", "last"]
        );
        // Win+E tells the app it is Win+E: it opens what its setting `win_e_opens` says.
        assert_eq!(
            args(request(OpenTarget::Home, &[], Source::WinE)),
            ["--wine"]
        );
    }
}
