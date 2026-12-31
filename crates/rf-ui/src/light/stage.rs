//! What the light shows at a moment, and when the next picture of it is due.
//!
//! Every function that needs the time is given it. The controller asks for the next picture
//! ([`Stage::next`]) when something changed and when the last answer said so; while nothing moves
//! there is no next one, and the app does nothing.

use std::time::{Duration, Instant};

use super::paint::{Area, Flow, LIGHTS, Light, Mote, Paints, PaneLight, Rgb, Ripple, Scene};
use super::sky::{Sky, rgb};
use crate::settings::Motion;
use crate::theme::{LightTokens, Rgba, Tokens};

/// How long the lights take to the places of another folder.
const FADE: Duration = Duration::from_millis(700);
/// How long the glow takes from pane to pane.
const TURN: Duration = Duration::from_millis(260);
/// How long a ring runs.
const RING: Duration = Duration::from_millis(1100);
/// How long the light is away after the trash was emptied.
const DIM: Duration = Duration::from_millis(1800);
/// A job shows as a stream only once it has run this long: a quick one would only flicker.
const PATIENCE: Duration = Duration::from_millis(300);
/// How long a stream takes to come, and to go.
const SWELL: Duration = Duration::from_millis(400);
/// How long after the window was last used the light still sways.
const AWAKE: Duration = Duration::from_secs(12);

/// Between two pictures: while something changes, while a stream runs, and while the light only
/// sways.
const QUICK: Duration = Duration::from_millis(33);
const STREAM: Duration = Duration::from_millis(50);
const SWAY: Duration = Duration::from_millis(83);
/// Between two pictures of a stream while another window is in front.
const BEHIND: Duration = Duration::from_millis(500);

/// How a job ended, as the light tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// All of it is done: a ring runs outward.
    Done,
    /// Some or all of it failed: the ring has the color of a warning.
    Failed,
    /// It took back an earlier one: the ring runs inward.
    Undone,
    /// The trash was emptied: the light goes out and comes back.
    Emptied,
    /// It was stopped, or nothing was to do: the stream only ends.
    Nothing,
}

/// What a theme gives the light.
#[derive(Clone, Debug, PartialEq)]
struct Dress {
    tokens: LightTokens,
    paints: Paints,
    warning: Rgb,
}

/// The lights of one side.
#[derive(Clone, Copy, Debug)]
struct Side {
    area: Option<Area>,
    sky: Option<Sky>,
    /// The lights it changes from, the folder they were of, and since when.
    before: Option<Before>,
    /// The share of the active pane's glow it had as that last changed.
    glow_before: f32,
}

/// What a side showed before.
#[derive(Clone, Copy, Debug)]
struct Before {
    lights: [Light; LIGHTS],
    sky: Option<Sky>,
    since: Instant,
}

/// A job that brings something to a side.
#[derive(Clone, Copy, Debug)]
struct Work<Id> {
    id: Id,
    from: Option<usize>,
    to: usize,
    since: Instant,
    ended: Option<Instant>,
    /// How much is done, and how much of it the light shows: it follows softly.
    done: Option<f32>,
    shown: f32,
}

#[derive(Clone, Copy, Debug)]
struct Ring {
    at: (f32, f32),
    since: Instant,
    color: Rgb,
    inward: bool,
}

/// The light of one window. `Id` names a job.
#[derive(Debug)]
pub struct Stage<Id> {
    dress: Option<Dress>,
    motion: Motion,
    width: f32,
    height: f32,
    sides: [Side; 2],
    active: usize,
    turned: Option<Instant>,
    works: Vec<Work<Id>>,
    rings: Vec<Ring>,
    dimmed: Option<Instant>,
    used: Option<Instant>,
    front: bool,
    seen: bool,
    /// Something is not as the last picture shows it.
    stale: bool,
    /// When the last picture was made, and how long the lights have moved in all, in seconds.
    drawn: Option<Instant>,
    time: f32,
}

impl<Id> Default for Stage<Id> {
    fn default() -> Self {
        let side = Side {
            area: None,
            sky: None,
            before: None,
            glow_before: 0.0,
        };
        Self {
            dress: None,
            motion: Motion::default(),
            width: 0.0,
            height: 0.0,
            sides: [side; 2],
            active: 0,
            turned: None,
            works: Vec::new(),
            rings: Vec::new(),
            dimmed: None,
            used: None,
            front: true,
            seen: true,
            stale: false,
            drawn: None,
            time: 0.0,
        }
    }
}

/// How far `since` has come on its way of `long`, from 0 to 1.
fn share(since: Instant, long: Duration, now: Instant) -> f32 {
    (now.saturating_duration_since(since).as_secs_f32() / long.as_secs_f32()).min(1.0)
}

