//! The player of the sound or the video the preview shows (VIEW-03): the window has one, the state
//! says what it is to do ([`PlayerAsk`]), and a timer looks how far it is and takes its pictures.
//!
//! The pictures go to the screen as a property of their own (`Playback.frame`), and only new ones:
//! the rest of the window is not drawn again for them. Once nothing moves any more nobody looks.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use rf_platform::player::{NoPlay, Now, Player, PlayerFrame, Stage, Start};
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer, TimerMode};

use super::{Controller, with};
use crate::settings::MediaSettings;
use crate::state::{AppState, PlayerAsk};
use crate::windows::WindowId;
use crate::{MainWindow, Playback, ui_bridge};

/// How often a video that plays is looked at: as often as most screens show another picture.
const MOVING: Duration = Duration::from_millis(16);
/// How often what plays without pictures is, or what waits.
const STILL: Duration = Duration::from_millis(200);
/// How often what opens is, and a video whose place was just chosen: its picture comes soon.
const SOON: Duration = Duration::from_millis(40);
/// How long it is looked at after anything happened: what a player does of what it was asked for,
/// and the picture it stops at, come a little later.
const LINGERS: Duration = Duration::from_secs(1);
/// A bar that is dragged asks for a place no more often than this.
const SEEK_GAP: Duration = Duration::from_millis(100);

/// A player: the system's, or one of a test.
pub(crate) trait Plays {
    fn play(&self);
    fn pause(&self);
    fn seek(&self, at: Duration);
    fn set_sound(&self, sound: MediaSettings);
    fn now(&self) -> Now;
    /// The system's number for what went wrong.
    fn code(&self) -> Option<i64>;
    /// The next picture of a video, when there is one.
    fn frame(&self) -> Option<PlayerFrame>;
}

impl Plays for Player {
    fn play(&self) {
        Player::play(self);
    }

    fn pause(&self) {
        Player::pause(self);
    }

    fn seek(&self, at: Duration) {
        Player::seek(self, at);
    }

    fn set_sound(&self, sound: MediaSettings) {
        self.set_volume(loudness(sound));
        self.set_muted(sound.muted);
    }

    fn now(&self) -> Now {
        Player::now(self)
    }

    fn code(&self) -> Option<i64> {
        Player::code(self)
    }

    fn frame(&self) -> Option<PlayerFrame> {
        Player::frame(self)
    }
}

/// How loud `sound` is for a player: 0 to 1.
fn loudness(sound: MediaSettings) -> f32 {
    f32::from(sound.volume.min(100)) / 100.0
}

/// What opens a player.
pub(crate) type Opens = Rc<dyn Fn(&Path, Start) -> Box<dyn Plays>>;

/// The player of a window, while something plays or waits.
pub(super) struct PlayerPlace {
    opens: RefCell<Opens>,
    on: RefCell<Option<On>>,
    /// The number of the last picture of any player here, and of the one the screen shows; 0 for
    /// none.
    pictures: Cell<u64>,
    shown: Cell<u64>,
    timer: slint::Timer,
    /// How often the timer looks.
    pace: Cell<Duration>,
}

struct On {
    player: Box<dyn Plays>,
    /// The picture of the video that shows, and its number.
    picture: Option<(slint::Image, u64)>,
    /// When it last went to a place that was chosen, and the place it is still to go to.
    sought: Option<Instant>,
    seek: Option<Duration>,
    /// When it was last asked for something, or did something by itself.
    busy: Instant,
    /// What went wrong was told.
    told: bool,
}

impl fmt::Debug for PlayerPlace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlayerPlace")
            .field("on", &self.on.borrow().is_some())
            .finish_non_exhaustive()
    }
}

impl PlayerPlace {
    pub(super) fn new() -> PlayerPlace {
        PlayerPlace {
            opens: RefCell::new(Rc::new(|path, start| Box::new(Player::open(path, start)))),
            on: RefCell::default(),
            pictures: Cell::default(),
            shown: Cell::default(),
            timer: slint::Timer::default(),
            pace: Cell::default(),
        }
    }

    /// The players are `opens`'s from now on: a test's.
    #[cfg(test)]
    pub(super) fn plays_with(&self, opens: Opens) {
        *self.opens.borrow_mut() = opens;
    }

    /// Nothing plays any more.
    pub(super) fn close(&self) {
        self.timer.stop();
        *self.on.borrow_mut() = None;
    }

