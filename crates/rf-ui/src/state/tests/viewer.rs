//! What the photo viewer does (`state/viewer.rs`).

use std::time::{Duration, Instant};

use rf_core::VPath;
use rf_preview::Facts;

use crate::keys::ViewerKey;
use crate::state::photo::{Loaded, NoPhoto, Photos, Pixels, Step};
use crate::state::viewer::{HELD_BYTES, REST, ReadPhotos, Showing, Viewer, ViewerEffect};

const EVERY: Duration = Duration::from_secs(5);
const MS: Duration = Duration::from_millis(1);
/// The number of the viewer.
const ID: u64 = 7;

fn photos(count: usize, at: usize) -> Photos {
    let folder = std::env::temp_dir();
    let list = (0..count)
        .map(|n| VPath::local(folder.join(format!("{n}.jpg"))).unwrap())
        .collect();
    Photos::new(list, at).unwrap()
}

/// A viewer of `count` photos at the one numbered `at`, in a room of 800 × 600, and what it reads.
fn open(count: usize, at: usize) -> (Viewer, Vec<usize>) {
    with_room_for(count, at, HELD_BYTES)
}

fn with_room_for(count: usize, at: usize, budget: u64) -> (Viewer, Vec<usize>) {
    let (mut viewer, effects) = Viewer::open(ID, photos(count, at), EVERY, budget);
    viewer.room(800.0, 600.0, 1.0);
    let reads = reads(&effects);
    (viewer, reads)
}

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

/// An animation whose frames are 1, 2, 3… pixels wide and show for `shows`.
fn moving(shows: &[u64]) -> Loaded {
    Loaded {
        frames: (1..)
            .zip(shows)
            .map(|(width, shows)| (Pixels::new(width, 1), Duration::from_millis(*shows)))
            .collect(),
        ..loaded(10)
    }
}

/// The one request to read among `effects`.
fn request(effects: &[ViewerEffect]) -> &ReadPhotos {
    let reads: Vec<&ReadPhotos> = effects
        .iter()
        .filter_map(|effect| match effect {
            ViewerEffect::Read(read) => Some(read),
            _ => None,
        })
        .collect();
    assert_eq!(reads.len(), 1, "{effects:?}");
    reads[0]
}

/// The places of the photos `effects` ask for.
fn reads(effects: &[ViewerEffect]) -> Vec<usize> {
    let read = request(effects);
    assert_eq!(read.viewer, ID);
    read.photos.iter().map(|(index, _)| *index).collect()
}

/// The width of the picture on screen; `None` for none.
fn width(viewer: &Viewer) -> Option<u32> {
    match viewer.showing() {
        Showing::Photo { pixels, .. } => Some(pixels.width()),
        _ => None,
    }
}

/// Why nothing is on screen.
fn why(viewer: &Viewer) -> Option<NoPhoto> {
    match viewer.showing() {
        Showing::No(why) => Some(why),
        _ => None,
    }
}

#[test]
fn it_opens_at_its_photo_and_reads_the_ones_beside_it() {
    let (mut viewer, first) = open(9, 4);
    assert_eq!(first, [4, 5, 6, 3]);
    assert!(matches!(viewer.showing(), Showing::Reading));
    let now = Instant::now();
    assert_eq!(viewer.answered(ID, 4, Ok(loaded(10)), now), []);
    assert_eq!(width(&viewer), Some(10));
    // What another viewer asked for is not this one's.
    viewer.answered(ID - 1, 4, Err(NoPhoto::Unavailable), now);
    assert_eq!(width(&viewer), Some(10));
    // The next one was read ahead: it shows at once, and the one after it is read.
    viewer.answered(ID, 5, Ok(loaded(20)), now);
    let effects = viewer.key(ViewerKey::Next, now + EVERY);
    assert_eq!(width(&viewer), Some(20));
    assert_eq!(reads(&effects), [6, 7]);
    assert!(!request(&effects).waited_for);
}

