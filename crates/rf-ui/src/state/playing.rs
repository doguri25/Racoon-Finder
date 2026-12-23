//! What plays of the item the preview shows (VIEW-03): a sound, or a video. A child of
//! [`state`](super), so these methods see the fields of [`AppState`].
//!
//! Quick look plays it at once; the preview panel shows it, and plays it when it is asked to (▶, a
//! press on its picture or its bar). There is one player in a window, the one of the item that
//! shows: another item, a closed quick look and a hidden panel end it
//! ([`AppState::follow_playing`], which [`AppState::follow_preview`] calls). A window that goes out
//! of sight silences it, and it stays silent as the window comes back
//! ([`AppState::player_out_of_sight`]). A file that changes while it plays (it is still being
//! written) goes on as it was opened, and is opened anew when it is to play again.
//!
//! The state asks ([`PlayerAsk`]) and the controller, which has the player, tells how far it is
//! ([`AppState::player_is`]). A player answers a little late: for [`SETTLES`] after it was asked for
//! something, what it says against that is how it was before, and is not taken.
//!
//! How loud it plays is the user's, for every file and every window, and is kept in the settings
//! ([`MediaSettings`]).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use rf_platform::player::{NoPlay, Now, Stage};
use rf_preview::media::MediaKind;

use super::{AppState, Effect};
use crate::settings::MediaSettings;

/// How far Shift+← and Shift+→ go.
pub const PLAYER_STEP: Duration = Duration::from_secs(10);
/// How much louder ↑ makes it, in percent.
const VOLUME_STEP: u8 = 10;
/// How long a player may take to do what it was asked for.
const SETTLES: Duration = Duration::from_millis(400);
/// What a player says of its place is what it was asked for when it is as near as this.
const NEAR: Duration = Duration::from_secs(1);

/// What the controller is to do with its player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayerAsk {
    /// Play the file at `path` from `at` on, in the place of what played before.
    Open {
        path: PathBuf,
        at: Duration,
        sound: MediaSettings,
    },
    /// Go on, or begin anew after the end.
    Play,
    Pause,
    Seek(Duration),
    Sound(MediaSettings),
    Close,
}

/// What plays, and how loud whatever plays next will be.
#[derive(Debug, Default)]
pub(super) struct PlayingWork {
    sound: MediaSettings,
    on: Option<On>,
}

/// The player of the item that shows.
#[derive(Debug)]
struct On {
    /// The number of the item's request, and the one it had when its file was opened: another one,
    /// and the file has changed since.
    item: u64,
    opened: u64,
    /// Quick look plays it, and ends it as it closes.
    in_quick_look: bool,
    playing: bool,
    ended: bool,
    at: Duration,
    said: Said,
    trouble: Option<NoPlay>,
    asked: Asked,
}

/// What the player says of the file.
#[derive(Clone, Copy, Debug, Default)]
struct Said {
    length: Option<Duration>,
    /// Its sound has no device to be heard on.
    silent: bool,
}

/// Whether the player was asked for something it may not have done yet.
#[derive(Clone, Copy, Debug)]
enum Asked {
    No,
    /// It has not said anything since.
    Now,
    /// It first said something else then.
    Since(Instant),
}

/// What the screen shows of a sound or a video that plays or could ([`AppState::player`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerShown {
    pub kind: MediaKind,
    pub playing: bool,
    pub at: Duration,
    pub length: Option<Duration>,
    pub sound: MediaSettings,
    /// Why it does not play.
    pub trouble: Option<NoPlay>,
    /// A film plays, and there is no device for its sound.
    pub silent: bool,
}

impl On {
    /// It was asked for something, and shows as it will be.
    fn ask(&mut self, playing: bool, at: Duration) {
        self.playing = playing;
        self.at = at;
        self.ended = false;
        self.asked = Asked::Now;
    }

