//! What the photo viewer shows (`state/photo.rs`).

use rf_core::VPath;
use rf_preview::Facts;

use crate::state::photo::{
    Held, LARGEST_ZOOM, Loaded, NoPhoto, Photos, Pixels, Placed, SMALLEST_ZOOM, Step, View,
};

fn photos(count: usize, at: usize) -> Photos {
    let folder = std::env::temp_dir();
    let list = (0..count)
        .map(|n| VPath::local(folder.join(format!("{n}.jpg"))).unwrap())
        .collect();
    Photos::new(list, at).unwrap()
}

/// A view of a photo in a room of 800 × 600 on a screen with a scale of 1.
fn view(width: u32, height: u32) -> View {
    let mut view = View::default();
    view.room(800.0, 600.0, 1.0);
    view.show(width, height);
    view
}

fn near(one: f64, other: f64) -> bool {
    (one - other).abs() < 1e-6
}

/// Which point of the photo, in its own pixels, is at `x`, `y` of the room (not turned).
fn under(view: &View, x: f64, y: f64) -> (f64, f64) {
    let placed = view.placed();
    ((x - placed.x) / view.zoom(), (y - placed.y) / view.zoom())
}

#[test]
fn the_keys_go_through_the_list_and_stop_at_its_ends() {
    let mut photos = photos(3, 1);
    assert_eq!((photos.at(), photos.count()), (1, 3));
    assert!(photos.go(Step::Next));
    assert!(!photos.go(Step::Next));
    assert_eq!(photos.at(), 2);
    assert!(
        photos
            .path()
            .file_name()
            .is_some_and(|name| name == "2.jpg")
    );
    assert!(photos.go(Step::First));
    assert!(!photos.go(Step::First));
    assert!(!photos.go(Step::Previous));
    assert!(photos.go(Step::Last));
    assert!(!photos.go(Step::Last));
    assert_eq!(photos.at(), 2);
    // A slideshow begins again.
    assert_eq!(photos.after(), 0);
    assert!(photos.go_round());
    assert_eq!(photos.at(), 0);
}

#[test]
fn a_list_of_one_or_none_goes_nowhere() {
    assert_eq!(Photos::new(Vec::new(), 0), None);
    let mut one = photos(1, 7);
    assert_eq!(one.at(), 0);
    for step in [Step::Next, Step::Previous, Step::First, Step::Last] {
        assert!(!one.go(step));
    }
    assert!(!one.go_round());
    assert_eq!(one.wants(), [0]);
}

#[test]
fn what_is_read_next_follows_the_way_gone() {
    let mut photos = photos(10, 4);
    assert_eq!(photos.wants(), [4, 5, 6, 3]);
    photos.go(Step::Previous);
    assert_eq!(photos.wants(), [3, 2, 1, 4]);
    photos.go(Step::Next);
    assert_eq!(photos.wants(), [4, 5, 6, 3]);
    photos.go(Step::First);
    assert_eq!(photos.wants(), [0, 1, 2]);
    photos.go(Step::Last);
    assert_eq!(photos.wants(), [9, 8, 7]);
}

#[test]
fn a_photo_fits_the_room_and_a_small_one_is_not_made_larger() {
    let large = view(1_600, 600);
    assert!(near(large.zoom(), 0.5));
    let placed = Placed {
        x: 0.0,
        y: 150.0,
        width: 800.0,
        height: 300.0,
    };
    assert_eq!(large.placed(), placed);
    let small = view(100, 50);
    assert!(near(small.zoom(), 1.0));
    assert_eq!((small.placed().x, small.placed().y), (350.0, 275.0));
    assert!(small.fits() && !small.moves());
}

#[test]
fn a_photo_that_fits_fits_the_new_room_too() {
    let mut view = view(1_600, 600);
    view.room(400.0, 600.0, 1.0);
    assert!(near(view.zoom(), 0.25));
    // One that was made larger stays as large.
    view.actual();
    view.room(800.0, 600.0, 1.0);
    assert!(near(view.zoom(), 1.0));
    assert!(!view.fits());
}