#[test]
fn holding_the_key_reads_only_where_it_stops() {
    let (mut viewer, _) = open(100, 0);
    let mut now = Instant::now();
    // The first press reads at once.
    let effects = viewer.go(Step::Next, now);
    assert_eq!(request(&effects).rest, Duration::ZERO);
    assert!(request(&effects).waited_for);
    // Held down, each of the next takes the place of the one before, and waits a moment.
    for at in 2..40 {
        now += 33 * MS;
        let effects = viewer.go(Step::Next, now);
        assert_eq!(request(&effects).rest, REST);
        assert_eq!(reads(&effects)[0], at);
    }
    // A press after a while reads at once again.
    now += 1000 * MS;
    let effects = viewer.go(Step::Previous, now);
    assert_eq!(request(&effects).rest, Duration::ZERO);
    assert_eq!(reads(&effects), [38, 37, 36, 39]);
    // At the end of the list there is nothing to do.
    let (mut viewer, _) = open(3, 2);
    assert_eq!(viewer.go(Step::Next, now), []);
    assert_eq!(viewer.go(Step::Last, now), []);
}

#[test]
fn esc_leaves_the_full_screen_then_the_window() {
    let (mut viewer, _) = open(3, 0);
    let now = Instant::now();
    assert_eq!(
        viewer.key(ViewerKey::FullScreen, now),
        [ViewerEffect::FullScreen(true)]
    );
    viewer.key(ViewerKey::Slideshow, now);
    assert!(viewer.full_screen() && viewer.slideshow());
    assert_eq!(
        viewer.key(ViewerKey::Back, now),
        [ViewerEffect::FullScreen(false)]
    );
    assert!(!viewer.full_screen() && !viewer.slideshow());
    assert_eq!(viewer.key(ViewerKey::Back, now), [ViewerEffect::Close]);
    // A slideshow in the window ends first, too.
    viewer.key(ViewerKey::Slideshow, now);
    assert_eq!(viewer.key(ViewerKey::Back, now), []);
    assert!(!viewer.slideshow());
    // The window system may take the window out of the full screen by itself.
    viewer.key(ViewerKey::FullScreen, now);
    viewer.full_screen_is(false);
    assert_eq!(viewer.key(ViewerKey::Back, now), [ViewerEffect::Close]);
    assert_eq!(viewer.key(ViewerKey::Close, now), [ViewerEffect::Close]);
}

#[test]
fn the_slideshow_waits_for_the_next_photo() {
    let (mut viewer, _) = open(3, 1);
    let start = Instant::now();
    viewer.answered(ID, 1, Ok(loaded(11)), start);
    assert_eq!(viewer.due(), None);
    // It reads past the end of the list.
    let effects = viewer.key(ViewerKey::Slideshow, start + 1000 * MS);
    assert_eq!(reads(&effects), [2, 0]);
    let start = start + 1000 * MS;
    // The next one is not there: nothing to wake for, and nothing happens when it is time.
    assert_eq!(viewer.due(), None);
    assert_eq!(viewer.tick(start + 2 * EVERY), []);
    assert_eq!(width(&viewer), Some(11));
    // It is late: it shows as it comes.
    let late = start + 2 * EVERY;
    let effects = viewer.answered(ID, 2, Ok(loaded(12)), late);
    assert_eq!(width(&viewer), Some(12));
    assert_eq!(reads(&effects), [0]);
    // The one after it is there in time, and shows when it is time; it is the first again.
    viewer.answered(ID, 0, Ok(loaded(10)), late + MS);
    assert_eq!(viewer.due(), Some(late + EVERY));
    assert_eq!(viewer.tick(late + Duration::from_millis(4999)), []);
    assert_eq!(width(&viewer), Some(12));
    viewer.tick(late + EVERY);
    assert_eq!(width(&viewer), Some(10));
    // A move by hand gives the photo its whole time.
    let moved = late + EVERY + 4000 * MS;
    viewer.go(Step::Next, moved);
    assert_eq!(viewer.due(), Some(moved + EVERY));
}

