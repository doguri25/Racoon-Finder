//! Where the window of a document is: beside the screens, where nobody sees it, and nearest to one as
//! fine as the app's. Windows gives a window that is on no screen the scale of the nearest one.

use super::Size;

/// How far the window is from every screen.
const APART: i32 = 200;

/// The edges of a screen or of a window: `left` and `top` are in it, `right` and `bottom` are not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Area {
    /// The square of how far `other` is from it.
    fn distance(self, other: Area) -> i64 {
        let gap = |end: i32, start: i32| i64::from(start.saturating_sub(end).max(0));
        let across = gap(self.right, other.left).max(gap(other.right, self.left));
        let down = gap(self.bottom, other.top).max(gap(other.bottom, self.top));
        across * across + down * down
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Screen {
    pub area: Area,
    /// How many of its pixels make an inch.
    pub dpi: u16,
}

/// The left upper corner of a window of `size` beside `screens`.
pub(super) fn place(screens: &[Screen], size: Size) -> (i32, i32) {
    let areas = || screens.iter().map(|screen| screen.area);
    let all = Area {
        left: areas().map(|area| area.left).min().unwrap_or(0),
        top: areas().map(|area| area.top).min().unwrap_or(0),
        right: areas().map(|area| area.right).max().unwrap_or(0),
        bottom: areas().map(|area| area.bottom).max().unwrap_or(0),
    };
    let (width, height) = (i32::from(size.width()), i32::from(size.height()));
    let is_right = |&(left, top): &(i32, i32)| {
        let window = Area {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        let far = |screen: &Screen| screen.area.distance(window);
        let nearest = screens.iter().map(far).min();
        // All of the nearest: which one Windows takes of two is not known.
        let mut nearest = screens.iter().filter(|screen| Some(far(screen)) == nearest);
        nearest.all(|screen| screen.dpi == size.dpi())
    };
    let as_fine = screens.iter().filter(|screen| screen.dpi == size.dpi());
    let mut beside = as_fine.flat_map(|Screen { area, .. }| {
        [
            (all.right + APART, area.top),
            (area.left, all.bottom + APART),
            (all.left - APART - width, area.top),
            (area.left, all.top - APART - height),
        ]
    });
    beside
        .find(is_right)
        .unwrap_or((all.right + APART, all.top))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(left: i32, top: i32, width: i32, height: i32, dpi: u16) -> Screen {
        Screen {
            area: Area {
                left,
                top,
                right: left + width,
                bottom: top + height,
            },
            dpi,
        }
    }

    #[test]
    fn the_window_is_beside_a_screen_as_fine_as_the_app_s() {
        let size = Size::of(600, 800);
        let laptop = screen(0, 0, 2880, 1800, 144);
        let right = screen(2880, 0, 1920, 1080, 96);
        let left = screen(-1920, 400, 1920, 1080, 96);
        // Right of the last screen, when that one is as fine.
        assert_eq!(place(&[laptop, right], size.at(1.0)), (5000, 0));
        // Else below, or on the other side.
        assert_eq!(place(&[laptop, right], size.at(1.5)), (0, 2000));
        assert_eq!(place(&[left, laptop], size.at(1.5)), (3080, 0));
        assert_eq!(place(&[left, laptop], size.at(1.0)), (-1920, 2000));
        // Between two others, there is still below.
        assert_eq!(
            place(&[left, laptop, right], size.at(1.5)),
            (0, 2000),
            "it is the lowest"
        );
    }

    #[test]
    fn no_screen_shows_it_whatever_the_screens_are() {
        let size = Size::of(600, 800);
        assert_eq!(place(&[], size), (200, 0));
        let one = screen(0, 0, 1920, 1080, 96);
        // None is as fine: the app is on one that Windows draws larger or smaller for it.
        assert_eq!(place(&[one], size.at(2.0)), (2120, 0));
        // Two that are as near and not as fine as one another.
        let other = screen(0, 0, 1920, 1080, 144);
        assert_eq!(place(&[one, other], size.at(1.0)), (2120, 0));
    }
}