    /// Whether what the player says (`now`, at `time`) is how it is, and not how it was before it
    /// did what it was asked for.
    fn is_settled(&mut self, now: &Now, time: Instant) -> bool {
        let as_asked = now.playing == self.playing
            && (now.stage == Stage::Ended) == self.ended
            && now.at.abs_diff(self.at) < NEAR;
        let settled = as_asked
            || match self.asked {
                Asked::No => true,
                Asked::Now => {
                    self.asked = Asked::Since(time);
                    false
                }
                Asked::Since(first) => time.saturating_duration_since(first) >= SETTLES,
            };
        if settled {
            self.asked = Asked::No;
        }
        settled
    }
}

impl AppState {
    /// How loud a sound plays.
    pub fn media_settings(&self) -> MediaSettings {
        self.preview.playing.sound
    }

    /// Sets how loud a sound plays, what plays now too.
    pub fn set_media_settings(&mut self, sound: MediaSettings) -> Vec<Effect> {
        let work = &mut self.preview.playing;
        if work.sound == sound {
            return Vec::new();
        }
        work.sound = sound;
        match work.on {
            Some(_) => vec![Effect::Player(PlayerAsk::Sound(sound))],
            None => Vec::new(),
        }
    }

    /// What shows of the sound or the video in the preview, when it can play.
    pub fn player(&self) -> Option<PlayerShown> {
        let item = self.playable()?;
        let work = &self.preview.playing;
        let shown = PlayerShown {
            kind: item.kind,
            playing: false,
            at: Duration::ZERO,
            length: item.length,
            sound: work.sound,
            trouble: None,
            silent: false,
        };
        let on = work.on.as_ref().filter(|on| on.item == item.item);
        Some(on.map_or(shown, |on| {
            let length = on.said.length.or(item.length);
            PlayerShown {
                playing: on.playing,
                at: length.map_or(on.at, |length| on.at.min(length)),
                length,
                trouble: on.trouble,
                silent: on.said.silent,
                ..shown
            }
        }))
    }

    /// The player says how far it is, at `time`.
    pub fn player_is(&mut self, now: &Now, time: Instant) {
        let Some(on) = &mut self.preview.playing.on else {
            return;
        };
        on.said.length = now.length.or(on.said.length);
        on.said.silent = now.silent;
        match now.stage {
            Stage::Opening => {}
            Stage::Failed(why) => {
                on.playing = false;
                on.trouble = Some(why);
            }
            Stage::Ready | Stage::Ended => {
                if on.is_settled(now, time) {
                    on.playing = now.playing;
                    on.ended = now.stage == Stage::Ended;
                    on.at = now.at;
                }
            }
        }
    }

    /// Makes what plays follow the item that shows and quick look (module docs).
    pub(super) fn follow_playing(&mut self) -> Vec<Effect> {
        let quick = self.quick_look_open();
        let item = self.playable();
        let shown = item.as_ref().map(|item| item.item);
        let mut effects = Vec::new();
        let on = &mut self.preview.playing.on;
        if on
            .as_ref()
            .is_some_and(|on| shown != Some(on.item) || (on.in_quick_look && !quick))
        {
            *on = None;
            effects.push(Effect::Player(PlayerAsk::Close));
        }
        if !quick || item.is_none() {
            return effects;
        }
        match on {
            None => effects.extend(self.play_from(Duration::ZERO)),
            // The panel played it, or paused it: it goes on from there.
            Some(on) if !on.in_quick_look => {
                on.in_quick_look = true;
                if !on.playing && on.trouble.is_none() {
                    effects.extend(self.play_on());
                }
            }
            Some(_) => {}
        }
        effects
    }

    /// The file of the item `last` changed, which is the item `now` since: what plays goes on.
    pub(super) fn playing_changed(&mut self, last: u64, now: u64) {
        if let Some(on) = &mut self.preview.playing.on
            && on.item == last
        {
            on.item = now;
        }
    }

    /// What waits plays on from there, and from the beginning after its end: as the file is now.
    fn play_on(&mut self) -> Vec<Effect> {
        let Some(on) = &mut self.preview.playing.on else {
            return Vec::new();
        };
        let at = if on.ended { Duration::ZERO } else { on.at };
        if on.item != on.opened {
            return self.play_from(at);
        }
        on.ask(true, at);
        vec![Effect::Player(PlayerAsk::Play)]
    }