#[test]
fn a_slideshow_goes_past_a_photo_that_does_not_show_and_not_through_one_alone() {
    let (mut viewer, _) = open(2, 0);
    let now = Instant::now();
    viewer.answered(ID, 0, Ok(loaded(10)), now);
    viewer.answered(ID, 1, Err(NoPhoto::NoCodec), now);
    viewer.key(ViewerKey::Slideshow, now);
    viewer.tick(now + EVERY);
    assert_eq!(why(&viewer), Some(NoPhoto::NoCodec));
    viewer.tick(now + 2 * EVERY);
    assert_eq!(width(&viewer), Some(10));

    let (mut alone, _) = open(1, 0);
    alone.answered(ID, 0, Ok(loaded(10)), now);
    assert_eq!(alone.key(ViewerKey::Slideshow, now), []);
    assert!(!alone.slideshow());
    assert_eq!(alone.due(), None);
}

#[test]
fn a_slideshow_of_photos_too_large_to_keep_goes_on() {
    // Room for one of 10 × 10 pixels and no more.
    let (mut viewer, _) = with_room_for(3, 0, 500);
    let now = Instant::now();
    let effects = viewer.answered(ID, 0, Ok(loaded(10)), now);
    // Nothing is read ahead only to be thrown away.
    assert_eq!(effects, [ViewerEffect::StopReading]);
    assert_eq!(viewer.key(ViewerKey::Slideshow, now), []);
    assert_eq!(viewer.due(), Some(now + EVERY));
    let effects = viewer.tick(now + EVERY);
    assert!(matches!(viewer.showing(), Showing::Reading));
    assert_eq!(reads(&effects)[0], 1);

    // Room for one of them and a small one: the large one is let go as it comes, and the slideshow
    // does not wait for it.
    let (mut viewer, _) = with_room_for(3, 0, 500);
    viewer.answered(ID, 0, Ok(loaded(5)), now);
    viewer.key(ViewerKey::Slideshow, now);
    viewer.answered(ID, 1, Ok(loaded(11)), now);
    assert_eq!(viewer.due(), Some(now + EVERY));
    let effects = viewer.tick(now + EVERY);
    assert_eq!(viewer.photos().at(), 1);
    assert_eq!(reads(&effects)[0], 1);
}

#[test]
fn an_animation_goes_round_by_its_own_times() {
    let (mut viewer, _) = open(2, 0);
    let now = Instant::now();
    viewer.answered(ID, 0, Ok(moving(&[100, 50, 200])), now);
    assert_eq!(
        (width(&viewer), viewer.due()),
        (Some(1), Some(now + 100 * MS))
    );
    assert_eq!(viewer.tick(now + 90 * MS), []);
    assert_eq!(width(&viewer), Some(1));
    // A tick that is a little late does not make the next one late.
    viewer.tick(now + 110 * MS);
    assert_eq!(
        (width(&viewer), viewer.due()),
        (Some(2), Some(now + 150 * MS))
    );
    viewer.tick(now + 150 * MS);
    assert_eq!(
        (width(&viewer), viewer.due()),
        (Some(3), Some(now + 350 * MS))
    );
    viewer.tick(now + 350 * MS);
    assert_eq!(
        (width(&viewer), viewer.due()),
        (Some(1), Some(now + 450 * MS))
    );
    // After a long while it goes on from there, and does not run after the time that went by.
    let later = now + Duration::from_secs(3600);
    viewer.tick(later);
    assert_eq!(
        (width(&viewer), viewer.due()),
        (Some(2), Some(later + 50 * MS))
    );
    // Another photo does not move.
    viewer.answered(ID, 1, Ok(loaded(10)), later);
    viewer.go(Step::Next, later);
    assert_eq!((width(&viewer), viewer.due()), (Some(10), None));
    // Back at it, it begins from its first frame.
    viewer.go(Step::Previous, later);
    assert_eq!(width(&viewer), Some(1));
}

