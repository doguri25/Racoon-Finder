//! What plays of a sound or a video in the preview panel and in quick look (VIEW-03): when it
//! begins and ends, the keys and the bar, and what the player says against what it was asked for.

use std::time::Duration;

use rf_platform::player::{NoPlay, Now, Stage};
use rf_preview::media::{Media, MediaKind};
use rf_vfs::Change;

use super::*;
use crate::keys::QuickLookKey;
use crate::preview::{Ask, MediaPreview, PreviewContent, PreviewImage, Previewed};
use crate::settings::MediaSettings;
use crate::state::{PlayerAsk, PlayerShown};

const LENGTH: Duration = Duration::from_secs(180);

fn seconds(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// The one thing the player is asked for among `effects`.
fn asked(effects: &[Effect]) -> PlayerAsk {
    match asks(effects).as_slice() {
        [ask] => ask.clone(),
        other => panic!("one, not {other:?} in {effects:?}"),
    }
}

/// All it is asked for.
fn asks(effects: &[Effect]) -> Vec<PlayerAsk> {
    let ask = |effect: &Effect| match effect {
        Effect::Player(ask) => Some(ask.clone()),
        _ => None,
    };
    effects.iter().filter_map(ask).collect()
}

/// The answer of the worker for a sound or a video that is [`LENGTH`] long.
fn content(kind: MediaKind) -> PreviewContent {
    PreviewContent::Media(Box::new(MediaPreview {
        kind,
        about: Media {
            length: Some(LENGTH),
            ..Media::default()
        },
        still: None,
    }))
}

/// The item under the cursor is previewed, a sound or a video by its name, and what follows of it.
fn answered(state: &mut AppState) -> Vec<Effect> {
    let mut effects = state.follow_preview();
    let shown = state.preview().expect("an item");
    let generation = shown.generation;
    if let Some(kind) = MediaKind::of_name(&shown.entry.name) {
        let content = content(kind);
        state.previewed(
            Previewed {
                generation,
                content,
            },
            Instant::now(),
        );
    }
    effects.extend(state.follow_preview());
    effects
}

/// The panel shows `left`, and the first of it is previewed.
fn in_panel(left: Vec<Entry>) -> (AppState, Vec<Effect>) {
    let mut state = ready(left, vec![]);
    press(&mut state, "p", ALT).expect("the preview panel's key");
    let effects = answered(&mut state);
    (state, effects)
}

/// Quick look shows the first of `left`, previewed.
fn in_quick_look(left: Vec<Entry>) -> (AppState, Vec<Effect>) {
    let mut state = ready(left, vec![]);
    press(&mut state, " ", NONE).expect("quick look's key");
    let effects = answered(&mut state);
    (state, effects)
}

fn player(state: &AppState) -> PlayerShown {
    state.player().expect("a sound or a video that can play")
}

/// The player is `at` and plays, or waits; it says so long enough to be believed.
fn plays(state: &mut AppState, playing: bool, at: Duration) {
    let now = Now {
        stage: Stage::Ready,
        playing,
        at,
        length: Some(LENGTH),
        ..Now::default()
    };
    let time = Instant::now();
    state.player_is(&now, time);
    state.player_is(&now, time + seconds(1));
}

#[test]
fn quick_look_plays_at_once_and_the_panel_waits() {
    let (mut state, effects) = in_panel(vec![file("song.mp3")]);
    assert_eq!(asks(&effects), [], "the panel shows it and does not play");
    let shown = player(&state);
    assert_eq!((shown.playing, shown.length), (false, Some(LENGTH)));
    let started = asked(&state.toggle_player());
    let path = folder("a").join("song.mp3").expect("a name");
    let path = path.as_local().expect("a local path").to_path_buf();
    let open = PlayerAsk::Open {
        path,
        at: Duration::ZERO,
        sound: MediaSettings::default(),
    };
    assert_eq!(started, open);
    assert!(player(&state).playing);

    let (state, effects) = in_quick_look(vec![file("song.mp3")]);
    assert_eq!(asked(&effects), open);
    assert!(player(&state).playing);
}

#[test]
fn another_item_stops_the_last_one() {
    let (mut state, effects) = in_quick_look(vec![file("a.mp3"), file("b.mp4"), file("c.txt")]);
    assert!(matches!(asked(&effects), PlayerAsk::Open { .. }));
    let mut next = state.quick_look_key(QuickLookKey::Next);
    next.extend(answered(&mut state));
    match asks(&next).as_slice() {
        [PlayerAsk::Close, PlayerAsk::Open { path, .. }] => assert!(path.ends_with("b.mp4")),
        other => panic!("not {other:?}"),
    }
    let mut next = state.quick_look_key(QuickLookKey::Next);
    next.extend(answered(&mut state));
    assert_eq!(asks(&next), [PlayerAsk::Close]);
    assert_eq!(state.player(), None, "a text does not play");
}

#[test]
fn closing_quick_look_stops_it() {
    // Without the panel, and with it: what quick look played ends, and the panel waits.
    let (mut state, _) = in_quick_look(vec![file("a.mp3")]);
    let mut effects = state.quick_look_key(QuickLookKey::Close);
    effects.extend(state.follow_preview());
    assert_eq!(asks(&effects), [PlayerAsk::Close]);
    assert_eq!(state.player(), None);

    let (mut state, _) = in_panel(vec![file("a.mp3")]);
    press(&mut state, " ", NONE);
    assert!(matches!(
        asked(&state.follow_preview()),
        PlayerAsk::Open { .. }
    ));
    state.quick_look_key(QuickLookKey::Close);
    assert_eq!(asks(&state.follow_preview()), [PlayerAsk::Close]);
    assert!(!player(&state).playing);
    // The panel hidden while it plays.
    state.toggle_player();
    press(&mut state, "p", ALT);
    assert_eq!(asks(&state.follow_preview()), [PlayerAsk::Close]);
}

#[test]
fn quick_look_goes_on_with_what_the_panel_plays() {
    let (mut state, _) = in_panel(vec![file("a.mp3")]);
    state.toggle_player();
    plays(&mut state, true, seconds(40));
    press(&mut state, " ", NONE);
    assert_eq!(asks(&state.follow_preview()), [], "it plays already");
    assert_eq!(player(&state).at, seconds(40));
    state.quick_look_key(QuickLookKey::Close);
    assert_eq!(asks(&state.follow_preview()), [PlayerAsk::Close]);
    // What waits there goes on in quick look.
    state.toggle_player();
    plays(&mut state, true, seconds(40));
    assert_eq!(asked(&state.toggle_player()), PlayerAsk::Pause);
    press(&mut state, " ", NONE);
    assert_eq!(asks(&state.follow_preview()), [PlayerAsk::Play]);
    assert_eq!(player(&state).at, seconds(40));
}

/// The file `name` of the left pane is written on: it is `size` bytes long now.
fn grows(state: &mut AppState, name: &str, size: u64) {
    let generation = state.panes()[LEFT].active_tab().generation();
    let mut grown = file(name);
    grown.size = size;
    state.loaded(LoadEvent::Changes {
        generation,
        changes: vec![Change::Upsert(grown)],
    });
}

fn asked_for(effects: &[Effect]) -> Vec<Ask> {
    let ask = |effect: &Effect| match effect {
        Effect::Preview(request) => Some(request.ask),
        _ => None,
    };
    effects.iter().filter_map(ask).collect()
}

#[test]
fn a_file_that_changes_plays_on() {
    let (mut state, _) = in_quick_look(vec![file("a.mp4")]);
    plays(&mut state, true, seconds(40));
    grows(&mut state, "a.mp4", 9_000);
    let effects = state.follow_preview();
    assert_eq!(asked_for(&effects), [Ask::First], "its facts are read anew");
    assert_eq!(asks(&effects), []);
    // What shows stays until they come.
    assert!(state.preview().expect("shown").content.is_some());
    assert_eq!(player(&state).at, seconds(40));
    assert_eq!(state.follow_preview(), [], "once");
    // Again before the answer: only the last one is taken.
    let last = state.preview().expect("shown").generation;
    grows(&mut state, "a.mp4", 10_000);
    assert_eq!(asked_for(&state.follow_preview()), [Ask::First]);
    let late = Previewed {
        generation: last,
        content: PreviewContent::Unavailable,
    };
    state.previewed(late, Instant::now());
    assert!(player(&state).playing);
    let effects = answered(&mut state);
    assert_eq!(asked_for(&effects), [Ask::Still], "a picture of it as well");
    assert_eq!(asks(&effects), []);
    assert_eq!(player(&state).at, seconds(40));

    // It waits, and plays on from there as the file is now.
    assert_eq!(asked(&state.toggle_player()), PlayerAsk::Pause);
    match asked(&state.toggle_player()) {
        PlayerAsk::Open { at, .. } => assert_eq!(at, seconds(40)),
        other => panic!("not {other:?}"),
    }
    assert_eq!(asked(&state.toggle_player()), PlayerAsk::Pause);
    assert_eq!(asked(&state.toggle_player()), PlayerAsk::Play, "once");
}

#[test]
fn the_picture_of_a_video_that_changes_stays_until_another_comes() {
    let (mut state, _) = in_panel(vec![file("a.mp4")]);
    let picture = |width| {
        PreviewContent::Image(PreviewImage {
            pixels: slint::SharedPixelBuffer::new(width, 2),
            width,
            height: 2,
            frames: Vec::new(),
        })
    };
    let comes = |state: &mut AppState, content| {
        let generation = state.preview().expect("shown").generation;
        let made = Previewed {
            generation,
            content,
        };
        state.previewed(made, Instant::now());
    };
    let shows = |state: &AppState| match state.preview().expect("shown").content {
        Some(PreviewContent::Media(media)) => media.still.as_ref().map(|still| still.width),
        other => panic!("not {other:?}"),
    };
    comes(&mut state, picture(4));
    grows(&mut state, "a.mp4", 9_000);
    assert_eq!(asked_for(&answered(&mut state)), [Ask::First, Ask::Still]);
    assert_eq!(shows(&state), Some(4));
    comes(&mut state, picture(6));
    assert_eq!(shows(&state), Some(6));
    assert_eq!(state.follow_preview(), []);
    // Hidden items shown: nothing of a file changes.
    press(&mut state, "h", CTRL);
    assert_eq!(state.follow_preview(), []);
}

#[test]
fn a_window_out_of_sight_is_quiet() {
    let (mut state, _) = in_quick_look(vec![file("a.mp3")]);
    assert_eq!(asked(&state.player_out_of_sight()), PlayerAsk::Pause);
    assert!(!player(&state).playing);
    // Once, and it stays so.
    assert_eq!(state.player_out_of_sight(), []);
    assert_eq!(state.follow_preview(), []);
}

#[test]
fn the_volume_is_kept_for_the_next_file_and_the_next_start() {
    let (mut state, _) = in_quick_look(vec![file("a.mp3"), file("b.mp3")]);
    let sound = |volume, muted| MediaSettings { volume, muted };
    let softer = state.quick_look_key(QuickLookKey::Softer);
    assert_eq!(asked(&softer), PlayerAsk::Sound(sound(90, false)));
    let quiet = state.quick_look_key(QuickLookKey::Mute);
    assert_eq!(asked(&quiet), PlayerAsk::Sound(sound(90, true)));
    let mut next = state.quick_look_key(QuickLookKey::Next);
    next.extend(answered(&mut state));
    match asks(&next).as_slice() {
        [PlayerAsk::Close, PlayerAsk::Open { sound: kept, .. }] => {
            assert_eq!(*kept, sound(90, true));
        }
        other => panic!("not {other:?}"),
    }
    assert_eq!(state.media_settings(), sound(90, true));
    // Louder is heard again, and there is no louder than the loudest.
    state.quick_look_key(QuickLookKey::Louder);
    assert_eq!(state.media_settings(), sound(100, false));
    assert_eq!(state.quick_look_key(QuickLookKey::Louder), []);
    state.set_volume(4);
    state.quick_look_key(QuickLookKey::Softer);
    assert_eq!(state.media_settings(), sound(0, false));
    // The keys do nothing to a file that does not play.
    let (mut state, _) = in_quick_look(vec![file("a.txt")]);
    for key in [
        QuickLookKey::Play,
        QuickLookKey::Back,
        QuickLookKey::Ahead,
        QuickLookKey::Louder,
        QuickLookKey::Softer,
        QuickLookKey::Mute,
    ] {
        assert_eq!(state.quick_look_key(key), [], "{key:?}");
    }
    assert_eq!(state.media_settings(), MediaSettings::default());
}

#[test]
fn the_keys_go_back_and_ahead_within_it() {
    let (mut state, _) = in_quick_look(vec![file("a.mp3")]);
    plays(&mut state, true, seconds(5));
    let mut go = |key| asked(&state.quick_look_key(key));
    assert_eq!(go(QuickLookKey::Ahead), PlayerAsk::Seek(seconds(15)));
    assert_eq!(go(QuickLookKey::Ahead), PlayerAsk::Seek(seconds(25)));
    assert_eq!(go(QuickLookKey::Back), PlayerAsk::Seek(seconds(15)));
    assert_eq!(go(QuickLookKey::Back), PlayerAsk::Seek(seconds(5)));
    assert_eq!(go(QuickLookKey::Back), PlayerAsk::Seek(Duration::ZERO));
    assert_eq!(
        asked(&state.seek_player_to(0.5)),
        PlayerAsk::Seek(LENGTH / 2)
    );
    assert_eq!(asked(&state.seek_player_to(7.0)), PlayerAsk::Seek(LENGTH));
    let end = asked(&state.quick_look_key(QuickLookKey::Ahead));
    assert_eq!(end, PlayerAsk::Seek(LENGTH));
    assert_eq!(player(&state).at, LENGTH);
    // The bar of what does not play yet begins there.
    let (mut state, _) = in_panel(vec![file("a.mp3")]);
    match asked(&state.seek_player_to(0.5)) {
        PlayerAsk::Open { at, .. } => assert_eq!(at, LENGTH / 2),
        other => panic!("not {other:?}"),
    }
}

#[test]
fn what_the_player_says_late_does_not_undo_what_it_was_asked_for() {
    let (mut state, _) = in_quick_look(vec![file("a.mp3")]);
    plays(&mut state, true, seconds(5));
    state.seek_player_to(0.5);
    let time = Instant::now();
    let now = |playing, at| Now {
        stage: Stage::Ready,
        playing,
        at,
        length: Some(LENGTH),
        ..Now::default()
    };
    // Where it was, for a moment.
    state.player_is(&now(true, seconds(5)), time);
    state.player_is(&now(true, seconds(5)), time + Duration::from_millis(100));
    assert_eq!(player(&state).at, seconds(90));
    // It is there, and goes on from there.
    state.player_is(&now(true, seconds(90)), time + Duration::from_millis(150));
    state.player_is(&now(true, seconds(92)), time + Duration::from_millis(200));
    assert_eq!(player(&state).at, seconds(92));
    // What it never does is believed after a while: another app holds the sound, say.
    state.toggle_player();
    state.toggle_player();
    assert!(player(&state).playing);
    state.player_is(&now(false, seconds(92)), time + seconds(1));
    assert!(player(&state).playing);
    state.player_is(&now(false, seconds(92)), time + seconds(2));
    assert!(!player(&state).playing);
    // While it opens it says nothing of where it is.
    let opening = Now {
        stage: Stage::Opening,
        ..now(false, Duration::ZERO)
    };
    state.player_is(&opening, time + seconds(9));
    assert_eq!(player(&state).at, seconds(92));
}

#[test]
fn the_end_begins_anew() {
    let (mut state, _) = in_quick_look(vec![file("a.mp3")]);
    plays(&mut state, true, seconds(179));
    let end = Now {
        stage: Stage::Ended,
        playing: false,
        at: LENGTH,
        length: Some(LENGTH),
        ..Now::default()
    };
    let time = Instant::now();
    state.player_is(&end, time);
    state.player_is(&end, time + seconds(1));
    let shown = player(&state);
    assert_eq!((shown.playing, shown.at), (false, LENGTH));
    // It stays at its end: quick look does not begin it again by itself.
    assert_eq!(state.follow_preview(), []);
    assert_eq!(
        asked(&state.quick_look_key(QuickLookKey::Play)),
        PlayerAsk::Play
    );
    let shown = player(&state);
    assert_eq!((shown.playing, shown.at), (true, Duration::ZERO));
}

#[test]
fn what_cannot_be_played_says_why() {
    let (mut state, _) = in_quick_look(vec![file("a.mkv")]);
    let failed = Now {
        stage: Stage::Failed(NoPlay::NoCodec),
        ..Now::default()
    };
    state.player_is(&failed, Instant::now());
    let shown = player(&state);
    assert_eq!(
        (shown.playing, shown.trouble),
        (false, Some(NoPlay::NoCodec))
    );
    assert_eq!(shown.length, Some(LENGTH), "what the file says stays");
    // Nothing tries it again but the user.
    assert_eq!(state.follow_preview(), []);
    assert_eq!(state.quick_look_key(QuickLookKey::Ahead), []);
    let again = asked(&state.quick_look_key(QuickLookKey::Play));
    assert!(matches!(again, PlayerAsk::Open { .. }), "{again:?}");
    assert_eq!(player(&state).trouble, None);
}

#[test]
fn a_video_asks_for_a_picture_of_it_once_its_facts_show() {
    let (mut state, effects) = in_panel(vec![file("a.mp4"), file("b.mp3")]);
    let stills = |effects: &[Effect]| {
        let still =
            |effect: &&Effect| matches!(effect, Effect::Preview(it) if it.ask == Ask::Still);
        effects.iter().filter(still).count()
    };
    assert_eq!(stills(&effects), 1);
    let generation = state.preview().expect("shown").generation;
    let content = PreviewContent::Image(PreviewImage {
        pixels: slint::SharedPixelBuffer::new(4, 2),
        width: 4,
        height: 2,
        frames: Vec::new(),
    });
    state.previewed(
        Previewed {
            generation,
            content,
        },
        Instant::now(),
    );
    match state.preview().expect("shown").content {
        Some(PreviewContent::Media(media)) => {
            let still = media.still.as_ref().expect("its picture");
            assert_eq!((still.width, still.height), (4, 2));
            assert_eq!(media.about.length, Some(LENGTH), "what it says stays");
        }
        other => panic!("not {other:?}"),
    }
    assert_eq!(state.follow_preview(), [], "once");
    // A sound has none but that of its album.
    press(&mut state, &special(Key::DownArrow), NONE);
    assert_eq!(stills(&answered(&mut state)), 0);
}
