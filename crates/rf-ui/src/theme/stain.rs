//! How much of a label's color lies behind a name (META-01; `Theme.stain` of the screens): the app's to say
//! and not the theme's, so that the names read in a theme that the user made too.

use super::{LightTokens, Rgba, Tokens, contrast};
use crate::stickers::Label;

/// WCAG's least contrast for a text.
const READS: f64 = 4.5;
/// How much of `panel` a dark theme of light has under the color of a label: without it the brightest of its
/// light would leave next to nothing of that color to a name that is to be read.
const VEIL: f32 = 0.4;

/// The color of `label`, as the screens have it (`Theme.label-color`).
pub fn label_color(label: Label) -> Rgba {
    match label {
        Label::Red => Rgba::rgb(0xFF, 0x3B, 0x30),
        Label::Orange => Rgba::rgb(0xFF, 0x95, 0x00),
        Label::Yellow => Rgba::rgb(0xFF, 0xCC, 0x00),
        Label::Green => Rgba::rgb(0x34, 0xC7, 0x59),
        Label::Blue => Rgba::rgb(0x0A, 0x84, 0xFF),
        Label::Purple => Rgba::rgb(0xAF, 0x52, 0xDE),
        Label::Gray => Rgba::rgb(0x8E, 0x8E, 0x93),
    }
}

/// How much of `panel` lies between the color of a label and the light under it (`Theme.stain-veil`), from 0
/// to 1.
pub fn stain_veil(tokens: &Tokens) -> f32 {
    if tokens.dark && tokens.light.is_some() {
        VEIL
    } else {
        0.0
    }
}

/// How much of a label's color lies behind a name, from 0 to 1: as much as leaves each name readable (WCAG's
/// least contrast) with each of the seven, over all that a row can lie on, and where the color fades out. 0
/// in a theme with marks, which tells the labels by their numbers.
pub fn stain_strength(tokens: &Tokens) -> f32 {
    if tokens.marks {
        return 0.0;
    }
    let most: u8 = match (tokens.dark, &tokens.light) {
        (false, _) => 28,
        (true, None) => 32,
        (true, Some(_)) => 20,
    };
    strongest(
        tokens.color.text,
        &Label::ALL.map(label_color),
        &grounds(tokens),
        most,
    )
}

/// How much of each of `colors` may lie over each of `grounds`, from 0 to 1, for `text` to be readable on
/// all of it: `most` percent and no more.
pub(super) fn strongest(text: Rgba, colors: &[Rgba], grounds: &[Rgba], most: u8) -> f32 {
    let share = |percent: u8| f32::from(percent) / 100.0;
    let reads = |percent: &u8| {
        colors.iter().all(|color| {
            let over = |ground: &Rgba| color.over(*ground, share(*percent));
            let mut grounds = grounds.iter();
            grounds.all(|ground| contrast(text, over(ground)) >= READS)
        })
    };
    let strong = (0..=most).step_by(2).take_while(reads).last();
    strong.map_or(0.0, share)
}

/// What the color of a label lies on: the pane, and the ground of the row under the pointer, under the veil.
fn grounds(tokens: &Tokens) -> Vec<Rgba> {
    let color = &tokens.color;
    let mut grounds = match &tokens.light {
        None => vec![color.panel],
        Some(light) => glass(tokens, light),
    };
    let share = f32::from(color.raised.alpha) / 255.0;
    for at in 0..grounds.len() {
        grounds.push(color.raised.over(grounds[at], share));
    }
    let veil = stain_veil(tokens);
    let veiled = grounds.iter().map(|ground| color.panel.over(*ground, veil));
    veiled.collect()
}

/// The glass of a pane over each color of the light, as full as it cannot be, and over none of it, with and
/// without the large number on it. A test holds the pictures themselves to what follows from it
/// (`names_are_readable_on_every_stain`).
fn glass(tokens: &Tokens, light: &LightTokens) -> Vec<Rgba> {
    let color = &tokens.color;
    let kinds = crate::light::hue::Hue::ALL.map(|hue| light.of(hue));
    let lights = kinds.into_iter().chain(light.glow).chain(light.stream);
    let mut grounds = Vec::new();
    for under in lights.chain([color.bg]) {
        for share in [light.pane, light.pane_active] {
            let glass = color.panel.over(under, share);
            grounds.extend([glass, color.text.over(glass, light.number)]);
        }
    }
    grounds
}