#[test]
fn one_to_one_is_physical_pixels() {
    for scale in [1.0, 1.25, 2.0] {
        let mut view = View::default();
        view.room(800.0, 600.0, scale);
        view.show(4_000, 3_000);
        view.actual();
        let placed = view.placed();
        assert!(near(placed.width * scale, 4_000.0), "{scale}");
        assert!(near(placed.height * scale, 3_000.0), "{scale}");
        assert!(near(view.zoom(), 1.0), "{scale}");
        // On a finer screen a small photo is smaller, one pixel for one.
        view.show(100, 100);
        assert!(near(view.placed().width * scale, 100.0), "{scale}");
    }
}

#[test]
fn the_point_under_the_wheel_stays() {
    let mut view = view(4_000, 3_000);
    view.zoom_at(4.0, 400.0, 300.0);
    let (x, y) = (610.0, 140.0);
    let point = under(&view, x, y);
    for factor in [1.1, 1.3, 1.0 / 1.2, 1.5] {
        view.zoom_at(factor, x, y);
        let now = under(&view, x, y);
        assert!(near(point.0, now.0) && near(point.1, now.1), "{now:?}");
    }
}

#[test]
fn a_photo_never_leaves_the_room() {
    let mut view = view(1_000, 1_000);
    view.actual();
    assert!(view.moves());
    view.pan(5_000.0, 5_000.0);
    assert_eq!((view.placed().x, view.placed().y), (0.0, 0.0));
    view.pan(-5_000.0, -5_000.0);
    assert_eq!((view.placed().x, view.placed().y), (-200.0, -400.0));
    // Made smaller at a corner, it is still whole over the room, or in the middle of it.
    view.zoom_at(0.7, 0.0, 0.0);
    let placed = view.placed();
    assert!(near(placed.x, 50.0), "{placed:?}");
    assert!(placed.y <= 0.0 && placed.y + placed.height >= 600.0);
    // One that fits does not move.
    view.fit();
    let before = view.placed();
    view.pan(30.0, 30.0);
    assert_eq!(view.placed(), before);
}

#[test]
fn a_photo_is_made_no_larger_and_no_smaller_than_the_bounds() {
    let mut photo = view(1_000, 1_000);
    for _ in 0..100 {
        photo.zoom_by(1.25);
    }
    assert!(near(photo.zoom(), LARGEST_ZOOM));
    for _ in 0..100 {
        photo.zoom_by(0.8);
    }
    assert!(near(photo.zoom(), SMALLEST_ZOOM));
    // One that fits only when it is smaller still, is not made larger than it fits.
    let mut long = view(30_000, 100);
    let fitting = long.zoom();
    assert!(fitting < SMALLEST_ZOOM);
    long.zoom_by(0.5);
    assert!(near(long.zoom(), fitting));
}

#[test]
fn a_turn_fits_again() {
    let mut view = view(1_600, 600);
    view.actual();
    view.turn(true);
    assert!(view.fits());
    assert_eq!(view.quarters(), 1);
    // 600 wide and 1,600 high now, in a room 600 high.
    assert!(near(view.zoom(), 600.0 / 1_600.0));
    let placed = view.placed();
    assert!(near(placed.width, 225.0) && near(placed.height, 600.0));
    assert!(near(placed.x + placed.width / 2.0, 400.0));
    assert!(near(placed.y + placed.height / 2.0, 300.0));
    // A turned photo moves by the sides it has now.
    view.actual();
    view.pan(5_000.0, 5_000.0);
    let placed = view.placed();
    assert!(near(placed.x + placed.width / 2.0, 400.0));
    assert!(near(placed.y + placed.height / 2.0, 800.0));
    view.turn(false);
    assert_eq!(view.quarters(), 0);
    view.turn(false);
    assert_eq!(view.quarters(), 3);
    // Another photo is not turned.
    view.show(10, 10);
    assert_eq!(view.quarters(), 0);
}