/// The same, soft at both ends.
fn eased(share: f32) -> f32 {
    share * share * (3.0 - 2.0 * share)
}

fn between(from: f32, to: f32, share: f32) -> f32 {
    from + (to - from) * share
}

/// The light on its way from `from` to `to`.
fn moved(from: &Light, to: &Light, share: f32) -> Light {
    let mut color = from.color;
    for (channel, other) in color.iter_mut().zip(to.color) {
        *channel = between(*channel, other, share);
    }
    Light {
        x: between(from.x, to.x, share),
        y: between(from.y, to.y, share),
        reach_x: between(from.reach_x, to.reach_x, share),
        reach_y: between(from.reach_y, to.reach_y, share),
        color,
        power: between(from.power, to.power, share),
        phase: between(from.phase, to.phase, share),
    }
}

impl<Id: Copy + PartialEq> Stage<Id> {
    /// Whether the theme has light at all.
    #[must_use]
    pub fn lit(&self) -> bool {
        self.dress.is_some()
    }

    /// The theme shown, and how the light may move.
    pub fn dress(&mut self, tokens: &Tokens, motion: Motion) {
        let color = |rgba: Rgba| rgb(rgba);
        let dress = tokens.light.as_ref().map(|light| Dress {
            paints: Paints {
                ground: color(tokens.color.bg),
                glow: light.glow.map(color),
                stream: light.stream.map(color),
                glow_power: light.glow_power,
                wash: light.wash,
                curtains: light.curtains,
                beams: light.beams,
                sparks: light.motes > 0.0,
                radius: tokens.size.radius_large,
            },
            warning: color(tokens.color.warning),
            tokens: light.clone(),
        });
        if self.dress != dress || self.motion != motion {
            // The lights of another theme are not a way from those of this one.
            for side in &mut self.sides {
                side.before = None;
            }
            self.dress = dress;
            self.motion = motion;
            self.stale = true;
        }
        if self.dress.is_none() {
            // Nobody tells of the jobs' ends meanwhile. One that still runs comes back with its next
            // step.
            self.works.clear();
            self.rest();
        }
        if motion == Motion::Still {
            self.rest();
        }
    }

    /// Ends what moves where it was going.
    fn rest(&mut self) {
        for side in &mut self.sides {
            side.before = None;
        }
        self.turned = None;
        self.rings.clear();
        self.dimmed = None;
        self.works.retain(|work| work.ended.is_none());
    }

    /// Where the window's panes are; a pane that is not shown has no place.
    pub fn lay_out(&mut self, width: f32, height: f32, panes: [Option<Area>; 2]) {
        if (width, height) == (self.width, self.height)
            && panes == [self.sides[0].area, self.sides[1].area]
        {
            return;
        }
        (self.width, self.height) = (width, height);
        for (side, area) in self.sides.iter_mut().zip(panes) {
            side.area = area;
        }
        self.stale = true;
    }

    /// Which pane is the active one.
    pub fn turn_to(&mut self, active: usize, now: Instant) {
        let active = active.min(1);
        if active == self.active {
            return;
        }
        for at in 0..self.sides.len() {
            self.sides[at].glow_before = self.glow(at, now);
        }
        self.active = active;
        self.turned = (self.motion != Motion::Still).then_some(now);
        self.stale = true;
    }

    /// The light of the folder that `side` shows; none while it shows nothing that has one.
    pub fn show(&mut self, side: usize, sky: Option<Sky>, now: Instant) {
        let Some(shown) = self.sides.get(side).copied() else {
            return;
        };
        if shown.sky == sky {
            return;
        }
        // It starts from where the lights are, also when they were on their way elsewhere.
        let before = (self.motion != Motion::Still && self.dress.is_some()).then(|| Before {
            lights: self.lights(side, now),
            sky: shown.sky,
            since: now,
        });
        self.sides[side].before = before;
        self.sides[side].sky = sky;
        self.stale = true;
    }

    /// The job `id` runs, and brings something to the side `to`, from the side `from`, while they
    /// show its folders. To be told again as it goes on: the panes may come to show others.
    pub fn work(&mut self, id: Id, from: Option<usize>, to: Option<usize>, now: Instant) {
        let count = self.sides.len();
        let from = from.filter(|from| *from < count && Some(*from) != to);
        let Some(to) = to.filter(|to| *to < count) else {
            return self.work_stops(id, now);
        };
        let runs = |work: &&mut Work<Id>| work.id == id && work.ended.is_none();
        if let Some(work) = self.works.iter_mut().find(runs) {
            self.stale |= (work.from, work.to) != (from, to);
            (work.from, work.to) = (from, to);
            return;
        }
        self.works.push(Work {
            id,
            from,
            to,
            since: now,
            ended: None,
            done: None,
            shown: 0.0,
        });
        self.stale = true;
    }

