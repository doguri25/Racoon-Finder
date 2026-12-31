//! Colors measured by something else than sRGB, turned into it.
//!
//! Most programs that show a picture, this app among them, take its numbers for sRGB. A photo of a phone
//! is often measured by a wider space, and looks dull there, and one for a printer says how much there is
//! of each ink. So what is made here is in sRGB, which looks right everywhere, and says nothing of a
//! profile.

use std::sync::Arc;

use moxcms::{
    ColorProfile, DataColorSpace, Layout, Transform8BitExecutor as Transform, TransformOptions,
};
use rf_preview::{Pixels, Profile, guarded};

/// The largest ICC profile that is read.
const LARGEST: usize = 4 * 1024 * 1024;

/// How the colors that `profile` measures become those of sRGB; `None` when they are those already, or
/// as good as those, and when it is no profile of red, green and blue.
pub(crate) fn to_srgb(profile: &Profile) -> Option<Arc<Transform>> {
    let from = match profile {
        Profile::Icc(bytes) => icc(bytes)?,
        Profile::DisplayP3 => ColorProfile::new_display_p3(),
    };
    if from.color_space != DataColorSpace::Rgb {
        return None;
    }
    let transform = into_srgb(&from)?;
    (!is_plain(&transform)?).then_some(transform)
}

/// How the four inks of the ICC profile `bytes` look in sRGB; `None` when it is no profile of these.
pub(crate) fn of_inks(bytes: &[u8]) -> Option<Arc<Transform>> {
    let from = guarded(|| icc(bytes)).flatten()?;
    if from.color_space != DataColorSpace::Cmyk {
        return None;
    }
    guarded(|| into_srgb(&from)).flatten()
}

fn icc(bytes: &[u8]) -> Option<ColorProfile> {
    let bytes = (bytes.len() <= LARGEST).then_some(bytes)?;
    ColorProfile::new_from_slice(bytes).ok()
}

/// How the colors of `from`, four numbers each, become those of sRGB.
fn into_srgb(from: &ColorProfile) -> Option<Arc<Transform>> {
    let srgb = ColorProfile::new_srgb();
    let options = TransformOptions::default();
    let transform = from.create_transform_8bit(Layout::Rgba, &srgb, Layout::Rgba, options);
    transform.ok()
}

/// Whether `transform` leaves colors from all over as they are, but for what is rounded.
fn is_plain(transform: &Arc<Transform>) -> Option<bool> {
    const STEPS: [u8; 6] = [0, 51, 102, 153, 204, 255];
    let colors: Vec<u8> = STEPS
        .iter()
        .flat_map(|red| STEPS.iter().map(move |green| (red, green)))
        .flat_map(|(red, green)| STEPS.iter().map(move |blue| [*red, *green, *blue, 255]))
        .flatten()
        .collect();
    let mut turned = vec![0; colors.len()];
    transform.transform(&colors, &mut turned).ok()?;
    let mut pairs = colors.iter().zip(&turned);
    Some(pairs.all(|(before, after)| before.abs_diff(*after) <= 2))
}

/// Turns the colors of `pixels` as `transform` says.
pub(crate) fn turn(pixels: &mut Pixels, transform: &Arc<Transform>) {
    let row = pixels.width as usize * 4;
    let mut before = vec![0; row];
    for row in pixels.rgba.chunks_exact_mut(row.max(1)) {
        before.copy_from_slice(row);
        if transform.transform(&before, row).is_err() {
            // It is the same for each row: none of them is turned then.
            return;
        }
        // How much a pixel covers is no color.
        for (after, before) in row.iter_mut().zip(&before).skip(3).step_by(4) {
            *after = *before;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icc(profile: &ColorProfile) -> Profile {
        Profile::Icc(profile.encode().expect("a profile"))
    }

    #[test]
    fn a_wide_color_is_turned_and_others_stay() {
        let wide = ColorProfile::new_display_p3();
        for profile in [Profile::DisplayP3, icc(&wide)] {
            let transform = to_srgb(&profile).expect("it is another space");
            let mut pixels = Pixels {
                width: 3,
                height: 1,
                rgba: vec![234, 51, 35, 255, 128, 128, 128, 7, 0, 255, 0, 0],
            };
            turn(&mut pixels, &transform);
            let near = |at: usize, wanted: [u8; 4]| {
                let found = &pixels.rgba[at * 4..][..4];
                found.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 2)
            };
            assert!(near(0, [255, 0, 0, 255]), "{:?}", pixels.rgba);
            assert!(near(1, [128, 128, 128, 7]), "{:?}", pixels.rgba);
            assert_eq!(pixels.rgba[11], 0);
        }
    }

    #[test]
    fn what_is_no_other_space_is_none() {
        assert!(to_srgb(&icc(&ColorProfile::new_srgb())).is_none());
        assert!(to_srgb(&Profile::Icc(Vec::new())).is_none());
        assert!(to_srgb(&Profile::Icc(vec![7; 1000])).is_none());
        assert!(to_srgb(&Profile::Icc(vec![0; LARGEST + 1])).is_none());
        let gray = ColorProfile::new_gray_with_gamma(2.2);
        assert!(to_srgb(&icc(&gray)).is_none());
    }
}
