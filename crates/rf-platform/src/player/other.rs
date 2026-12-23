//! Nothing plays here: Linux is for development.

use std::path::Path;
use std::time::Duration;

use super::{NoPlay, Now, PlayerFrame, Stage, Start};

pub(super) struct Player;

#[expect(
    clippy::unused_self,
    reason = "the systems with a player have something of it to use"
)]
impl Player {
    pub(super) fn open(_path: &Path, _start: Start) -> Player {
        Player
    }

    pub(super) fn play(&self) {}

    pub(super) fn pause(&self) {}

    pub(super) fn seek(&self, _at: Duration) {}

    pub(super) fn set_volume(&self, _volume: f32) {}

    pub(super) fn set_muted(&self, _muted: bool) {}

    pub(super) fn now(&self) -> Now {
        Now {
            stage: Stage::Failed(NoPlay::NoFeature),
            ..Now::default()
        }
    }

    pub(super) fn code(&self) -> Option<i64> {
        None
    }

    pub(super) fn frame(&self) -> Option<PlayerFrame> {
        None
    }
}
