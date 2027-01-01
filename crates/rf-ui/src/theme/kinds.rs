//! The colors of the kinds in the window that shows what takes the room of a disk (`Theme.kinds` of the
//! screens, in the order of [`Hue::ALL`]), and how much of them its tiles have (`Theme.kind-strength`): the
//! app's to say and not the theme's, as of the labels ([`super::stain_strength`]), so that the names on the
//! tiles read in a theme that the user made too.

use super::stain::{label_color, strongest};
use super::{Rgba, Tokens};
use crate::light::hue::Hue;
use crate::stickers::Label;

/// How much of its color a tile has at the most, in percent: more hides what is written on it behind the color,
/// however well that reads.
const MOST: u8 = 40;

/// The color of each kind: that of its light in a theme of light, else the seven of the labels and `muted`.
pub fn kind_colors(tokens: &Tokens) -> [Rgba; Hue::ALL.len()] {
    Hue::ALL.map(|hue| match (&tokens.light, hue) {
        (Some(light), hue) => light.of(hue),
        (None, Hue::Folder) => tokens.color.muted,
        (None, Hue::Picture) => label_color(Label::Green),
        (None, Hue::Video) => label_color(Label::Red),
        (None, Hue::Sound) => label_color(Label::Orange),
        (None, Hue::Document) => label_color(Label::Blue),
        (None, Hue::Code) => label_color(Label::Purple),
        (None, Hue::Archive) => label_color(Label::Yellow),
        (None, Hue::Other) => label_color(Label::Gray),
    })
}

/// How much of the color of a kind a tile has, from 0 to 1: as much as leaves its text readable with each of
/// them, the tile under the pointer too. 0 in a theme with marks, where a tile is its border and its text.
pub fn kind_strength(tokens: &Tokens) -> f32 {
    if tokens.marks {
        return 0.0;
    }
    let color = &tokens.color;
    let share = f32::from(color.raised.alpha) / 255.0;
    let grounds = [color.panel, color.raised.over(color.panel, share)];
    strongest(color.text, &kind_colors(tokens), &grounds, MOST)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Builtin, contrast};

    /// What the text of a tile lies on in `tokens`, the lowest contrast first: with `strength` of each kind
    /// over the panel, and over that of the tile under the pointer.
    fn low(tokens: &Tokens, strength: f32) -> f64 {
        let color = &tokens.color;
        let raised = color
            .raised
            .over(color.panel, f32::from(color.raised.alpha) / 255.0);
        let grounds = [color.panel, raised];
        let kinds = kind_colors(tokens);
        let tiles = kinds.iter().flat_map(|kind| {
            let on = |ground: Rgba| contrast(color.text, kind.over(ground, strength));
            grounds.map(on)
        });
        tiles.fold(f64::MAX, f64::min)
    }

    #[test]
    fn the_tiles_are_readable() {
        for theme in Builtin::ALL {
            let tokens = theme.tokens();
            let strength = kind_strength(&tokens);
            let low = low(&tokens, strength);
            assert!(low >= 4.5, "{theme:?}: {low:.2} with {strength}");
            if theme == Builtin::HighContrast {
                assert!(strength <= 0.0, "a border and a text alone: {strength}");
            } else {
                assert!(strength >= 0.2, "{theme:?}: the kinds show: {strength}");
            }
        }
    }

    /// In a theme that the user made the text comes first: the kinds are as strong as it allows, and where
    /// it hardly reads on the panel itself they have borders alone.
    #[test]
    fn the_tiles_are_readable_in_a_theme_that_the_user_made() {
        let mut tokens = Builtin::Light.tokens();
        tokens.color.text = Rgba::rgb(0x5A, 0x5A, 0x5A);
        let strength = kind_strength(&tokens);
        assert!(strength < kind_strength(&Builtin::Light.tokens()));
        assert!(low(&tokens, strength) >= 4.5);
        tokens.color.text = Rgba::rgb(0x9A, 0x9A, 0x9A);
        assert!(kind_strength(&tokens) <= 0.0);
    }

    /// What is under the pointer may be seen through: what is behind the panel does not show then, which may
    /// be much lighter or darker than that (`ui_smoke` holds the tiles themselves to it).
    #[test]
    fn the_tiles_are_readable_under_a_pointer_that_is_seen_through() {
        let shades = |base: Builtin, [panel, bg, raised, text]: [Rgba; 4]| {
            let mut tokens = base.tokens();
            tokens.color.panel = panel;
            tokens.color.bg = bg;
            tokens.color.raised = raised;
            tokens.color.text = text;
            tokens
        };
        let veil = |shade: u8, alpha| Rgba {
            alpha,
            ..Rgba::rgb(shade, shade, shade)
        };
        let light = [
            Rgba::rgb(0xFF, 0xFF, 0xFF),
            Rgba::rgb(0xDD, 0xE0, 0xE6),
            veil(0x00, 0x0F),
            Rgba::rgb(0x3A, 0x40, 0x48),
        ];
        let dark = [
            Rgba::rgb(0x3A, 0x3F, 0x46),
            Rgba::rgb(0x55, 0x5B, 0x64),
            veil(0xFF, 0x14),
            Rgba::rgb(0xE6, 0xE8, 0xEB),
        ];
        for tokens in [shades(Builtin::Light, light), shades(Builtin::Dark, dark)] {
            let strength = kind_strength(&tokens);
            let low = low(&tokens, strength);
            assert!(low >= 4.5 && strength > 0.0, "{low:.2} with {strength}");
        }
    }

    /// Each kind has a color of its own, in every theme.
    #[test]
    fn no_two_kinds_look_the_same() {
        for theme in Builtin::ALL {
            let kinds = kind_colors(&theme.tokens());
            for (at, kind) in kinds.iter().enumerate() {
                assert!(!kinds[..at].contains(kind), "{theme:?}: {kind:?}");
            }
        }
    }
}
