//! The system's player for real (PRD VIEW-03), with no volume.
//!
//! It has its own `main` (`harness = false`): on macOS the player is the main thread's, whose run
//! loop has to turn for it, and the test harness runs each test on a thread of its own. It says
//! what it did as libtest would, takes a part of a test's name, and has no ignored tests.
//!
//! A machine without a sound device (CI's) plays no sound alone, which is one of the answers here;
//! a video plays there all the same.

#![expect(
    clippy::print_stdout,
    reason = "a test of its own: it tells what it did, as libtest would"
)]

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use rf_platform::player::{self, NoPlay, Now, Player, PlayerFrame, Stage, Start};

/// Longer than any system here takes for anything, on a machine that is busy.
const PATIENCE: Duration = Duration::from_secs(30);

const WAITING: Start = Start {
    playing: false,
    at: Duration::ZERO,
    volume: 0.0,
    muted: false,
};
const PLAYING: Start = Start {
    playing: true,
    ..WAITING
};

type Test = (&'static str, fn());

const TESTS: [Test; 13] = [
    ("a_system_without_a_player_says_so", no_player),
    ("a_sound_plays_to_its_end", sound),
    ("a_video_shows_its_first_picture_before_it_plays", first),
    ("a_video_stands_upright", upright),
    ("a_video_plays_to_its_end_and_anew", to_the_end),
    ("a_video_that_ended_goes_back_and_waits_there", goes_back),
    ("a_video_goes_where_it_is_asked_to", seeks),
    ("a_video_begins_where_it_is_asked_to", begins),
    ("a_file_that_plays_can_be_renamed_and_deleted", let_go),
    ("what_is_no_video_does_not_play", broken),
    ("a_file_that_is_not_there_is_gone", gone),
    ("a_file_that_may_not_be_read_says_so", locked),
    ("players_that_are_dropped_at_once_do_no_harm", dropped),
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let ignored = args.iter().any(|arg| arg == "--ignored");
    let names: Vec<&String> = args.iter().filter(|arg| !arg.starts_with('-')).collect();
    let (mut passed, mut failed, mut left_out) = (0, 0, 0);
    for (name, test) in TESTS {
        let asked = names.is_empty() || names.iter().any(|part| name.contains(part.as_str()));
        if ignored || !asked {
            left_out += 1;
            continue;
        }
        let begun = Instant::now();
        let ok = catch_unwind(AssertUnwindSafe(test)).is_ok();
        let verdict = if ok { "ok" } else { "FAILED" };
        println!(
            "test {name} ... {verdict} ({} ms)",
            begun.elapsed().as_millis()
        );
        *if ok { &mut passed } else { &mut failed } += 1;
    }
    let verdict = if failed == 0 { "ok" } else { "FAILED" };
    println!(
        "\ntest result: {verdict}. {passed} passed; {failed} failed; 0 ignored; 0 measured; \
         {left_out} filtered out"
    );
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn media(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/media")
        .join(name)
}

/// Lets the main thread's work be done for a moment: a player of macOS needs that.
fn breathe() {
    let moment = Duration::from_millis(5);
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSDate, NSRunLoop};
        let until = NSDate::dateWithTimeIntervalSinceNow(moment.as_secs_f64());
        NSRunLoop::currentRunLoop().runUntilDate(&until);
    }
    #[cfg(not(target_os = "macos"))]
    std::thread::sleep(moment);
}

/// Waits until `is_so`, and gives what the player says then.
#[track_caller]
fn wait(player: &Player, what: &str, is_so: impl Fn(Now) -> bool) -> Now {
    let begun = Instant::now();
    loop {
        let now = player.now();
        if is_so(now) {
            return now;
        }
        assert!(
            begun.elapsed() < PATIENCE,
            "{what}: {now:?}, code {:?}",
            player.code()
        );
        breathe();
    }
}

/// The next picture that `is_so`, which is told how it is and where the player is.
#[track_caller]
fn picture(player: &Player, what: &str, is_so: impl Fn(&PlayerFrame) -> bool) -> PlayerFrame {
    let begun = Instant::now();
    let mut last = None;
    loop {
        if let Some(frame) = player.frame() {
            if is_so(&frame) {
                return frame;
            }
            last = Some((corners(&frame), frame));
        }
        assert!(
            begun.elapsed() < PATIENCE,
            "{what}: {last:?}, {:?}, code {:?}",
            player.now(),
            player.code()
        );
        breathe();
    }
}

