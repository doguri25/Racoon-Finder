//! What the values mean that the systems give for motion and colors (see the module above): the
//! reading of them is each system's, and this is the same on all of them.

#![cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "each system reads values of its own; all are tested on every system"
    )
)]

/// Whether a Linux desktop asks for less motion, by either of its settings: `asked`, the portal's
/// own for it (`reduced-motion`: 1 for less, anything else for no wish), and `animates`, whether
/// GNOME plays its animations (`enable-animations`); `None` for one that is not there.
///
/// No wish in the first does not go before the second: GNOME 50 has a new switch for the first,
/// which its portal gives as 0 until the user finds it, while the animations that were turned off
/// before GNOME had it are off in the second alone.
pub fn wants_less_motion(asked: Option<u32>, animates: Option<bool>) -> bool {
    asked == Some(1) || animates == Some(false)
}

/// The red, green and blue of a color as Windows keeps the accent color: `0xAABBGGRR`.
pub fn rgb_of(abgr: u32) -> [u8; 3] {
    let [red, green, blue, _] = abgr.to_le_bytes();
    [red, green, blue]
}

/// `rgb` as Windows takes a color (a `COLORREF`): `0x00BBGGRR`.
pub fn colorref(rgb: [u8; 3]) -> u32 {
    let [red, green, blue] = rgb;
    u32::from_le_bytes([red, green, blue, 0])
}

/// The color of the channels `rgb`, each from 0 to 1. One outside of that says that there is no
/// color, which is how the portal of Linux tells it.
pub fn color_of(rgb: [f64; 3]) -> Option<[u8; 3]> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "from 0 to 255, as each channel is from 0 to 1"
    )]
    let byte = |channel: f64| (channel * 255.0).round() as u8;
    rgb.iter()
        .all(|channel| (0.0..=1.0).contains(channel))
        .then(|| rgb.map(byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn either_setting_can_ask_for_less_motion() {
        assert!(wants_less_motion(Some(1), None));
        assert!(wants_less_motion(Some(1), Some(true)));
        assert!(wants_less_motion(None, Some(false)));
        // No wish in the one does not take back what the other says.
        assert!(wants_less_motion(Some(0), Some(false)));
        assert!(!wants_less_motion(Some(0), Some(true)));
        assert!(!wants_less_motion(Some(0), None));
        assert!(!wants_less_motion(None, Some(true)));
        // A value of a later version of the portal is no wish.
        assert!(!wants_less_motion(Some(2), None));
        assert!(!wants_less_motion(None, None));
    }

    #[test]
    fn the_accent_color_of_windows_has_its_red_in_the_lowest_byte() {
        // The blue Windows comes with, #0078D4, as its registry has it.
        assert_eq!(rgb_of(0xFFD4_7800), [0x00, 0x78, 0xD4]);
        // How opaque it is does not matter.
        assert_eq!(rgb_of(0x0033_2211), [0x11, 0x22, 0x33]);
    }

    #[test]
    fn a_color_goes_to_windows_without_a_fourth_byte() {
        assert_eq!(colorref([0x11, 0x22, 0x33]), 0x0033_2211);
        // White is not `DWMWA_COLOR_DEFAULT`, which is all ones.
        assert_eq!(colorref([0xFF; 3]), 0x00FF_FFFF);
        for rgb in [[0, 0, 0], [1, 2, 3], [255, 128, 0]] {
            assert_eq!(rgb_of(colorref(rgb)), rgb);
        }
    }

    #[test]
    fn channels_outside_of_zero_to_one_are_no_color() {
        assert_eq!(color_of([0.0; 3]), Some([0; 3]));
        assert_eq!(color_of([1.0; 3]), Some([255; 3]));
        // The blue of GNOME, #3584E4.
        assert_eq!(
            color_of([0.207_843, 0.517_647, 0.894_118]),
            Some([0x35, 0x84, 0xE4])
        );
        for none in [-1.0, -0.001, 1.001, f64::NAN, f64::INFINITY] {
            assert_eq!(color_of([none, 0.5, 0.5]), None, "{none}");
            assert_eq!(color_of([0.5, 0.5, none]), None, "{none}");
        }
        assert_eq!(color_of([-1.0; 3]), None);
    }
}
