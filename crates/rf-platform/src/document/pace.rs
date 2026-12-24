//! When the window of a document is looked at, and which of its pictures are worth telling: nobody
//! says when the program that draws there has drawn.

use std::time::{Duration, Instant};

use crate::thumbs::Thumb;

/// How long after a look the next one is, while something changes.
const SOON: Duration = Duration::from_millis(100);
/// The same once nothing has changed for a few looks, and for many.
const LATER: Duration = Duration::from_millis(500);
const SELDOM: Duration = Duration::from_secs(2);
/// After how many looks that saw the same it is looked at less often, and seldom.
const FEW: u32 = 3;
const MANY: u32 = 60;
/// How long a picture of one color is taken for a window in which nothing is drawn yet.
const BLANK: Duration = Duration::from_secs(2);

/// The looks at one document.
pub(super) struct Pace {
    /// Until when a picture of one color is not told.
    blank_until: Instant,
    next: Instant,
    /// How many looks in a row saw what the one before them saw.
    same: u32,
    told: Option<Thumb>,
}

impl Pace {
    pub(super) fn new(now: Instant) -> Pace {
        Pace {
            blank_until: now + BLANK,
            next: now + SOON,
            same: 0,
            told: None,
        }
    }

    /// How long until the next look.
    pub(super) fn wait(&self, now: Instant) -> Duration {
        self.next.saturating_duration_since(now)
    }

    /// The document was turned: what changes shows soon.
    pub(super) fn turned(&mut self, now: Instant) {
        self.same = 0;
        self.next = self.next.min(now + SOON / 3);
    }

    /// The window has another size, and may be drawn anew.
    pub(super) fn resized(&mut self, now: Instant) {
        self.turned(now);
        self.blank_until = now + BLANK;
    }

    /// A look at `now` saw nothing at all.
    #[cfg(windows)]
    pub(super) fn missed(&mut self, now: Instant) {
        self.next = now + LATER;
    }

    /// What a look at `now` saw: the picture, when it is to be told.
    pub(super) fn saw(&mut self, picture: Thumb, now: Instant) -> Option<&Thumb> {
        let is_new = self.told.as_ref() != Some(&picture);
        self.same = if is_new {
            0
        } else {
            self.same.saturating_add(1)
        };
        let after = match self.same {
            0..FEW => SOON,
            FEW..MANY => LATER,
            _ => SELDOM,
        };
        self.next = now + after;
        if !is_new || (now < self.blank_until && is_blank(&picture)) {
            return None;
        }
        self.told = Some(picture);
        self.told.as_ref()
    }

    /// Whether something was told, and `picture` shows nothing any more: the program that draws may
    /// be gone.
    pub(super) fn is_wiped(&self, picture: &Thumb) -> bool {
        self.told.as_ref().is_some_and(|told| !is_blank(told)) && is_blank(picture)
    }
}

/// Whether every pixel has the color of the first.
fn is_blank(picture: &Thumb) -> bool {
    let pixels = picture.rgba.as_chunks::<4>().0;
    pixels
        .split_first()
        .is_none_or(|(first, others)| others.iter().all(|pixel| pixel == first))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(pixels: &[u8]) -> Thumb {
        Thumb {
            width: u32::try_from(pixels.len()).expect("few pixels"),
            height: 1,
            rgba: pixels.iter().flat_map(|shade| [*shade; 4]).collect(),
        }
    }

    #[test]
    fn only_what_is_new_is_told_and_nothing_drawn_yet_is_waited_for() {
        let begun = Instant::now();
        let at = |ms: u64| begun + Duration::from_millis(ms);
        let mut pace = Pace::new(begun);
        assert_eq!(pace.wait(begun), SOON);
        assert_eq!(pace.saw(picture(&[255, 255]), at(100)), None);
        let page = picture(&[255, 0]);
        assert_eq!(pace.saw(page.clone(), at(200)), Some(&page));
        assert_eq!(pace.saw(page.clone(), at(300)), None);
        // One that is white all over is one all the same, once it had its time.
        let mut pace = Pace::new(begun);
        let white = picture(&[255, 255]);
        assert_eq!(pace.saw(white.clone(), at(1900)), None);
        assert_eq!(pace.saw(white.clone(), at(2000)), Some(&white));
        assert_eq!(pace.saw(white, at(2100)), None);
    }

    #[test]
    fn it_is_looked_at_less_often_while_nothing_changes() {
        let mut now = Instant::now();
        let mut pace = Pace::new(now);
        let page = picture(&[255, 0]);
        let mut looks = Vec::new();
        for _ in 0..70 {
            now += pace.wait(now);
            pace.saw(page.clone(), now);
            looks.push(pace.wait(now));
        }
        assert_eq!(looks[..4], [SOON, SOON, SOON, LATER]);
        assert_eq!(looks[59..61], [LATER, SELDOM]);
        // It is turned: the change is looked for at once, and then as at first.
        pace.turned(now);
        assert!(pace.wait(now) < SOON);
        now += pace.wait(now);
        let next = picture(&[0, 255]);
        assert_eq!(pace.saw(next.clone(), now), Some(&next));
        assert_eq!(pace.wait(now), SOON);
    }

    #[test]
    fn a_new_size_waits_for_what_is_drawn_in_it() {
        let begun = Instant::now();
        let mut pace = Pace::new(begun);
        let page = picture(&[255, 0]);
        let later = begun + Duration::from_secs(60);
        assert!(!pace.is_wiped(&picture(&[255, 255])));
        assert!(pace.saw(page, later).is_some());
        pace.resized(later);
        let wider = picture(&[255, 255, 255]);
        assert!(pace.is_wiped(&wider));
        assert_eq!(pace.saw(wider.clone(), later), None);
        assert!(pace.saw(wider, later + BLANK).is_some());
    }
}