#[test]
fn the_level_is_the_smallest_not_below_the_scale() {
    let widths = [4_000, 2_000, 1_000, 500];
    let mut view = view(4_000, 1_000);
    // 800 pixels wide.
    assert_eq!(view.level(widths), 2);
    view.zoom_to_for_tests(0.25);
    assert_eq!(view.level(widths), 2);
    view.zoom_to_for_tests(0.26);
    assert_eq!(view.level(widths), 1);
    view.actual();
    assert_eq!(view.level(widths), 0);
    view.zoom_by(4.0);
    assert_eq!(view.level(widths), 0);
    view.zoom_to_for_tests(0.1);
    assert_eq!(view.level(widths), 3);
    // Without the largest, which no graphics card holds, the largest there is.
    view.actual();
    assert_eq!(view.level([2_000, 1_000]), 0);
    // An odd side is rounded up.
    view.show(4_001, 1_000);
    view.zoom_to_for_tests(0.5);
    assert_eq!(view.level([4_001, 2_001, 1_001]), 1);
}

/// A photo that takes `side` × `side` × 4 bytes.
fn loaded(side: u32) -> Loaded {
    Loaded {
        width: side,
        height: side,
        file: 1,
        see_through: false,
        levels: vec![Pixels::new(side, side)],
        frames: Vec::new(),
        facts: Facts::default(),
    }
}

#[test]
fn the_photo_shown_is_never_let_go() {
    let photos = photos(10, 4);
    // Room for two photos of 10 × 10.
    let mut held = Held::new(800);
    for index in [3, 6, 5] {
        held.put(index, Ok(loaded(10)), &photos);
    }
    // The nearer ones, the way it goes.
    assert!(held.get(5).is_some() && held.get(6).is_some());
    assert!(held.get(3).is_none());
    held.put(4, Ok(loaded(10)), &photos);
    assert!(held.get(4).is_some() && held.get(5).is_some());
    assert!(held.get(6).is_none());
    // One over the budget by itself shows all the same, and leaves no room for others.
    held.put(4, Ok(loaded(20)), &photos);
    assert!(held.get(4).is_some());
    assert!(held.get(5).is_none());
}

#[test]
fn photos_left_behind_stay_while_there_is_room() {
    let mut photos = photos(20, 0);
    let mut held = Held::new(1_600);
    for index in 0..3 {
        held.put(index, Ok(loaded(10)), &photos);
    }
    for _ in 0..4 {
        photos.go(Step::Next);
    }
    held.put(4, Ok(loaded(10)), &photos);
    assert_eq!(held.missing(&photos), [5, 6, 3]);
    held.put(5, Ok(loaded(10)), &photos);
    // The farthest went.
    assert!(held.get(0).is_none());
    assert!(held.get(1).is_some());
}

#[test]
fn a_late_answer_is_kept_by_its_photo() {
    let mut photos = photos(9, 0);
    let mut held = Held::new(10_000);
    photos.go(Step::Next);
    photos.go(Step::Next);
    // Asked for before the keys went on.
    held.put(0, Err(NoPhoto::Unavailable), &photos);
    assert!(held.get(photos.at()).is_none());
    assert!(matches!(held.get(0), Some(Err(NoPhoto::Unavailable))));
    // Back at it, it is read again: its disk may be there now.
    photos.go(Step::First);
    assert_eq!(held.missing(&photos), [0, 1, 2]);
    held.put(0, Ok(loaded(1)), &photos);
    assert_eq!(held.missing(&photos), [1, 2]);
    // One that no reading makes better is not.
    held.put(0, Err(NoPhoto::NoCodec), &photos);
    assert_eq!(held.missing(&photos), [1, 2]);
}

#[test]
fn a_slideshow_reads_on_past_the_end() {
    let mut four = photos(4, 3);
    assert_eq!(four.wants(), [3, 2]);
    four.round(true);
    assert_eq!(four.wants(), [3, 0, 1, 2]);
    four.round(false);
    assert_eq!(four.wants(), [3, 2]);
    let mut two = photos(2, 0);
    two.round(true);
    assert_eq!(two.wants(), [0, 1]);
}