    /// The job `id` waits, or its folders are not shown any more: its stream ends, without a sign.
    pub fn work_stops(&mut self, id: Id, now: Instant) {
        let still = self.motion == Motion::Still;
        let runs = |work: &&mut Work<Id>| work.id == id && work.ended.is_none();
        if let Some(work) = self.works.iter_mut().find(runs) {
            work.ended = Some(now);
            self.stale = true;
        }
        if still {
            self.works.retain(|work| work.ended.is_none());
        }
    }

    /// How much of the job `id` is done, from 0 to 1.
    pub fn progress(&mut self, id: Id, done: f32) {
        let still = self.motion == Motion::Still;
        let runs = |work: &&mut Work<Id>| work.id == id && work.ended.is_none();
        let Some(work) = self.works.iter_mut().find(runs) else {
            return;
        };
        let done = done.clamp(0.0, 1.0);
        // Without motion each picture is made for a step that can be seen.
        let step = if still { 0.02 } else { 0.0 };
        if work.done.is_none_or(|before| (done - before).abs() > step) {
            work.done = Some(done);
            self.stale = true;
        }
    }

    /// The job `id`, which the light may not know, ended.
    pub fn work_ended(&mut self, id: Id, end: End, now: Instant) {
        let runs = |work: &&mut Work<Id>| work.id == id && work.ended.is_none();
        let at = self.works.iter_mut().find(runs).map(|work| {
            if end == End::Done {
                work.done = work.done.map(|_| 1.0);
            }
            work.to
        });
        self.work_stops(id, now);
        if self.motion == Motion::Still {
            return;
        }
        self.stale |= end != End::Nothing;
        let Some(dress) = &self.dress else {
            return;
        };
        let (color, inward) = match end {
            End::Nothing => return,
            End::Done => (dress.paints.stream[0], false),
            End::Failed => (dress.warning, false),
            End::Undone => (dress.paints.stream[1], true),
            End::Emptied => {
                self.dimmed = Some(now);
                (dress.paints.stream[1], true)
            }
        };
        let side = self.sides[at.unwrap_or(self.active)];
        let whole = Area {
            x: 0.0,
            y: 0.0,
            width: self.width,
            height: self.height,
        };
        // Many small jobs in a row are one ring, or two, not a rain of them.
        self.rings.truncate(2);
        self.rings.push(Ring {
            at: side.area.unwrap_or(whole).middle(),
            since: now,
            color,
            inward,
        });
    }

    /// The window was used: a key, a click, a folder that opened.
    pub fn used(&mut self, now: Instant) {
        self.used = Some(now);
    }

    /// Whether the window is the one in front.
    pub fn in_front(&mut self, front: bool, now: Instant) {
        self.front = front;
        if front {
            self.used(now);
        }
    }

    /// Whether the window can be seen at all: not while it is hidden or minimized.
    pub fn seen(&mut self, seen: bool) {
        if seen && !self.seen {
            self.stale = true;
        }
        self.seen = seen;
    }

    /// The lights of `side` at `now`.
    fn lights(&self, side: usize, now: Instant) -> [Light; LIGHTS] {
        let shown = &self.sides[side];
        let mut lights = match (&self.dress, &shown.sky) {
            (Some(dress), Some(sky)) => sky.lights(&dress.tokens),
            _ => [Light::default(); LIGHTS],
        };
        if let Some(before) = &shown.before {
            let way = eased(share(before.since, FADE, now));
            for (light, before) in lights.iter_mut().zip(&before.lights) {
                *light = moved(before, light, way);
            }
        }
        lights
    }

    /// The small lights of `side` at `now`: those of the folder before go out as its own come.
    fn motes(&self, side: usize, now: Instant) -> Vec<Mote> {
        let Some(dress) = &self.dress else {
            return Vec::new();
        };
        let shown = &self.sides[side];
        let of = |sky: Option<Sky>, share: f32| {
            let mut motes = sky.map_or_else(Vec::new, |sky| sky.motes(&dress.tokens));
            for mote in &mut motes {
                mote.power *= share;
            }
            motes
        };
        let Some(before) = &shown.before else {
            return of(shown.sky, 1.0);
        };
        let way = eased(share(before.since, FADE, now));
        let mut motes = of(before.sky, 1.0 - way);
        motes.extend(of(shown.sky, way));
        motes
    }

    /// How much `side` has of the active pane's glow at `now`.
    fn glow(&self, side: usize, now: Instant) -> f32 {
        let goal = if side == self.active { 1.0 } else { 0.0 };
        self.turned.map_or(goal, |since| {
            between(
                self.sides[side].glow_before,
                goal,
                eased(share(since, TURN, now)),
            )
        })
    }

