//! What a Linux desktop says of motion, its accent color and power, over D-Bus (see the module
//! above): the settings portal on the session's bus, which hands on the settings of GNOME, KDE and
//! the others, and the daemon of the power profiles on the system's.
//!
//! A bus or a service that hangs must not hold the caller. A connection of zbus has no time limit
//! while it is made, so each question is asked on a thread of its own, and the caller goes on once
//! [`LIMIT`] has passed ([`Question::ask`]). The thread stays behind for as long as the answer
//! takes. Until it has ended the question is not asked again, so that such threads do not pile up
//! each time a window comes to the front: whoever asks meanwhile waits for the same answer.
//!
//! No answer is not a "no". Each question keeps its last answer, also one that came too late for
//! who asked, and that is what a caller gets while there is no newer one: a portal that is busy for
//! a moment must not set the window in motion for a user who asked for less of it.

use std::panic::{self, AssertUnwindSafe};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use zbus::connection::{Builder, Connection};
use zbus::zvariant::{DynamicDeserialize, DynamicType, OwnedValue};

use super::signals::{color_of, wants_less_motion};

/// How long the caller waits for an answer, with all that it takes.
const LIMIT: Duration = Duration::from_secs(1);

/// How long a call may take with nobody waiting for it any more: as long as programs commonly give
/// one of D-Bus, and the bus a service to start. A portal that needs longer than [`LIMIT`] to start,
/// as right after sign-in, is heard all the same, for whoever asks next.
const GIVE_UP: Duration = Duration::from_secs(25);

/// How the portal says that it has no setting of that name.
const NOT_FOUND: &str = "org.freedesktop.portal.Error.NotFound";

/// The settings portal. The bus starts it when it does not run yet, as for every app that asks.
const PORTAL: Service = Service {
    name: "org.freedesktop.portal.Desktop",
    path: "/org/freedesktop/portal/desktop",
    interface: "org.freedesktop.portal.Settings",
};

/// The settings that every desktop has under the same names, and GNOME's own.
const APPEARANCE: &str = "org.freedesktop.appearance";
const GNOME_INTERFACE: &str = "org.gnome.desktop.interface";

/// The daemon of the power profiles, under its name of today and the one from before.
const POWER_PROFILES: [Service; 2] = [
    Service {
        name: "org.freedesktop.UPower.PowerProfiles",
        path: "/org/freedesktop/UPower/PowerProfiles",
        interface: "org.freedesktop.UPower.PowerProfiles",
    },
    Service {
        name: "net.hadess.PowerProfiles",
        path: "/net/hadess/PowerProfiles",
        interface: "net.hadess.PowerProfiles",
    },
];

/// The bus itself.
const THE_BUS: Service = Service {
    name: "org.freedesktop.DBus",
    path: "/org/freedesktop/DBus",
    interface: "org.freedesktop.DBus",
};

static MOTION: Question<bool> = Question::new();
static POWER: Question<bool> = Question::new();
static ACCENT: Question<Option<[u8; 3]>> = Question::new();

/// See [`super::reduced_motion`].
pub fn reduced_motion() -> bool {
    MOTION
        .ask(LIMIT, || zbus::block_on(less_motion(Builder::session())))
        .unwrap_or(false)
}

/// See [`super::saves_power`].
pub fn saves_power() -> bool {
    POWER
        .ask(LIMIT, || zbus::block_on(power_saver(Builder::system())))
        .unwrap_or(false)
}

/// See [`super::accent_color`].
pub fn accent_color() -> Option<[u8; 3]> {
    ACCENT
        .ask(LIMIT, || zbus::block_on(accent(Builder::session())))
        .flatten()
}

/// An object of a service on a bus, and the interface it is asked by.
struct Service {
    name: &'static str,
    path: &'static str,
    interface: &'static str,
}

/// The bus, the service or the time gave no answer: which of them makes no difference to the caller.
#[derive(Debug, PartialEq, Eq)]
struct NoAnswer;

impl<E: std::error::Error> From<E> for NoAnswer {
    fn from(_: E) -> NoAnswer {
        NoAnswer
    }
}

/// A question to a bus, with the last answer to it.
struct Question<T> {
    state: Mutex<State<T>>,
    /// Tells the callers that it is no longer asked.
    ended: Condvar,
}