/// Whether this system plays videos; if not, says why there is nothing to test. Some editions of
/// Windows come without a player, and Linux has none here.
fn plays() -> bool {
    if !player::exists() {
        println!("  (no player on this system)");
        return false;
    }
    let player = Player::open(&media("film.mp4"), WAITING);
    let now = wait(&player, "a video opens or fails", |now| {
        now.stage != Stage::Opening
    });
    if now.stage == Stage::Failed(NoPlay::NoFeature) {
        println!("  (this Windows comes without its player)");
        return false;
    }
    assert_eq!(now.stage, Stage::Ready, "code {:?}", player.code());
    true
}

/// The colour a tenth from each corner: top left, top right, bottom left, bottom right.
fn corners(frame: &PlayerFrame) -> [&'static str; 4] {
    let (width, height) = (frame.width, frame.height);
    let at = |x: u32, y: u32| {
        let at = usize::try_from((y * width + x) * 4).expect("a place in it");
        let pixel = &frame.rgba[at..at + 4];
        assert_eq!(pixel[3], 255);
        let bright = |part: u8| part > 128;
        match (bright(pixel[0]), bright(pixel[1]), bright(pixel[2])) {
            (true, false, false) => "red",
            (false, true, false) => "green",
            (false, false, true) => "blue",
            (true, true, true) => "white",
            (false, false, false) => "black",
            _ => "another",
        }
    };
    let (left, right) = (width / 10, width - 1 - width / 10);
    let (top, bottom) = (height / 10, height - 1 - height / 10);
    [
        at(left, top),
        at(right, top),
        at(left, bottom),
        at(right, bottom),
    ]
}

/// The corners of `film.mp4`, which is 160 × 96, 2 seconds long and has a sound.
const CORNERS: [&str; 4] = ["red", "green", "blue", "white"];