    /// The picture of the video that shows, while one does, and its number.
    fn picture(&self) -> Option<(slint::Image, u64)> {
        self.on.borrow().as_ref()?.picture.clone()
    }

    /// The number of another picture.
    fn next_picture(&self) -> u64 {
        self.pictures.set(self.pictures.get() + 1);
        self.pictures.get()
    }

    /// Looks every `pace` from now on, for the window `id`.
    fn look_every(&self, pace: Duration, id: WindowId) {
        if self.timer.running() && self.pace.replace(pace) == pace {
            return;
        }
        self.pace.set(pace);
        self.timer.start(TimerMode::Repeated, pace, move || {
            with(id, Controller::look_at_player);
        });
    }
}

impl On {
    /// Goes to `at`, unless it went to another place a moment ago: then a little later.
    fn seek(&mut self, at: Duration, time: Instant) {
        let waits = self
            .sought
            .is_some_and(|last| time.saturating_duration_since(last) < SEEK_GAP);
        self.seek = waits.then_some(at);
        if !waits {
            self.sought = Some(time);
            self.player.seek(at);
        }
    }

    /// How far it is at `time`, with its next picture taken, which `number` numbers; and how soon to
    /// look again, `None` for not before it is asked for something.
    fn look(&mut self, time: Instant, number: impl FnOnce() -> u64) -> (Now, Option<Duration>) {
        if let Some(at) = self.seek.take() {
            self.seek(at, time);
            self.busy = time;
        }
        if let Some(frame) = self.player.frame() {
            self.picture = image(&frame).map(|image| (image, number()));
            self.busy = time;
        }
        let now = self.player.now();
        if now.playing || now.stage == Stage::Opening {
            self.busy = time;
        }
        if let Stage::Failed(why) = now.stage
            && !self.told
        {
            self.told = true;
            tell_trouble(why, self.player.code());
        }
        let since = |last: Instant| time.saturating_duration_since(last);
        let just_sought = self.sought.is_some_and(|last| since(last) < LINGERS);
        let pace = if matches!(now.stage, Stage::Failed(_)) || since(self.busy) > LINGERS {
            None
        } else if now.playing && now.video.is_some() {
            Some(MOVING)
        } else if now.stage == Stage::Opening || just_sought {
            Some(SOON)
        } else {
            Some(STILL)
        };
        (now, pace)
    }
}

/// Why something does not play, and the system's number for it: the screen only says the first.
#[expect(
    clippy::print_stderr,
    reason = "the app has no log of its own yet; Slint's own messages go to the same place"
)]
fn tell_trouble(why: NoPlay, code: Option<i64>) {
    eprintln!("a sound or a video does not play: {why:?}, {code:?}");
}

/// `frame` as the screen shows it; `None` for one that has not as many pixels as it says.
fn image(frame: &PlayerFrame) -> Option<slint::Image> {
    let pixels = u64::from(frame.width) * u64::from(frame.height) * 4;
    if usize::try_from(pixels) != Ok(frame.rgba.len()) {
        return None;
    }
    let buffer =
        SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&frame.rgba, frame.width, frame.height);
    Some(slint::Image::from_rgba8(buffer))
}

impl Controller {
    /// Does what the state asks of the player.
    pub(super) fn player_work(&self, ask: PlayerAsk) {
        let place = &self.player;
        match ask {
            PlayerAsk::Open { path, at, sound } => {
                // The last one lets go of its file and of the sound first.
                place.close();
                let start = Start {
                    playing: true,
                    at,
                    volume: loudness(sound),
                    muted: sound.muted,
                };
                let opens = Rc::clone(&place.opens.borrow());
                *place.on.borrow_mut() = Some(On {
                    player: opens(&path, start),
                    picture: None,
                    sought: None,
                    seek: None,
                    busy: Instant::now(),
                    told: false,
                });
                return place.look_every(SOON, self.id);
            }
            PlayerAsk::Close => return place.close(),
            _ => {}
        }
        let mut on = place.on.borrow_mut();
        let Some(on) = on.as_mut() else {
            return;
        };
        on.busy = Instant::now();
        match ask {
            PlayerAsk::Play => on.player.play(),
            PlayerAsk::Pause => on.player.pause(),
            PlayerAsk::Seek(at) => on.seek(at, Instant::now()),
            PlayerAsk::Sound(sound) => on.player.set_sound(sound),
            PlayerAsk::Open { .. } | PlayerAsk::Close => {}
        }
        place.look_every(SOON, self.id);
    }