struct State<T> {
    /// Whether a thread asks it now.
    asking: bool,
    answer: Option<T>,
}

impl<T: Clone + Send> Question<T> {
    const fn new() -> Question<T> {
        Question {
            state: Mutex::new(State {
                asking: false,
                answer: None,
            }),
            ended: Condvar::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What `find` finds within `limit`, asked on a thread of its own, or what the thread that asks
    /// already finds by then. The last answer when there is none in time, or none at all; `None`
    /// before the first.
    fn ask(
        &'static self,
        limit: Duration,
        find: impl FnOnce() -> Result<T, NoAnswer> + Send + 'static,
    ) -> Option<T> {
        let mut state = self.state();
        if !state.asking {
            let asked = thread::Builder::new()
                .name("rf-platform-bus".to_owned())
                .spawn(move || {
                    // A panic is no answer either, and must not leave the question asked for good.
                    let found = panic::catch_unwind(AssertUnwindSafe(find));
                    let mut state = self.state();
                    if let Ok(Ok(answer)) = found {
                        state.answer = Some(answer);
                    }
                    state.asking = false;
                    self.ended.notify_all();
                });
            state.asking = asked.is_ok();
        }
        let (state, _) = self
            .ended
            .wait_timeout_while(state, limit, |state| state.asking)
            .unwrap_or_else(PoisonError::into_inner);
        state.answer.clone()
    }
}

/// A connection to `bus`, whose calls end after [`GIVE_UP`].
async fn connect(bus: zbus::Result<Builder<'static>>) -> Result<Connection, NoAnswer> {
    Ok(bus?.method_timeout(GIVE_UP).build().await?)
}

/// What `service` answers to `method`.
async fn call<T>(
    bus: &Connection,
    service: &Service,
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

/// The setting `key` of the portal; `None` where it says that there is none of that name, which is
/// also what it says when the part of it that is the desktop's own fails.
async fn setting(
    bus: &Connection,
    namespace: &str,
    key: &str,
) -> Result<Option<OwnedValue>, NoAnswer> {
    match call(bus, &PORTAL, PORTAL.interface, "ReadOne", &(namespace, key)).await {
        Ok(value) => Ok(Some(value)),
        Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == NOT_FOUND => Ok(None),
        Err(_) => Err(NoAnswer),
    }
}

async fn less_motion(bus: zbus::Result<Builder<'static>>) -> Result<bool, NoAnswer> {
    let bus = connect(bus).await?;
    let asked = setting(&bus, APPEARANCE, "reduced-motion").await?;
    let asked = asked.and_then(|value| value.downcast_ref::<u32>().ok());
    if wants_less_motion(asked, None) {
        return Ok(true);
    }
    let animates = setting(&bus, GNOME_INTERFACE, "enable-animations").await?;
    let animates = animates.and_then(|value| value.downcast_ref::<bool>().ok());
    if asked.is_none() && animates.is_none() {
        return Err(NoAnswer);
    }
    Ok(wants_less_motion(asked, animates))
}

/// `None` inside of the answer where the desktop says that it has no accent color.
async fn accent(bus: zbus::Result<Builder<'static>>) -> Result<Option<[u8; 3]>, NoAnswer> {
    let bus = connect(bus).await?;
    let color = setting(&bus, APPEARANCE, "accent-color").await?;
    let (red, green, blue) = color.ok_or(NoAnswer)?.downcast_ref::<(f64, f64, f64)>()?;
    Ok(color_of([red, green, blue]))
}

async fn power_saver(bus: zbus::Result<Builder<'static>>) -> Result<bool, NoAnswer> {
    let bus = connect(bus).await?;
    for daemon in &POWER_PROFILES {
        // A call would have the bus start the daemon, which is the system's to do.
        let runs: bool = call(
            &bus,
            &THE_BUS,
            THE_BUS.interface,
            "NameHasOwner",
            &daemon.name,
        )
        .await?;
        if !runs {
            continue;
        }
        let profile: OwnedValue = call(
            &bus,
            daemon,
            "org.freedesktop.DBus.Properties",
            "Get",
            &(daemon.interface, "ActiveProfile"),
        )
        .await?;
        return Ok(profile.downcast_ref::<&str>()? == "power-saver");
    }
    // Nobody keeps profiles here, so none of them saves power.
    Ok(false)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, mpsc};
    use std::time::Instant;

    use tempfile::TempDir;
    use zbus::object_server::Interface;
    use zbus::zvariant::Value;

    use super::*;

    /// Longer than anything here takes that is not to hang.
    const LONG: Duration = Duration::from_secs(20);
    const SHORT: Duration = Duration::from_millis(100);

    /// Waits until `is_so`, on a machine that may be busy.
    fn wait_until(what: &str, mut is_so: impl FnMut() -> bool) {
        let start = Instant::now();
        while !is_so() {
            assert!(start.elapsed() < LONG, "{what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// A question of the test's own, which nobody has asked.
    fn question<T: Clone + Send>() -> &'static Question<T> {
        Box::leak(Box::new(Question::new()))
    }

    #[test]
    fn an_answer_in_time_is_the_caller_s() {
        let asked = question();
        assert_eq!(asked.ask(LONG, || Err(NoAnswer)), None);
        assert_eq!(asked.ask(LONG, || Ok(7)), Some(7));
        assert_eq!(asked.ask(LONG, || Ok(8)), Some(8));
    }

    #[test]
    fn no_answer_leaves_the_last_one() {
        let asked = question();
        assert_eq!(asked.ask(LONG, || Ok(7)), Some(7));
        assert_eq!(asked.ask(LONG, || Err(NoAnswer)), Some(7));
        // A thread that panics gives none, and the question can be asked again.
        assert_eq!(asked.ask(LONG, || panic!("of the test")), Some(7));
        assert_eq!(asked.ask(LONG, || Ok(8)), Some(8));
    }

    #[test]
    fn a_question_that_hangs_holds_no_caller_and_is_not_asked_twice() {
        let asked = question();
        let (free, held) = mpsc::channel::<()>();
        assert_eq!(asked.ask(LONG, || Ok(1)), Some(1));
        let late = move || {
            let _ = held.recv();
            Ok(2)
        };
        assert_eq!(asked.ask(SHORT, late), Some(1));
        // It is still asked, so this one is not, which would answer.
        assert_eq!(asked.ask(SHORT, || Ok(3)), Some(1));
        drop(free);
        // Whoever comes next has the late answer: from waiting for it, or as the last one.
        assert_eq!(asked.ask(LONG, || Err(NoAnswer)), Some(2));
    }

    #[test]
    fn a_first_answer_that_comes_too_late_is_the_next_caller_s() {
        let asked = question();
        let (free, held) = mpsc::channel::<()>();
        let late = move || {
            let _ = held.recv();
            Ok(true)
        };
        assert_eq!(asked.ask(SHORT, late), None);
        drop(free);
        assert_eq!(asked.ask(LONG, || Err(NoAnswer)), Some(true));
    }

    #[test]
    fn a_bus_that_says_nothing_holds_no_caller() {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("bus");
        // It takes the connection and never answers, not even who it is.
        let silent = UnixListener::bind(&path).expect("a socket");
        let address = format!("unix:path={}", path.display());
        let asked = question();
        let start = Instant::now();
        let ask = move || zbus::block_on(less_motion(Builder::address(address.as_str())));
        assert_eq!(asked.ask(SHORT, ask), None);
        assert_eq!(asked.ask(SHORT, || Ok(true)), None);
        assert!(start.elapsed() < LONG, "{:?}", start.elapsed());
        // It ends, and the thread with it.
        drop(silent);
        wait_until("the thread has ended", || {
            asked.ask(LONG, || Ok(true)).is_some()
        });
    }

    #[test]
    fn where_no_bus_is_nothing_is_said() {
        let dir = tempfile::tempdir().expect("a folder");
        let address = format!("unix:path={}", dir.path().join("none").display());
        let none = || Builder::address(address.as_str());
        assert_eq!(zbus::block_on(less_motion(none())), Err(NoAnswer));
        assert_eq!(zbus::block_on(accent(none())), Err(NoAnswer));
        assert_eq!(zbus::block_on(power_saver(none())), Err(NoAnswer));
    }

    /// A bus of the test's own, which starts nothing but what the test wrote for it.
    struct PrivateBus {
        daemon: Child,
        dir: TempDir,
    }

    impl PrivateBus {
        fn start() -> PrivateBus {
            let dir = tempfile::tempdir().expect("a folder");
            let at = dir.path().display();
            // The bus would start this daemon of the power profiles for whoever calls it.
            fs::write(
                dir.path().join("profiles.service"),
                format!(
                    "[D-BUS Service]\nName={}\nExec=/usr/bin/touch {at}/started\n",
                    POWER_PROFILES[0].name
                ),
            )
            .expect("written");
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

        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        fn address(&self) -> String {
            format!("unix:path={}", self.path("bus").display())
        }

        /// What `asked` answers when `find` looks for it on this bus.
        fn ask<T, F>(
            &self,
            asked: &'static Question<T>,
            limit: Duration,
            find: fn(zbus::Result<Builder<'static>>) -> F,
        ) -> Option<T>
        where
            T: Clone + Send,
            F: Future<Output = Result<T, NoAnswer>> + 'static,
        {
            let address = self.address();
            asked.ask(limit, move || {
                zbus::block_on(find(Builder::address(address.as_str())))
            })
        }

        /// What `find` finds on this bus, with nothing known from before; `None` for no answer.
        /// Asked as the app asks, so that a test whose bus is wrong fails and does not hang.
        fn says<T, F>(&self, find: fn(zbus::Result<Builder<'static>>) -> F) -> Option<T>
        where
            T: Clone + Send + 'static,
            F: Future<Output = Result<T, NoAnswer>> + 'static,
        {
            self.ask(question(), LONG, find)
        }

        /// Puts `object` on the bus as `service`, until [`leave`].
        fn serve(&self, service: &'static Service, object: impl Interface) -> Connection {
            let address = self.address();
            let served = question().ask(LONG, move || {
                let bus = Builder::address(address.as_str()).and_then(|bus| {
                    bus.method_timeout(LONG)
                        .name(service.name)?
                        .serve_at(service.path, object)
                });
                Ok(zbus::block_on(bus.expect("a service").build())?)
            });
            served.expect("on the bus")
        }
    }

    /// Takes `service` off its bus, so that the next one can have its name.
    fn leave(served: &Connection, service: &Service) {
        let left = zbus::block_on(served.release_name(service.name));
        assert!(left.expect("an answer"), "{}", service.name);
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }

    /// The errors of the portal, of which `NotFound` says that it has no such setting.
    #[derive(Debug, zbus::DBusError)]
    #[zbus(prefix = "org.freedesktop.portal.Error")]
    enum PortalError {
        #[zbus(error)]
        Bus(zbus::Error),
        NotFound(String),
        Failed(String),
    }

    /// A setting of a portal: its two names and its value. Without one it fails when it is read.
    type Setting = (&'static str, &'static str, Option<Value<'static>>);

    /// It answers nothing while the test holds the lock.
    struct Portal(Arc<Mutex<Vec<Setting>>>);

    impl Portal {
        fn of(settings: Vec<Setting>) -> Portal {
            Portal(Arc::new(Mutex::new(settings)))
        }
    }

    #[zbus::interface(name = "org.freedesktop.portal.Settings")]
    impl Portal {
        fn read_one(&self, namespace: &str, key: &str) -> Result<OwnedValue, PortalError> {
            let settings = self.0.lock().expect("settings");
            let found = settings
                .iter()
                .find(|had| (had.0, had.1) == (namespace, key));
            let (_, _, value) = found.ok_or_else(|| PortalError::NotFound(key.to_owned()))?;
            let value = value
                .as_ref()
                .ok_or_else(|| PortalError::Failed(key.to_owned()))?;
            OwnedValue::try_from(value).map_err(|error| PortalError::Failed(error.to_string()))
        }
    }

    fn reduced(motion: u32) -> Setting {
        (APPEARANCE, "reduced-motion", Some(Value::from(motion)))
    }

    fn animated(animates: bool) -> Setting {
        let value = Some(Value::from(animates));
        (GNOME_INTERFACE, "enable-animations", value)
    }

    fn colored(channels: [f64; 3]) -> Setting {
        let [red, green, blue] = channels;
        let value = Some(Value::from((red, green, blue)));
        (APPEARANCE, "accent-color", value)
    }

    const BLUE: [f64; 3] = [0.2, 0.4, 1.0];
    const BLUE_BYTES: [u8; 3] = [51, 102, 255];

    struct Profiles(&'static str);

    #[zbus::interface(name = "net.hadess.PowerProfiles")]
    impl Profiles {
        #[zbus(property)]
        fn active_profile(&self) -> &str {
            self.0
        }
    }

    #[test]
    #[ignore = "needs dbus-daemon"]
    fn the_portal_s_settings_are_read_over_a_real_bus() {
        let bus = PrivateBus::start();
        // A bus without a portal.
        assert_eq!((bus.says(less_motion), bus.says(accent)), (None, None));
        // The settings, and what is found of motion and of the accent color.
        let cases = [
            // A desktop without the settings.
            (vec![], None, None),
            (
                vec![animated(false), colored(BLUE)],
                Some(true),
                Some(Some(BLUE_BYTES)),
            ),
            (
                vec![reduced(1), animated(true), colored([-1.0; 3])],
                Some(true),
                Some(None),
            ),
            // GNOME 50 after its animations were turned off in an older one.
            (vec![reduced(0), animated(false)], Some(true), None),
            (vec![reduced(0), animated(true)], Some(false), None),
            // Another desktop, which has no such setting as GNOME's.
            (vec![reduced(0)], Some(false), None),
            // Settings of another type than they are to have are none.
            (
                vec![
                    (APPEARANCE, "reduced-motion", Some(Value::from("1"))),
                    animated(true),
                    (APPEARANCE, "accent-color", Some(Value::from(1_u32))),
                ],
                Some(false),
                None,
            ),
            // One that cannot be read is not taken for one that is not there.
            (
                vec![(APPEARANCE, "reduced-motion", None), animated(true)],
                None,
                None,
            ),
        ];
        for (settings, motion, color) in cases {
            let what = format!("{settings:?}");
            let portal = bus.serve(&PORTAL, Portal::of(settings));
            assert_eq!(bus.says(less_motion), motion, "{what}");
            assert_eq!(bus.says(accent), color, "{what}");
            leave(&portal, &PORTAL);
        }
    }

    #[test]
    #[ignore = "needs dbus-daemon"]
    fn a_portal_that_is_busy_takes_nothing_back() {
        let bus = PrivateBus::start();
        let settings = Arc::new(Mutex::new(vec![reduced(1), colored(BLUE)]));
        let (motion, color) = (question(), question());
        let busy = settings.lock().expect("settings");
        let _portal = bus.serve(&PORTAL, Portal(settings.clone()));
        // As right after sign-in: the first answer comes too late, and is the next caller's.
        assert_eq!(bus.ask(motion, SHORT, less_motion), None);
        assert_eq!(bus.ask(color, SHORT, accent), None);
        drop(busy);
        assert_eq!(bus.ask(motion, LONG, less_motion), Some(true));
        assert_eq!(bus.ask(color, LONG, accent), Some(Some(BLUE_BYTES)));

        let mut busy = settings.lock().expect("settings");
        assert_eq!(bus.ask(motion, SHORT, less_motion), Some(true));
        assert_eq!(bus.ask(color, SHORT, accent), Some(Some(BLUE_BYTES)));
        // What the user changed meanwhile is heard once it answers again.
        *busy = vec![reduced(0), colored([-1.0; 3])];
        drop(busy);
        assert_eq!(bus.ask(motion, LONG, less_motion), Some(false));
        assert_eq!(bus.ask(color, LONG, accent), Some(None));
    }

    #[test]
    #[ignore = "needs dbus-daemon"]
    fn the_power_profile_is_read_over_a_real_bus_and_its_daemon_is_not_started() {
        let bus = PrivateBus::start();
        assert_eq!(bus.says(power_saver), Some(false));
        for (profile, is_saver) in [("power-saver", true), ("balanced", false)] {
            let daemon = bus.serve(&POWER_PROFILES[1], Profiles(profile));
            assert_eq!(bus.says(power_saver), Some(is_saver), "{profile}");
            leave(&daemon, &POWER_PROFILES[1]);
        }
        assert!(!bus.path("started").exists());
    }
}
