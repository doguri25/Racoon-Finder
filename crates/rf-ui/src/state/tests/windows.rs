//! The list of the app's windows (LAY-07): the order they were active in, and what closing one
//! leaves; and where a new window opens beside the one it came from.

use crate::state::windows::{CASCADE, CloseOutcome, WindowList, cascade};
use crate::state::{Placement, SavedPlace, Screen};

/// A screen of 1920×1080 at `x`, at scale 1.
fn screen(x: i32) -> Screen {
    Screen {
        x,
        y: 0,
        width: 1920,
        height: 1080,
        scale: 1.0,
    }
}

#[test]
fn a_window_that_opens_is_the_active_one_and_each_has_its_own_id() {
    let mut list = WindowList::default();
    assert!(list.is_empty());
    assert_eq!(list.active(), None);
    let a = list.open();
    let b = list.open();
    assert_ne!(a, b);
    assert_eq!(list.len(), 2);
    assert_eq!(list.active(), Some(b));
    assert_eq!(list.by_activity().collect::<Vec<_>>(), [b, a]);
    assert!(list.contains(a) && list.contains(b));
}

#[test]
fn the_list_keeps_the_order_the_windows_were_active_in() {
    let mut list = WindowList::default();
    let (a, b, c) = (list.open(), list.open(), list.open());
    assert_eq!(list.by_activity().collect::<Vec<_>>(), [c, b, a]);
    assert!(list.activate(a));
    assert_eq!(list.active(), Some(a));
    assert_eq!(list.by_activity().collect::<Vec<_>>(), [a, c, b]);
    // The active one again, and one that is not open, change nothing.
    assert!(!list.activate(a));
    let gone = {
        let mut other = WindowList::default();
        other.open();
        other.open();
        other.open();
        other.open()
    };
    assert!(!list.activate(gone));
    assert_eq!(list.by_activity().collect::<Vec<_>>(), [a, c, b]);
}

#[test]
fn closing_a_window_leaves_the_last_active_of_the_others_and_only_the_last_is_the_last() {
    let mut list = WindowList::default();
    let (a, b, c) = (list.open(), list.open(), list.open());
    list.activate(a);
    // Closing one that is not the active one leaves the active one active.
    assert_eq!(list.close(c), CloseOutcome::Others { next: a });
    assert_eq!(list.active(), Some(a));
    // Closing the active one makes the one active before it the next.
    assert_eq!(list.close(a), CloseOutcome::Others { next: b });
    assert_eq!(list.active(), Some(b));
    // Twice, or one never opened: nothing.
    assert_eq!(list.close(a), CloseOutcome::NotOpen);
    assert_eq!(list.len(), 1);
    // The last one.
    assert_eq!(list.close(b), CloseOutcome::Last);
    assert!(list.is_empty());
    assert_eq!(list.active(), None);
    // An id is never given again.
    let d = list.open();
    assert!(![a, b, c].contains(&d));
}

#[test]
fn a_new_window_opens_a_step_down_and_right_of_the_one_it_came_from() {
    let opener = SavedPlace {
        position: Some((100, 80)),
        size: Some((1000, 700)),
        maximized: false,
    };
    assert_eq!(
        cascade(opener, &[screen(0)]),
        Placement {
            position: Some((100 + 32, 80 + 32)),
            size: Some((1000, 700)),
            maximized: false,
        }
    );
    assert_eq!(CASCADE, 32);
    // At twice the scale the step is twice as many pixels of the screen.
    let sharp = Screen {
        scale: 2.0,
        width: 3840,
        height: 2160,
        ..screen(0)
    };
    assert_eq!(cascade(opener, &[sharp]).position, Some((164, 144)));
    // On the second screen, it stays there.
    let there = SavedPlace {
        position: Some((2000, 80)),
        ..opener
    };
    assert_eq!(
        cascade(there, &[screen(0), screen(1920)]).position,
        Some((2032, 112))
    );
}

#[test]
fn a_new_window_that_would_go_past_the_screen_starts_again_at_its_top_left() {
    // A step further would leave the window partly off the screen: it goes to the screen's
    // corner, a step in, rather than being pushed back against the edge each time.
    let opener = SavedPlace {
        position: Some((900, 300)),
        size: Some((1000, 700)),
        maximized: false,
    };
    assert_eq!(cascade(opener, &[screen(0)]).position, Some((32, 32)));
    let second = SavedPlace {
        position: Some((1920 + 900, 300)),
        ..opener
    };
    assert_eq!(
        cascade(second, &[screen(0), screen(1920)]).position,
        Some((1920 + 32, 32))
    );
}

#[test]
fn a_new_window_of_a_maximized_or_unplaced_one_opens_at_its_size_unmaximized() {
    // A maximized window keeps its own place and size, to which a new one is a step away.
    let maximized = SavedPlace {
        position: Some((100, 80)),
        size: Some((1000, 700)),
        maximized: true,
    };
    let placed = cascade(maximized, &[screen(0)]);
    assert_eq!(placed.position, Some((132, 112)));
    assert!(!placed.maximized);
    // Where the system does not tell the place (Wayland), the system places the new one.
    let unplaced = SavedPlace {
        position: None,
        size: Some((1000, 700)),
        maximized: false,
    };
    assert_eq!(
        cascade(unplaced, &[screen(0)]),
        Placement {
            position: None,
            size: Some((1000, 700)),
            maximized: false,
        }
    );
    // Without a screen, a step from where it was.
    assert_eq!(cascade(maximized, &[]).position, Some((132, 112)));
}