/// `seconds` of a tone, as a WAV file.
fn tone(seconds: u32) -> Vec<u8> {
    let rate = 8_000_u32;
    let samples: Vec<u8> = (0..rate * seconds)
        .map(|at| if (at / 10) % 2 == 0 { 96 } else { 160 })
        .collect();
    let length = u32::try_from(samples.len()).expect("a short sound");
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((36 + length).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend([1, 0, 1, 0]);
    wav.extend(rate.to_le_bytes());
    wav.extend(rate.to_le_bytes());
    wav.extend([1, 0, 8, 0]);
    wav.extend(b"data");
    wav.extend(length.to_le_bytes());
    wav.extend(samples);
    wav
}

fn near(at: Duration, wanted: f64) -> bool {
    (at.as_secs_f64() - wanted).abs() < 0.35
}

fn no_player() {
    if player::exists() {
        return;
    }
    let player = Player::open(&media("film.mp4"), PLAYING);
    assert_eq!(player.now().stage, Stage::Failed(NoPlay::NoFeature));
    assert_eq!(player.frame(), None);
}

fn sound() {
    if !plays() {
        return;
    }
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("소리 하나.wav");
    fs::write(&path, tone(1)).expect("the sound is written");
    let player = Player::open(&path, PLAYING);
    // That nothing can be heard may show before it is known how long it is, or after.
    let is_deaf = |now: Now| {
        let is_deaf = now.stage == Stage::Failed(NoPlay::NoSoundDevice);
        if is_deaf {
            println!("  (no sound device: code {:?})", player.code());
        }
        is_deaf
    };
    let now = wait(&player, "how long the sound is is known", |now| {
        now.length.is_some() || matches!(now.stage, Stage::Failed(_))
    });
    if is_deaf(now) {
        return;
    }
    assert_eq!(now.stage, Stage::Ready, "code {:?}", player.code());
    assert_eq!(now.video, None);
    assert!(near(now.length.expect("a length"), 1.0), "{now:?}");
    let now = wait(&player, "the sound ends", |now| now.stage != Stage::Ready);
    if is_deaf(now) {
        return;
    }
    assert_eq!(now.stage, Stage::Ended, "code {:?}", player.code());
    assert!(!now.playing);
    assert!(near(now.at, 1.0), "{now:?}");
    assert_eq!(player.frame(), None);
}

fn first() {
    if !plays() {
        return;
    }
    let begun = Instant::now();
    let player = Player::open(&media("film.mp4"), WAITING);
    let frame = picture(&player, "the first picture", |_| true);
    println!("  (first picture after {} ms)", begun.elapsed().as_millis());
    assert_eq!((frame.width, frame.height), (160, 96));
    assert_eq!(corners(&frame), CORNERS);
    let now = player.now();
    assert_eq!(now.stage, Stage::Ready);
    assert_eq!(now.video, Some((160, 96)));
    assert!(!now.playing);
    assert!(near(now.at, 0.0), "{now:?}");
    assert!(near(now.length.expect("a length"), 2.0), "{now:?}");
}

fn upright() {
    if !plays() {
        return;
    }
    let player = Player::open(&media("turned.mp4"), WAITING);
    let frame = picture(&player, "the first picture", |_| true);
    let video = player.now().video;
    println!("  ({video:?}, {frame:?}, {:?})", corners(&frame));
    assert_eq!((frame.width, frame.height), (96, 160));
    assert_eq!(corners(&frame), ["green", "white", "red", "blue"]);
    assert_eq!(video, Some((96, 160)));
}

fn to_the_end() {
    if !plays() {
        return;
    }
    let player = Player::open(&media("film.mp4"), PLAYING);
    wait(&player, "it plays", |now| {
        now.playing && now.at > Duration::from_millis(200)
    });
    let (mut pictures, begun) = (0, Instant::now());
    while player.now().stage == Stage::Ready && begun.elapsed() < PATIENCE {
        pictures += u32::from(player.frame().is_some());
        breathe();
    }
    println!("  ({pictures} pictures of about 18)");
    let now = player.now();
    assert_eq!(now.stage, Stage::Ended, "code {:?}", player.code());
    assert!(!now.playing);
    assert!(near(now.at, 2.0), "{now:?}");
    assert!(pictures > 4, "{pictures}");
    player.play();
    let now = wait(&player, "it plays anew", |now| {
        now.playing && now.stage == Stage::Ready && now.at < Duration::from_secs(1)
    });
    player.pause();
    wait(&player, "it is paused", |now| !now.playing);
    breathe();
    let stands = player.now().at;
    for _ in 0..40 {
        breathe();
    }
    let later = player.now();
    assert_eq!(later.stage, Stage::Ready, "{now:?}");
    assert!(near(later.at, stands.as_secs_f64()), "{stands:?} {later:?}");
}

fn goes_back() {
    if !plays() {
        return;
    }
    let start = Start {
        at: Duration::from_millis(1500),
        ..PLAYING
    };
    let player = Player::open(&media("film.mp4"), start);
    wait(&player, "it ends", |now| now.stage == Stage::Ended);
    player.seek(Duration::from_millis(500));
    wait(&player, "it is back", |now| {
        now.stage == Stage::Ready && near(now.at, 0.5)
    });
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_millis(900) {
        breathe();
    }
    let now = player.now();
    assert_eq!((now.stage, now.playing), (Stage::Ready, false), "{now:?}");
    assert!(near(now.at, 0.5), "{now:?}");
    player.play();
    wait(&player, "it goes on from there", |now| {
        now.playing && now.at > Duration::from_millis(700)
    });
}

fn seeks() {
    if !plays() {
        return;
    }
    let player = Player::open(&media("film.mp4"), WAITING);
    picture(&player, "the first picture", |_| true);
    player.seek(Duration::from_millis(1200));
    wait(&player, "it is where it was asked to be", |now| {
        near(now.at, 1.2) && !now.playing
    });
    let frame = picture(&player, "the picture there", |_| true);
    assert_eq!(corners(&frame), CORNERS);
    for _ in 0..60 {
        breathe();
    }
    let now = player.now();
    assert!(near(now.at, 1.2), "{now:?}");
    assert_eq!((now.stage, now.playing), (Stage::Ready, false));
    player.set_volume(0.5);
    player.set_muted(true);
    player.set_volume(7.0);
    player.set_volume(0.0);
    player.play();
    // Its pictures move on, and it ends also when nobody takes them.
    wait(&player, "it goes on from there", |now| {
        now.playing && now.at > Duration::from_millis(1400)
    });
    picture(&player, "another picture", |_| true);
    let now = wait(&player, "it ends", |now| now.stage == Stage::Ended);
    assert!(near(now.at, 2.0), "{now:?}");
}

fn begins() {
    if !plays() {
        return;
    }
    let start = Start {
        at: Duration::from_secs(1),
        ..WAITING
    };
    let player = Player::open(&media("film.mp4"), start);
    assert_eq!(player.now().at, start.at);
    let now = wait(&player, "it opens", |now| now.stage != Stage::Opening);
    assert_eq!(now.stage, Stage::Ready, "code {:?}", player.code());
    assert!(near(now.at, 1.0), "{now:?}");
    picture(&player, "a picture", |_| true);
    assert!(near(player.now().at, 1.0), "{:?}", player.now());
}

fn let_go() {
    if !plays() {
        return;
    }
    let folder = tempfile::tempdir().expect("a folder");
    let (path, other) = (
        folder.path().join("영화 & 100%#1.mp4"),
        folder.path().join("다른 이름.mp4"),
    );
    fs::copy(media("film.mp4"), &path).expect("the video is copied");
    let player = Player::open(&path, PLAYING);
    wait(&player, "it plays", |now| now.playing && !now.at.is_zero());
    fs::rename(&path, &other).expect("it can be renamed");
    fs::remove_file(&other).expect("it can be deleted");
    let now = wait(&player, "it ends", |now| {
        now.stage != Stage::Ready || now.at > Duration::from_secs(1)
    });
    assert!(
        matches!(now.stage, Stage::Ready | Stage::Ended),
        "{now:?}, code {:?}",
        player.code()
    );
}

fn broken() {
    if !plays() {
        return;
    }
    let folder = tempfile::tempdir().expect("a folder");
    let whole = fs::read(media("film.mp4")).expect("the video is read");
    let files: [(&str, &[u8]); 4] = [
        (
            "글.mp4",
            b"This is no video at all, whatever its name says.",
        ),
        ("empty.mp3", b""),
        ("half.mp4", &whole[..whole.len() / 2]),
        ("무엇.xyz", &[0x55; 4096]),
    ];
    for (name, bytes) in files {
        let path = folder.path().join(name);
        fs::write(&path, bytes).expect("the file is written");
        let player = Player::open(&path, PLAYING);
        let now = wait(&player, name, |now| {
            now.stage != Stage::Opening && now.stage != Stage::Ready
        });
        println!("  ({name}: {:?}, code {:?})", now.stage, player.code());
        assert!(
            matches!(
                now.stage,
                Stage::Failed(NoPlay::NoCodec | NoPlay::Broken) | Stage::Ended
            ),
            "{name}: {now:?}"
        );
        assert!(!now.playing);
    }
}

fn gone() {
    if !plays() {
        return;
    }
    let folder = tempfile::tempdir().expect("a folder");
    let player = Player::open(&folder.path().join("없는 것.mp4"), PLAYING);
    let now = wait(&player, "it fails", |now| now.stage != Stage::Opening);
    assert_eq!(
        now.stage,
        Stage::Failed(NoPlay::Gone),
        "{:?}",
        player.code()
    );
    // What is asked of it still does no harm.
    player.play();
    player.seek(Duration::from_secs(3));
    player.pause();
}

/// Only on macOS: a file is not so easily closed to its owner on Windows.
fn locked() {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt as _;

        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("closed.mp4");
        fs::copy(media("film.mp4"), &path).expect("the video is copied");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("it is closed");
        if fs::File::open(&path).is_ok() {
            println!("  (this user may read everything)");
            return;
        }
        let player = Player::open(&path, PLAYING);
        let now = wait(&player, "it fails", |now| {
            matches!(now.stage, Stage::Failed(_))
        });
        assert_eq!(
            now.stage,
            Stage::Failed(NoPlay::NotAllowed),
            "{:?}",
            player.code()
        );
    }
}

fn dropped() {
    if !plays() {
        return;
    }
    for round in 0..12_u64 {
        let player = Player::open(&media("film.mp4"), PLAYING);
        for _ in 0..round * 3 {
            breathe();
        }
        assert_ne!(player.now().stage, Stage::Failed(NoPlay::Gone), "{round}");
    }
    for _ in 0..100 {
        breathe();
    }
}