#[test]
fn a_photo_that_went_away_says_so_and_is_read_again_on_the_way_back() {
    let (mut viewer, _) = open(3, 0);
    let now = Instant::now();
    viewer.answered(ID, 0, Err(NoPhoto::Unavailable), now);
    assert_eq!(why(&viewer), Some(NoPhoto::Unavailable));
    viewer.answered(ID, 1, Ok(loaded(11)), now);
    viewer.key(ViewerKey::Next, now);
    assert_eq!(width(&viewer), Some(11));
    let effects = viewer.key(ViewerKey::Previous, now + EVERY);
    assert_eq!(why(&viewer), Some(NoPhoto::Unavailable));
    assert_eq!(reads(&effects)[0], 0);
    viewer.answered(ID, 0, Ok(loaded(10)), now + EVERY);
    assert_eq!(width(&viewer), Some(10));
}

#[test]
fn the_keys_change_how_the_photo_shows() {
    let (mut viewer, _) = open(2, 0);
    let now = Instant::now();
    viewer.answered(ID, 0, Ok(loaded(1600)), now);
    let mut press = |key: ViewerKey| {
        assert_eq!(viewer.key(key, now), [], "{key:?}");
        let Showing::Photo { placed, piece, .. } = viewer.showing() else {
            panic!("no photo")
        };
        let facts = viewer.shows_facts();
        (placed, viewer.view().zoom(), facts, piece.quarters)
    };
    let (placed, zoom, facts, _) = press(ViewerKey::Actual);
    assert_eq!((zoom, facts), (1.0, false));
    // The window goes right over the photo: the photo goes left.
    let (moved, ..) = press(ViewerKey::PanRight);
    assert!(moved.x < placed.x);
    let (moved, ..) = press(ViewerKey::PanUp);
    assert!(moved.y > placed.y);
    assert!(press(ViewerKey::Larger).1 > 1.0);
    press(ViewerKey::Smaller);
    assert!(press(ViewerKey::Smaller).1 < 1.0);
    assert_eq!(press(ViewerKey::TurnRight).3, 1);
    assert_eq!(press(ViewerKey::TurnLeft).3, 0);
    assert!(press(ViewerKey::Facts).2);
    assert!(viewer.view().fits());
}

#[test]
fn a_photo_that_comes_twice_stays_as_it_shows() {
    let (mut viewer, _) = open(2, 0);
    let now = Instant::now();
    viewer.answered(ID, 0, Ok(loaded(1600)), now);
    viewer.key(ViewerKey::Actual, now);
    viewer.answered(ID, 0, Ok(loaded(1600)), now + EVERY);
    assert!(!viewer.view().fits());
}

#[test]
fn the_wheel_zooms_where_the_pointer_is() {
    let (mut viewer, _) = open(1, 0);
    viewer.answered(ID, 0, Ok(loaded(1600)), Instant::now());
    let before = viewer.view().zoom();
    viewer.wheel(0.0, 0.0, 60.0);
    let zoom = viewer.view().zoom();
    assert!((zoom / before - 1.25).abs() < 1e-9);
    // A wheel that turns very far at once goes a few steps only.
    viewer.wheel(0.0, 0.0, -1e9);
    assert!(viewer.view().zoom() > before / 3.0);
}

/// Answers everything `effects` ask for with photos of `side`, at `now`.
fn all_come(viewer: &mut Viewer, effects: &[ViewerEffect], side: u32, now: Instant) {
    for index in reads(effects) {
        viewer.answered(ID, index, Ok(loaded(side)), now);
    }
}

