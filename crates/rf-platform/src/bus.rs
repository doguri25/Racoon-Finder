//! Asking the services of a Linux desktop over D-Bus, with an end to the waiting (`desktop`, `eject`).

use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use zbus::connection::{Builder, Connection};
use zbus::zvariant::{DynamicDeserialize, DynamicType};

/// An object of a service on a bus, and the interface it is asked by.
pub(crate) struct Service<'a> {
    pub(crate) name: &'a str,
    pub(crate) path: &'a str,
    pub(crate) interface: &'a str,
}

/// How long a call may take that the service answers at once: as long as programs commonly give one of
/// D-Bus, and the bus a service to start.
pub(crate) const GIVE_UP: Duration = Duration::from_secs(25);

/// A connection to `bus`, whose calls end after `give_up`; without one they last as long as the service
/// takes.
///
/// While it is made it has no time limit: whoever cannot wait without one asks on a thread of its own
/// ([`within`], [`followed`]).
pub(crate) async fn connect(
    bus: zbus::Result<Builder<'static>>,
    give_up: Option<Duration>,
) -> zbus::Result<Connection> {
    let bus = match give_up {
        Some(give_up) => bus?.method_timeout(give_up),
        None => bus?,
    };
    bus.build().await
}

/// What `service` answers to `method` of its `interface`, which may be another one than that it is
/// commonly asked by.
pub(crate) async fn call<T>(
    bus: &Connection,
    service: &Service<'_>,
    interface: &str,
    method: &str,
    body: &(impl Serialize + DynamicType),
) -> zbus::Result<T>
where
    T: for<'d> DynamicDeserialize<'d>,
{
    let answer = bus
        .call_method(
            Some(service.name),
            service.path,
            Some(interface),
            method,
            body,
        )
        .await?;
    answer.body().deserialize()
}

/// What `ask` says within `limit`, on a thread of its own, which stays behind for as long as the answer
/// takes. `None` when the time is over.
pub(crate) fn within<T: Send + 'static>(
    limit: Duration,
    ask: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    asked(ask)?.recv_timeout(limit).ok()
}

/// What `ask` says, as [`within`], where the time only begins to count once nothing goes on any more:
/// `moved` tells whether something has since it was called last.
#[cfg(target_os = "linux")]
pub(crate) fn followed<T: Send + 'static>(
    limit: Duration,
    ask: impl FnOnce() -> T + Send + 'static,
    mut moved: impl FnMut() -> bool,
) -> Option<T> {
    /// How often it is looked at.
    const PAUSE: Duration = Duration::from_millis(500);

    let said = asked(ask)?;
    let mut since = Instant::now();
    while since.elapsed() < limit {
        match said.recv_timeout(PAUSE.min(limit / 4)) {
            Ok(answer) => return Some(answer),
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) if moved() => since = Instant::now(),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    None
}

/// Has a thread of its own say what `ask` does.
fn asked<T: Send + 'static>(ask: impl FnOnce() -> T + Send + 'static) -> Option<mpsc::Receiver<T>> {
    let (answer, said) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("rf-platform-bus".to_owned())
        .spawn(move || {
            // Nobody listens any more once the time is over.
            let _ = answer.send(ask());
        })
        .ok()?;
    Some(said)
}

/// A bus of a test's own, and what plays the services on it.
#[cfg(test)]
pub(crate) mod private {
    use std::fs;
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    use tempfile::TempDir;
    use zbus::connection::{Builder, Connection};
    use zbus::object_server::Interface;

    use super::{Service, within};

    /// Longer than anything here takes that is not to hang.
    pub(crate) const LONG: Duration = Duration::from_secs(20);

