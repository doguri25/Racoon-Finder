//! Samples of fonts.

#[path = "font/make.rs"]
mod make;

use std::ffi::OsStr;
use std::time::{Duration, Instant};

use make::{Make, Shape};
use rf_preview::font::{NoFont, Sample, Wish, is_named, sample};
use rf_vfs::CancelToken;

const KOREAN: &str = "다람쥐 헌 쳇바퀴";
const ENGLISH: &str = "The quick fox";

fn wish(language: &str) -> Wish {
    Wish {
        width: 640,
        sentences: vec![KOREAN.to_owned(), ENGLISH.to_owned(), "0123".to_owned()],
        language: language.to_owned(),
    }
}

fn shown(bytes: Vec<u8>) -> Result<Sample, NoFont> {
    sample(bytes, wish("ko"), &CancelToken::new())
}

/// Where the squares of the first size stand: the left edge of each in the first row that has any,
/// and how high that row is.
fn squares(sample: &Sample) -> Vec<usize> {
    let letters = sample.letters.as_ref().expect("letters");
    let wide = usize::try_from(letters.width).expect("a size");
    let dark = |row: &[u8]| row.chunks(4).map(|it| it[3] > 128).collect::<Vec<_>>();
    let mut rows = letters.rgba.chunks(wide * 4).map(dark);
    let row = rows.find(|row| row.contains(&true)).expect("a square");
    let begins = |at: &usize| row[*at] && (*at == 0 || !row[*at - 1]);
    (0..wide).filter(begins).collect()
}

/// How many pixels are dark.
fn dark(sample: &Sample) -> usize {
    let letters = sample.letters.as_ref().expect("letters");
    letters.rgba.chunks(4).filter(|it| it[3] > 128).count()
}

#[test]
fn a_font_shows_its_letters() {
    let make = Make::new(&format!("{KOREAN}{ENGLISH}0123"));
    let sample = shown(make.done()).expect("it is a font");
    assert_eq!(sample.family.as_deref(), Some("Squares"));
    assert_eq!(sample.style.as_deref(), Some("Regular"));
    assert_eq!(sample.faces, 1);
    let letters = sample.letters.as_ref().expect("letters");
    assert_eq!(letters.width, 640);
    // The largest are 56 pixels: 56 for a letter of Korean, half of it for a blank, and a line ends
    // at a blank.
    assert_eq!(squares(&sample), [3, 59, 115, 199, 283, 339, 395]);
    // Each is there in every size.
    let count = |text: &str| text.chars().filter(|letter| *letter != ' ').count();
    let all = count(KOREAN) + count(ENGLISH) + 4;
    let sizes = [56.0_f64, 36.0, 24.0];
    let area: f64 = sizes.iter().map(|size| (size * 0.4).powi(2)).sum();
    let drawn = f64::from(u32::try_from(dark(&sample)).expect("a size"));
    let wanted = area * f64::from(u32::try_from(all).expect("a few"));
    assert!((drawn / wanted - 1.0).abs() < 0.1, "{drawn} {wanted}");
}

#[test]
fn a_font_without_korean_shows_the_rest() {
    let sample = shown(Make::new(ENGLISH).done()).expect("it is a font");
    assert_eq!(squares(&sample)[..4], [3, 31, 59, 115]);
    // One that has no sentence shows the letters it has.
    let symbols = shown(Make::new("♠♥♦♣").done()).expect("it is a font");
    assert_eq!(squares(&symbols), [3, 59, 115, 171]);
    // A letter may be made of others.
    let mut make = Make::new("♠♥");
    make.letters[1].1 = Shape::Of(vec![1]);
    let made = shown(make.done()).expect("it is a font");
    assert_eq!(squares(&made), [3, 59]);
    // One of pictures has none that are drawn.
    let mut make = Make::new("♠♥");
    for (_, shape) in &mut make.letters {
        *shape = Shape::Nothing;
    }
    let pictures = shown(make.done()).expect("it is a font");
    assert_eq!(pictures.letters, None);
    assert_eq!(pictures.family.as_deref(), Some("Squares"));
}

#[test]
fn a_letter_without_end_leaves_the_others() {
    // Each is made of the next one, many times.
    let mut make = Make::new("abcdefgh");
    for (at, (_, shape)) in (2..).zip(&mut make.letters).take(7) {
        *shape = Shape::Of(vec![at; 60]);
    }
    let mut wish = wish("en");
    wish.sentences = vec!["abcdefgh".to_owned()];
    let begun = Instant::now();
    let shown = sample(make.done(), wish, &CancelToken::new()).expect("it is a font");
    assert_eq!(squares(&shown).last(), Some(&199));
    assert!(begun.elapsed() < Duration::from_secs(4));
}

#[test]
fn a_font_says_its_name_in_the_language_of_the_app() {
    let mut make = Make::new(ENGLISH);
    make.names.push((0x412, 1, "네모"));
    make.names.push((0x409, 16, "Squares All"));
    let named = |language: &str| {
        let sample = sample(make.done(), wish(language), &CancelToken::new());
        sample.expect("it is a font").family.expect("a name")
    };
    // The name of the whole family goes before that of one with four styles.
    assert_eq!(named("en"), "Squares All");
    assert_eq!(named("ko"), "Squares All");
    make.names.push((0x412, 16, "네모 모음"));
    let named = sample(make.done(), wish("ko"), &CancelToken::new());
    let named = named.expect("it is a font");
    assert_eq!(named.family.as_deref(), Some("네모 모음"));
    // It has no Korean name for its style.
    assert_eq!(named.style.as_deref(), Some("Regular"));
}

#[test]
fn a_collection_tells_how_many_it_has() {
    let sample = shown(Make::new(ENGLISH).collection(3)).expect("it is a font");
    assert_eq!(sample.faces, 3);
    assert_ne!(dark(&sample), 0);
}

#[test]
fn a_broken_font_is_refused() {
    assert_eq!(shown(Vec::new()), Err(NoFont::Broken));
    assert_eq!(shown(b"wOF2 and more".to_vec()), Err(NoFont::Broken));
    let whole = Make::new(&format!("{KOREAN}{ENGLISH}")).done();
    // Cut off anywhere, or with a byte changed, it shows something or is refused.
    let mut seed = 7_usize;
    for _ in 0..200 {
        seed = seed.wrapping_mul(6_364_136_223).wrapping_add(1) % 1_000_003;
        let mut bytes = whole.clone();
        let at = seed % bytes.len();
        bytes[at] ^= u8::try_from(seed % 255).expect("a byte") + 1;
        if seed.is_multiple_of(3) {
            bytes.truncate(at);
        }
        let _ = shown(bytes);
    }
}

#[test]
fn fonts_are_known_by_their_names() {
    for name in ["a.ttf", "a.OTF", "a.ttc", "a.otc"] {
        assert!(is_named(OsStr::new(name)), "{name}");
    }
    for name in ["ttf", "a.woff2", "a.fon", "a.ttf.bak"] {
        assert!(!is_named(OsStr::new(name)), "{name}");
    }
}