#[test]
fn a_step_back_does_not_stop_the_slideshow() {
    // Two photos fit at a time, as two of 48 megapixels do.
    let (mut viewer, _) = with_room_for(9, 4, loaded(10).bytes() * 5 / 2);
    let now = Instant::now();
    viewer.answered(ID, 4, Ok(loaded(10)), now);
    let effects = viewer.key(ViewerKey::Slideshow, now);
    all_come(&mut viewer, &effects, 10, now);
    let effects = viewer.key(ViewerKey::Previous, now + MS);
    all_come(&mut viewer, &effects, 10, now + MS);
    assert_eq!(viewer.photos().at(), 3);
    assert_eq!(viewer.due(), Some(now + MS + EVERY));
    viewer.tick(now + MS + EVERY);
    assert_eq!(viewer.photos().at(), 4);
}

#[test]
fn a_next_photo_that_has_to_go_for_this_one_does_not_stop_the_slideshow() {
    // The one after is so large that it is alone, and this one is not.
    let (this, after) = (loaded(11), loaded(12));
    let (mut viewer, _) = with_room_for(9, 4, this.bytes() + after.bytes() - 1);
    let now = Instant::now();
    viewer.answered(ID, 4, Ok(after), now);
    viewer.key(ViewerKey::Slideshow, now);
    viewer.key(ViewerKey::Previous, now + MS);
    viewer.answered(ID, 3, Ok(this), now + MS);
    assert_eq!(viewer.due(), Some(now + MS + EVERY));
}

#[test]
fn the_next_key_goes_round_with_the_slideshow() {
    let (mut viewer, _) = open(3, 2);
    let now = Instant::now();
    assert_eq!(viewer.key(ViewerKey::Next, now), []);
    viewer.key(ViewerKey::Slideshow, now);
    viewer.key(ViewerKey::Next, now);
    assert_eq!(viewer.photos().at(), 0);
}

#[test]
fn no_more_is_read_ahead_than_there_is_room_for() {
    let (mut viewer, first) = with_room_for(9, 4, loaded(10).bytes() * 5 / 2);
    assert_eq!(first, [4, 5, 6, 3]);
    let now = Instant::now();
    viewer.answered(ID, 4, Ok(loaded(10)), now);
    viewer.answered(ID, 5, Ok(loaded(10)), now);
    // Two are kept: the one it goes to, which is there, and the next.
    assert_eq!(reads(&viewer.key(ViewerKey::Next, now)), [6]);
}

#[test]
fn a_pinch_of_no_number_changes_nothing() {
    let (mut viewer, _) = open(3, 0);
    viewer.answered(ID, 0, Ok(loaded(100)), Instant::now());
    let before = *viewer.view();
    viewer.pinch(10.0, 10.0, f64::NAN);
    assert_eq!(*viewer.view(), before);
}

#[test]
fn up_and_down_go_along_a_tall_photo_and_through_the_facts() {
    let (mut viewer, _) = open(2, 0);
    let now = Instant::now();
    viewer.answered(ID, 0, Ok(loaded(1600)), now);
    let top = |viewer: &Viewer| viewer.view().placed().y;
    // One that fits has nowhere to go.
    assert_eq!(viewer.key(ViewerKey::Down, now), []);
    let before = top(&viewer);
    viewer.key(ViewerKey::Facts, now);
    let scrolls = |down| [ViewerEffect::ScrollFacts { down }];
    assert_eq!(viewer.key(ViewerKey::Down, now), scrolls(true));
    assert_eq!(viewer.key(ViewerKey::Up, now), scrolls(false));
    assert!((top(&viewer) - before).abs() < f64::EPSILON);
    viewer.key(ViewerKey::Actual, now);
    let before = top(&viewer);
    assert_eq!(viewer.key(ViewerKey::Down, now), []);
    assert!((before - top(&viewer) - 80.0).abs() < 1e-9);
    assert_eq!(viewer.key(ViewerKey::Up, now), []);
    assert!((before - top(&viewer)).abs() < 1e-9);
}