    /// Begins to play what shows, from `at` on.
    fn play_from(&mut self, at: Duration) -> Vec<Effect> {
        let in_quick_look = self.quick_look_open();
        let Some(item) = self.playable() else {
            return Vec::new();
        };
        let work = &mut self.preview.playing;
        work.on = Some(On {
            item: item.item,
            opened: item.item,
            in_quick_look,
            playing: true,
            ended: false,
            at,
            said: Said::default(),
            trouble: None,
            asked: Asked::Now,
        });
        vec![Effect::Player(PlayerAsk::Open {
            path: item.path,
            at,
            sound: work.sound,
        })]
    }

    /// ▶ and ⏸, a press on the picture, P: it plays or waits. What could not play is tried again.
    pub fn toggle_player(&mut self) -> Vec<Effect> {
        match &mut self.preview.playing.on {
            Some(on) if on.playing => {
                on.ask(false, on.at);
                vec![Effect::Player(PlayerAsk::Pause)]
            }
            Some(on) if on.trouble.is_none() => self.play_on(),
            _ => self.play_from(Duration::ZERO),
        }
    }

    /// Goes to `at`: what does not play yet begins there.
    fn seek_player(&mut self, at: Duration) -> Vec<Effect> {
        match &mut self.preview.playing.on {
            Some(on) if on.trouble.is_none() => {
                on.ask(on.playing, at);
                vec![Effect::Player(PlayerAsk::Seek(at))]
            }
            _ => self.play_from(at),
        }
    }

    /// The bar was pressed or dragged to `part` of its length (0 to 1).
    pub fn seek_player_to(&mut self, part: f32) -> Vec<Effect> {
        let Some(length) = self.player().and_then(|shown| shown.length) else {
            return Vec::new();
        };
        let at = length.as_secs_f64() * f64::from(part.clamp(0.0, 1.0));
        self.seek_player(Duration::try_from_secs_f64(at).map_or(length, |at| at.min(length)))
    }

    /// Shift+← and Shift+→: [`PLAYER_STEP`] back, or `ahead`, within its length.
    pub(super) fn step_player(&mut self, ahead: bool) -> Vec<Effect> {
        let Some(shown) = self.player().filter(|shown| shown.trouble.is_none()) else {
            return Vec::new();
        };
        let at = if ahead {
            let at = shown.at.saturating_add(PLAYER_STEP);
            shown.length.map_or(at, |length| at.min(length))
        } else {
            shown.at.saturating_sub(PLAYER_STEP)
        };
        self.seek_player(at)
    }

    /// The bar of the volume was pressed or dragged to `percent`: it is heard again.
    pub fn set_volume(&mut self, percent: u8) -> Vec<Effect> {
        self.set_media_settings(MediaSettings {
            volume: percent.min(100),
            muted: false,
        })
    }

    /// ↑ and ↓: a little `louder`, or softer.
    pub(super) fn step_volume(&mut self, louder: bool) -> Vec<Effect> {
        if self.playable().is_none() {
            return Vec::new();
        }
        let volume = self.media_settings().volume;
        self.set_volume(if louder {
            volume.saturating_add(VOLUME_STEP)
        } else {
            volume.saturating_sub(VOLUME_STEP)
        })
    }

    /// The speaker, M: nothing is heard, or it is heard again.
    pub fn toggle_mute(&mut self) -> Vec<Effect> {
        if self.playable().is_none() {
            return Vec::new();
        }
        let sound = self.media_settings();
        self.set_media_settings(MediaSettings {
            muted: !sound.muted,
            ..sound
        })
    }

    /// The window went out of sight (behind the tray icon, or minimized): what plays waits.
    pub fn player_out_of_sight(&mut self) -> Vec<Effect> {
        let playing = self
            .preview
            .playing
            .on
            .as_ref()
            .is_some_and(|on| on.playing);
        if playing {
            self.toggle_player()
        } else {
            Vec::new()
        }
    }
}