    /// Looks how far the player is, and shows it. In a window out of sight it waits.
    fn look_at_player(&self) {
        let Some(window) = self.window.upgrade() else {
            return self.player.close();
        };
        let plays = |state: &AppState| state.player().is_some_and(|player| player.playing);
        if (!window.window().is_visible() || window.window().is_minimized())
            && self.state.borrow().as_ref().is_some_and(plays)
        {
            self.update(AppState::player_out_of_sight);
        }
        let place = &self.player;
        let time = Instant::now();
        let looked = place
            .on
            .borrow_mut()
            .as_mut()
            .map(|on| on.look(time, || place.next_picture()));
        let Some((now, pace)) = looked else {
            return;
        };
        match pace {
            Some(pace) => place.look_every(pace, self.id),
            None => place.timer.stop(),
        }
        if let Some(state) = self.state.borrow_mut().as_mut() {
            state.player_is(&now, time);
            self.show_player(&window, state);
        }
    }

    /// Shows what plays, or could, of the item in the preview. What is as it was is not drawn again:
    /// an equal value changes nothing, and a picture, which equals no other, is set once.
    pub(super) fn show_player(&self, window: &MainWindow, state: &AppState) {
        let playback = window.global::<Playback<'_>>();
        playback.set_now(ui_bridge::player_view(state.player()));
        let picture = self.player.picture();
        let number = picture.as_ref().map_or(0, |(_, number)| *number);
        if self.player.shown.replace(number) != number {
            playback.set_moving(picture.is_some());
            playback.set_frame(picture.map(|(image, _)| image).unwrap_or_default());
        }
    }
}

/// The callbacks of the bar under a sound or a video in the preview.
pub(super) fn connect_player(window: &MainWindow, id: WindowId) {
    let bar = window.global::<Playback<'_>>();
    bar.on_toggled(move || {
        with(id, |c| c.update(AppState::toggle_player));
    });
    bar.on_sought(move |part| {
        with(id, |c| c.update(|state| state.seek_player_to(part)));
    });
    bar.on_volume_chosen(move |part| {
        with(id, |c| {
            c.update(|state| state.set_volume(ui_bridge::percent_of(part)));
        });
    });
    bar.on_mute_toggled(move || {
        with(id, |c| c.update(AppState::toggle_mute));
    });
}

#[cfg(test)]
mod tests {
    use std::thread;

    use i_slint_backend_testing::mock_elapsed_time;
    use rf_core::{Entry, EntryKind};
    use rf_preview::media::{Media, MediaKind};

    use super::super::testkit::Bench;
    use super::*;
    use crate::PlayerView;
    use crate::keys::QuickLookKey;
    use crate::preview::{MediaPreview, PreviewContent, Previewed};

    const LENGTH: Duration = Duration::from_secs(100);

    /// A player that notes what it is asked for, and says what the test has it say.
    #[derive(Default)]
    struct Fake {
        asks: RefCell<Vec<String>>,
        now: Cell<Now>,
        frame: RefCell<Option<PlayerFrame>>,
    }

    /// The window's end of a [`Fake`]: the test hears when it goes.
    struct Held(Rc<Fake>);

    impl Fake {
        fn note(&self, ask: String) {
            self.asks.borrow_mut().push(ask);
        }
    }

    impl Plays for Held {
        fn play(&self) {
            self.0.note("play".to_owned());
        }

        fn pause(&self) {
            self.0.note("pause".to_owned());
        }

        fn seek(&self, at: Duration) {
            self.0.note(format!("seek {}", at.as_secs()));
        }

        fn set_sound(&self, sound: MediaSettings) {
            self.0.note(format!("sound {}", sound.volume));
        }

        fn now(&self) -> Now {
            self.0.now.get()
        }

        fn code(&self) -> Option<i64> {
            None
        }

        fn frame(&self) -> Option<PlayerFrame> {
            self.0.frame.take()
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            self.0.note("gone".to_owned());
        }
    }

