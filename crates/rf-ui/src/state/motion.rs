//! Which frame of an animation shows, and until when: the photo viewer's
//! ([`super::viewer::Viewer`]) and quick look's.

use std::time::{Duration, Instant};

use super::photo::Pixels;

/// The frames of an animation, and how long each shows.
pub type Frames = [(Pixels, Duration)];

/// An animation that plays, over and over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Playing {
    frame: usize,
    /// `None` for a picture that does not move.
    until: Option<Instant>,
}

impl Playing {
    /// `frames` come on screen, the first one first.
    pub fn start(frames: &Frames, now: Instant) -> Playing {
        Playing {
            frame: 0,
            until: frames.first().map(|(_, shows)| now + *shows),
        }
    }

    /// The number of the frame that shows.
    pub fn frame(&self) -> usize {
        self.frame
    }

    /// When the next frame is to show.
    pub fn until(&self) -> Option<Instant> {
        self.until
    }

    /// It is `now`: the next one of `frames` shows, when it is time.
    pub fn tick(&mut self, frames: &Frames, now: Instant) {
        let Some(until) = self.until.filter(|until| *until <= now) else {
            return;
        };
        self.frame = if self.frame + 1 < frames.len() {
            self.frame + 1
        } else {
            0
        };
        self.until = frames.get(self.frame).map(|(_, shows)| {
            // On time, unless it fell behind (the computer slept).
            let next = until + *shows;
            if next > now { next } else { now + *shows }
        });
    }
}