    /// How much light there is at `now`, after the trash was emptied.
    fn brightness(&self, now: Instant) -> f32 {
        self.dimmed.map_or(1.0, |since| {
            let way = share(since, DIM, now);
            let away = eased((way / 0.25).min(1.0)) * (1.0 - eased(((way - 0.4) / 0.6).max(0.0)));
            1.0 - 0.9 * away
        })
    }

    /// Forgets what is over, and tells how soon the next picture is due, if anything moves.
    fn pace(&mut self, now: Instant) -> Option<Duration> {
        for side in &mut self.sides {
            side.before = side
                .before
                .filter(|before| share(before.since, FADE, now) < 1.0);
        }
        self.turned = self.turned.filter(|since| share(*since, TURN, now) < 1.0);
        self.dimmed = self.dimmed.filter(|since| share(*since, DIM, now) < 1.0);
        self.rings.retain(|ring| share(ring.since, RING, now) < 1.0);
        self.works.retain(|work| {
            work.ended.is_none_or(|ended| {
                ended.saturating_duration_since(work.since) > PATIENCE
                    && share(ended, SWELL, now) < 1.0
            })
        });
        if self.motion == Motion::Still {
            return None;
        }
        let quick = self.sides.iter().any(|side| side.before.is_some())
            || self.turned.is_some()
            || self.dimmed.is_some()
            || !self.rings.is_empty();
        let sways = self.motion == Motion::Flowing
            && self.front
            && self
                .used
                .is_some_and(|used| now.saturating_duration_since(used) < AWAKE);
        let ebbs = self.works.iter().any(|work| work.ended.is_some());
        if quick {
            Some(QUICK)
        } else if ebbs || self.front && !self.works.is_empty() {
            Some(STREAM)
        } else if !self.works.is_empty() {
            Some(BEHIND)
        } else {
            sways.then_some(SWAY)
        }
    }

    /// The picture due at `now`, and how long until the one after it. None while the last picture
    /// still tells all, or nobody sees it.
    pub fn next(&mut self, now: Instant) -> Option<(Scene, Option<Duration>)> {
        let dress = self.dress.clone()?;
        if !self.seen || self.width < 1.0 || self.height < 1.0 {
            self.drawn = None;
            return None;
        }
        // What just ended has one more picture, without it.
        let moved = self.drawn.is_some();
        let pace = self.pace(now);
        if !self.stale && pace.is_none() && !moved {
            return None;
        }
        // The clock of the light stands while it does not move, so nothing jumps as it goes on.
        let past = self.drawn.map_or(0.0, |drawn| {
            now.saturating_duration_since(drawn).as_secs_f32().min(0.12)
        });
        if pace.is_some() {
            self.time += past;
        }
        for work in &mut self.works {
            let soft = if self.motion == Motion::Still {
                1.0
            } else {
                1.0 - (-past / 0.25).exp()
            };
            work.shown = between(work.shown, work.done.unwrap_or(0.0), soft);
        }
        self.stale = false;
        self.drawn = pace.map(|_| now);
        Some((self.scene(&dress, now), pace))
    }

    fn scene(&self, dress: &Dress, now: Instant) -> Scene {
        let brightness = self.brightness(now);
        let panes = (0..self.sides.len()).filter_map(|side| {
            let mut lights = self.lights(side, now);
            for light in &mut lights {
                light.power *= brightness;
            }
            let mut motes = self.motes(side, now);
            for mote in &mut motes {
                mote.power *= brightness;
            }
            Some(PaneLight {
                area: self.sides[side].area?,
                lights,
                motes,
                active: self.glow(side, now),
            })
        });
        let still = self.motion == Motion::Still;
        let flow = self.works.iter().rev().find_map(|work| {
            let ran = now.saturating_duration_since(work.since);
            let come = if still {
                1.0
            } else {
                eased((ran.saturating_sub(PATIENCE).as_secs_f32() / SWELL.as_secs_f32()).min(1.0))
            };
            let gone = work
                .ended
                .map_or(0.0, |ended| eased(share(ended, SWELL, now)));
            Some(Flow {
                from: work.from.and_then(|from| self.sides[from].area),
                to: self.sides[work.to].area?,
                strength: come * (1.0 - gone),
                done: work.done.map(|_| work.shown),
            })
        });
        let ripples = self.rings.iter().map(|ring| {
            let age = share(ring.since, RING, now);
            Ripple {
                at: ring.at,
                age: if ring.inward { 1.0 - age } else { age },
                color: ring.color,
            }
        });
        Scene {
            width: self.width,
            height: self.height,
            paints: dress.paints,
            panes: panes.collect(),
            flow,
            ripples: ripples.collect(),
            time: self.time,
        }
    }
}

#[cfg(test)]
mod tests;