    /// A window whose left folder has a video and a text, quick look open over the video, and what
    /// it plays with.
    fn playing() -> (Bench, Rc<Fake>, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (left, right) = (dir.path().join("left"), dir.path().join("right"));
        std::fs::create_dir(&left).expect("a folder");
        std::fs::create_dir(&right).expect("a folder");
        let entries = ["a.mp4", "b.txt"].map(|name| Entry::new(name, EntryKind::File));
        let bench = Bench::new(dir.path(), &left, &right, &entries, (1280.0, 800.0));
        let fake = Rc::new(Fake::default());
        let made = Rc::clone(&fake);
        bench
            .controller()
            .player
            .plays_with(Rc::new(move |path, start| {
                let name = path.file_name().expect("a name").to_string_lossy();
                made.note(format!("open {name} {}", start.at.as_secs()));
                Box::new(Held(Rc::clone(&made)))
            }));
        bench
            .window
            .invoke_key(" ".into(), false, false, false, false, false);
        answer(&bench);
        (bench, fake, dir)
    }

    /// The worker says what the video under quick look is.
    fn answer(bench: &Bench) {
        bench.controller().update(|state| {
            let generation = state.preview().expect("an item").generation;
            let about = Media {
                length: Some(LENGTH),
                ..Media::default()
            };
            let content = PreviewContent::Media(Box::new(MediaPreview {
                kind: MediaKind::Video,
                about,
                still: None,
            }));
            state.previewed(
                Previewed {
                    generation,
                    content,
                },
                Instant::now(),
            )
        });
    }

    fn shown(bench: &Bench) -> PlayerView {
        bench.window.global::<Playback<'_>>().get_now()
    }

    /// The width of the picture that moves, when one does.
    fn moving(bench: &Bench) -> Option<u32> {
        let playback = bench.window.global::<Playback<'_>>();
        playback
            .get_moving()
            .then(|| playback.get_frame().size().width)
    }

    /// So many milliseconds pass for the timers.
    fn wait(milliseconds: u64) {
        mock_elapsed_time(Duration::from_millis(milliseconds));
    }

    /// What the player was asked for since the last time.
    fn asks(fake: &Fake) -> Vec<String> {
        fake.asks.take()
    }

    fn plays_at(fake: &Fake, seconds: u64) {
        fake.now.set(Now {
            stage: Stage::Ready,
            playing: true,
            at: Duration::from_secs(seconds),
            length: Some(LENGTH),
            video: Some((4, 2)),
            silent: false,
        });
    }