    /// Waits until `is_so`, on a machine that may be busy.
    pub(crate) fn wait_until(what: &str, mut is_so: impl FnMut() -> bool) {
        let start = Instant::now();
        while !is_so() {
            assert!(start.elapsed() < LONG, "{what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// It starts nothing but what the test wrote for it.
    pub(crate) struct PrivateBus {
        daemon: Child,
        dir: TempDir,
    }

    impl PrivateBus {
        /// A bus that would start the service `starts` for whoever calls it: that leaves the file
        /// `started` in its folder.
        pub(crate) fn start(starts: Option<&str>) -> PrivateBus {
            let dir = tempfile::tempdir().expect("a folder");
            let at = dir.path().display();
            if let Some(name) = starts {
                fs::write(
                    dir.path().join("started.service"),
                    format!("[D-BUS Service]\nName={name}\nExec=/usr/bin/touch {at}/started\n"),
                )
                .expect("written");
            }
            fs::write(
                dir.path().join("bus.conf"),
                format!(
                    "<busconfig><type>session</type><listen>unix:path={at}/bus</listen>\
                     <servicedir>{at}</servicedir><policy context=\"default\">\
                     <allow send_destination=\"*\"/><allow receive_sender=\"*\"/>\
                     <allow own=\"*\"/></policy></busconfig>"
                ),
            )
            .expect("written");
            let daemon = Command::new("dbus-daemon")
                .arg("--nofork")
                .arg(format!("--config-file={at}/bus.conf"))
                .stdin(Stdio::null())
                .spawn()
                .expect("dbus-daemon");
            let bus = PrivateBus { daemon, dir };
            wait_until("the bus listens", || {
                UnixStream::connect(bus.path("bus")).is_ok()
            });
            bus
        }

        pub(crate) fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        pub(crate) fn address(&self) -> String {
            format!("unix:path={}", self.path("bus").display())
        }

        /// Puts what `put` adds on the bus as the service `name`, until [`leave`].
        pub(crate) fn host(
            &self,
            name: &'static str,
            put: impl FnOnce(Builder<'static>) -> zbus::Result<Builder<'static>> + Send + 'static,
        ) -> Connection {
            let address = self.address();
            let hosted = within(LONG, move || {
                let bus = Builder::address(address.as_str())
                    .and_then(|bus| put(bus.method_timeout(LONG).name(name)?));
                zbus::block_on(bus.expect("a service").build())
            });
            hosted.expect("in time").expect("on the bus")
        }

        /// Puts `object` on the bus as `service`, until [`leave`].
        pub(crate) fn serve(
            &self,
            service: &'static Service<'static>,
            object: impl Interface,
        ) -> Connection {
            self.host(service.name, |bus| bus.serve_at(service.path, object))
        }
    }

    /// Takes `service` off its bus, so that the next one can have its name.
    pub(crate) fn leave(served: &Connection, service: &Service<'static>) {
        let left = zbus::block_on(served.release_name(service.name));
        assert!(left.expect("an answer"), "{}", service.name);
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::private::LONG;
    use super::*;

    #[test]
    fn a_question_that_hangs_holds_nobody() {
        assert_eq!(within(LONG, || 7), Some(7));
        let (free, held) = mpsc::channel::<()>();
        let start = Instant::now();
        let hangs = move || held.recv().is_ok();
        assert_eq!(within(Duration::from_millis(50), hangs), None);
        assert!(start.elapsed() < LONG, "{:?}", start.elapsed());
        drop(free);
        // The time counts from when something went on last.
        let (free, held) = mpsc::channel::<()>();
        let (start, mut moves) = (Instant::now(), 0);
        let moved = || {
            moves += 1;
            moves < 20
        };
        let limit = Duration::from_millis(100);
        let hangs = move || held.recv().is_ok();
        assert_eq!(followed(limit, hangs, moved), None);
        assert!(moves > 20, "{moves}");
        assert!(start.elapsed() < LONG, "{:?}", start.elapsed());
        drop(free);
        assert_eq!(followed(LONG, || 7, || false), Some(7));
        // One that panics gives no answer, and nobody waits for it.
        assert_eq!(within(LONG * 60, || -> u8 { panic!("of the test") }), None);
        assert!(start.elapsed() < LONG, "{:?}", start.elapsed());
    }
}
