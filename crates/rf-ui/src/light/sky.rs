//! The light of a folder: where its lights are and what colors they have.
//!
//! The path says where the lights are, so a folder has the same light whenever it is opened, and
//! no other folder has quite that one. What it holds says the colors and how large each light is,
//! and how much it holds how bright they are.

use std::path::Path;

use super::hue::Tally;
use super::paint::{LIGHTS, Light, Mote, Rgb};
use crate::theme::LightTokens;

/// What the light of a folder is made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sky {
    seed: u64,
    tally: Tally,
}

/// A number from the bytes of `path`, the same on every run and every system (FNV-1a).
fn seed_of(path: &Path) -> u64 {
    path.as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
        })
}

/// A share from 0 to 1 from the bits of `seed` at `shift`.
#[expect(clippy::cast_precision_loss, reason = "sixteen bits fit")]
fn share_of(seed: u64, shift: u32) -> f32 {
    ((seed >> shift) & 0xffff) as f32 / 65_536.0
}

impl Sky {
    /// The light of the folder at `path` that holds `tally`.
    #[must_use]
    pub fn of(path: &Path, tally: Tally) -> Sky {
        // A second round spreads what little differs between two sibling names.
        Sky {
            seed: spread(seed_of(path)),
            tally,
        }
    }

    /// Its lights in the colors of a theme.
    #[must_use]
    pub fn lights(&self, theme: &LightTokens) -> [Light; LIGHTS] {
        let mut lights = [Light::default(); LIGHTS];
        let all = self.tally.all();
        // The most common kind has two lights: one color leads.
        let ranked = self.tally.ranked();
        let kinds = ranked.first().into_iter().chain(&ranked);
        let (start_x, start_y) = (share_of(self.seed, 0), share_of(self.seed, 16));
        let bright = 0.62 + 0.38 * soft_count(all);
        for (at, (light, (hue, count))) in lights.iter_mut().zip(kinds).enumerate() {
            let step = STEPS[at];
            let size = part(*count, all).sqrt();
            *light = Light {
                // Each next place is far from those before it, wherever the first is.
                x: (start_x + step * 0.754_877_7).fract() * 1.06 - 0.03,
                y: (start_y + step * 0.569_840_3).fract() * 1.06 - 0.03,
                reach_x: 0.30 + 0.42 * size,
                reach_y: 0.20 + 0.30 * size,
                color: shade(rgb(theme.of(*hue)), theme, at),
                power: theme.power * bright * (0.5 + 0.5 * size),
                phase: share_of(self.seed, 32 + 4 * SHIFTS[at]),
            };
        }
        if all == 0 {
            // An empty folder is nearly dark, but not dead.
            lights[0] = Light {
                x: start_x,
                y: start_y,
                reach_x: 0.6,
                reach_y: 0.4,
                color: rgb(theme.folder),
                power: 0.22 * theme.power,
                phase: share_of(self.seed, 32),
            };
        }
        lights
    }

    /// Its small lights: one for each item, in the color of its kind, in a folder of up to
    /// [`EACH`] items; more of them, but not as many as items, in a fuller one. None in a theme
    /// without them.
    #[must_use]
    pub fn motes(&self, theme: &LightTokens) -> Vec<Mote> {
        if theme.motes <= 0.0 {
            return Vec::new();
        }
        let all = self.tally.all();
        let ranked = self.tally.ranked();
        let count = motes_of(all);
        let mote = |number: u32| {
            // Which item it stands for: they are taken in even steps through the kinds.
            let item = number * (all / count) + number * (all % count) / count;
            let mut before = 0;
            let kind = ranked.iter().find(|(_, held)| {
                before += held;
                item < before
            });
            let seed = spread(
                self.seed
                    .wrapping_add(u64::from(number).wrapping_mul(0x9e37_79b9_7f4a_7c15)),
            );
            let own = share_of(seed, 32);
            Some(Mote {
                // Some lie past the edge of the pane, where no glass is over them.
                x: share_of(seed, 0) * 1.08 - 0.04,
                y: share_of(seed, 16) * 1.06 - 0.03,
                reach: 12.0 + 13.0 * own * own,
                color: rgb(theme.of(kind?.0)),
                power: theme.motes * (0.5 + 0.5 * share_of(seed, 48)),
                phase: own,
            })
        };
        (0..count).filter_map(mote).collect()
    }
}

/// Up to how many items each has a small light of its own.
const EACH: u32 = 40;
/// The most small lights a folder has.
const MOST: u32 = 130;

/// How many small lights a folder of `all` items has.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "held to a hundred or so"
)]
fn motes_of(all: u32) -> u32 {
    if all <= EACH {
        return all;
    }
    let more = 26.0 * (all as f32 / EACH as f32).log2();
    (EACH + more as u32).min(MOST).min(all)
}

/// `seed` with every bit of it told by all of them.
fn spread(seed: u64) -> u64 {
    let seed = (seed ^ (seed >> 29)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    seed ^ (seed >> 32)
}

/// The color of the light number `at` of a kind whose color is `color`: the second light of the
/// most common kind leans to one of the theme's glow, so that a folder of one kind is not one flat
/// color.
fn shade(mut color: Rgb, theme: &LightTokens, at: usize) -> Rgb {
    if at != 1 {
        return color;
    }
    // The nearest of the three would change little, and the farthest is its opposite: the two
    // would make gray.
    let far = |other: &Rgb| -> f32 {
        let off = other.iter().zip(color).map(|(a, b)| (a - b) * (a - b));
        off.sum()
    };
    let mut glow = theme.glow.map(rgb);
    glow.sort_by(|a, b| far(a).total_cmp(&far(b)));
    for (channel, other) in color.iter_mut().zip(glow[1]) {
        *channel += (other - *channel) * 0.5;
    }
    color
}

/// The numbers of the lights, as shares are counted.
const STEPS: [f32; LIGHTS] = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
const SHIFTS: [u32; LIGHTS] = [0, 1, 2, 3, 4, 5];

/// `count` of `all`.
#[expect(clippy::cast_precision_loss, reason = "a share needs no more")]
fn part(count: u32, all: u32) -> f32 {
    count as f32 / all.max(1) as f32
}

/// How full a folder feels: 0 for an empty one, 1 for one of two hundred items or more.
#[expect(clippy::cast_precision_loss, reason = "a feeling needs no more")]
fn soft_count(all: u32) -> f32 {
    ((all as f32 + 1.0).log10() / 200.0_f32.log10()).min(1.0)
}

/// A token's color as the painter mixes it.
#[must_use]
pub fn rgb(color: crate::theme::Rgba) -> Rgb {
    [color.red.into(), color.green.into(), color.blue.into()]
}