    #[test]
    fn the_pictures_of_a_video_show_while_it_plays_and_go_with_it() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, fake, _dir) = playing();
        assert_eq!(asks(&fake), ["open a.mp4 0"]);
        let now = shown(&bench);
        assert!(now.shown && now.playing);
        assert_eq!(moving(&bench), None);
        assert_eq!(now.length, "1:40");

        plays_at(&fake, 50);
        *fake.frame.borrow_mut() = Some(PlayerFrame {
            width: 4,
            height: 2,
            rgba: vec![9; 32],
        });
        wait(60);
        // It is where the player says once that has had its time.
        thread::sleep(Duration::from_millis(450));
        wait(60);
        assert_eq!(moving(&bench), Some(4));
        let now = shown(&bench);
        assert_eq!((now.time.as_str(), now.at), ("0:50", 0.5));
        // A picture that is not whole is none.
        *fake.frame.borrow_mut() = Some(PlayerFrame {
            width: 4,
            height: 2,
            rgba: vec![9; 31],
        });
        wait(60);
        assert_eq!(moving(&bench), None);

        bench
            .controller()
            .update(|state| state.quick_look_key(QuickLookKey::Close));
        assert_eq!(asks(&fake), ["gone"]);
        assert!(!shown(&bench).shown, "nothing plays");
        assert_eq!(moving(&bench), None);
        bench.finish();
    }

    #[test]
    fn a_bar_that_is_dragged_asks_now_and_then_and_for_the_last_place() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, fake, _dir) = playing();
        plays_at(&fake, 0);
        asks(&fake);
        let bar = bench.window.global::<Playback<'_>>();
        for part in [0.1, 0.2, 0.3] {
            bar.invoke_sought(part);
        }
        assert_eq!(asks(&fake), ["seek 10"]);
        assert_eq!(shown(&bench).time, "0:30", "the bar is where it was let go");
        thread::sleep(SEEK_GAP);
        wait(60);
        assert_eq!(asks(&fake), ["seek 30"]);
        wait(500);
        assert_eq!(asks(&fake), Vec::<String>::new());
        bench.finish();
    }

    #[test]
    fn the_buttons_and_the_volume_reach_the_player_and_the_settings() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, fake, _dir) = playing();
        asks(&fake);
        let bar = bench.window.global::<Playback<'_>>();
        bar.invoke_toggled();
        bar.invoke_toggled();
        bar.invoke_volume_chosen(0.35);
        bar.invoke_mute_toggled();
        assert_eq!(asks(&fake), ["pause", "play", "sound 35", "sound 35"]);
        let now = shown(&bench);
        assert!(now.muted);
        assert_eq!(now.volume_said, "0%");
        let settings = bench.controller().snapshot().expect("the panes show").0;
        assert_eq!((settings.media.volume, settings.media.muted), (35, true));
        bench.finish();
    }

    #[test]
    fn what_does_not_play_is_left_alone_until_it_is_asked_again() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, fake, _dir) = playing();
        fake.now.set(Now {
            stage: Stage::Failed(NoPlay::NoCodec),
            ..Now::default()
        });
        wait(60);
        assert_eq!(asks(&fake), ["open a.mp4 0"]);
        assert!(!shown(&bench).playing);
        assert!(shown(&bench).trouble);
        assert_ne!(shown(&bench).note, "");
        assert!(!bench.controller().player.timer.running());

        bench.window.global::<Playback<'_>>().invoke_toggled();
        assert_eq!(asks(&fake), ["gone", "open a.mp4 0"]);
        assert!(!shown(&bench).trouble);
        assert_eq!(shown(&bench).note, "");
        assert!(bench.controller().player.timer.running());
        bench.finish();
    }

    #[test]
    fn a_player_that_waits_is_left_alone_and_a_film_that_plays_is_drawn_in_steps() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, fake, _dir) = playing();
        let place = &bench.controller().player;
        plays_at(&fake, 50);
        let ask = |ask| bench.controller().update(ask);
        ask(AppState::toggle_player);
        fake.now.set(Now {
            playing: false,
            ..fake.now.get()
        });
        wait(60);
        assert!(place.timer.running(), "what it does comes a little later");
        thread::sleep(LINGERS);
        wait(300);
        wait(300);
        assert!(!place.timer.running(), "nobody looks any more");
        // What it is asked for is seen again.
        ask(AppState::toggle_player);
        assert!(place.timer.running());
        plays_at(&fake, 50);
        wait(60);
        let first = shown(&bench);
        // A moment later its bar and its words are the same.
        fake.now.set(Now {
            at: Duration::from_millis(50_020),
            ..fake.now.get()
        });
        wait(60);
        assert_eq!(shown(&bench), first);
        fake.now.set(Now {
            at: Duration::from_millis(50_300),
            ..fake.now.get()
        });
        wait(60);
        let now = shown(&bench);
        assert_eq!((now.time.as_str(), now.at), ("0:50", 0.503));
        bench.finish();
    }

    #[test]
    fn a_picture_is_shown_once_and_another_player_begins_without_one() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, fake, _dir) = playing();
        let place = &bench.controller().player;
        let frame = |width: u32| {
            let rgba = vec![9; usize::try_from(width * 8).expect("a small picture")];
            *fake.frame.borrow_mut() = Some(PlayerFrame {
                width,
                height: 2,
                rgba,
            });
        };
        plays_at(&fake, 1);
        frame(4);
        wait(60);
        assert_eq!((moving(&bench), place.shown.get()), (Some(4), 1));
        // Without a new one nothing is set, which the screen would draw.
        let playback = bench.window.global::<Playback<'_>>();
        playback.set_moving(false);
        wait(60);
        bench.controller().redraw();
        assert_eq!(moving(&bench), None);
        // Another player's first picture is not taken for the last one's.
        fake.now.set(Now {
            stage: Stage::Failed(NoPlay::Broken),
            ..Now::default()
        });
        wait(60);
        playback.invoke_toggled();
        frame(6);
        plays_at(&fake, 0);
        wait(60);
        assert_eq!((moving(&bench), place.shown.get()), (Some(6), 2));
        bench.finish();
    }

    #[test]
    fn a_window_that_hides_is_quiet_and_one_that_closes_plays_nothing() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, fake, _dir) = playing();
        plays_at(&fake, 1);
        asks(&fake);
        bench.window.hide().expect("hidden");
        wait(300);
        assert_eq!(asks(&fake), ["pause"]);
        assert!(!shown(&bench).playing);
        bench.window.show().expect("shown");
        wait(300);
        assert_eq!(asks(&fake), Vec::<String>::new());
        bench.controller().close_viewers();
        assert_eq!(asks(&fake), ["gone"]);
        bench.finish();
    }
}
