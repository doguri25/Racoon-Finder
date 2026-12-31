//! A small file of each kind, everything that it can become, and a look at what was made.
//!
//! The menu of a kind ([`Kind::becomes`]) says what is to be made, so that nothing stands there that does
//! not work. The tests of the app use this too: there a program of its own makes it.

use std::ffi::OsStr;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use image::codecs::jpeg::JpegEncoder;
use image::{ImageFormat, Rgb, RgbImage};
#[cfg(unix)]
use rf_convert::MediaFormat;
use rf_convert::{
    CancelToken, Kind, NotMade, Order, Password, PictureFormat, Results, What, convert, makes_one,
};

mod files;
#[path = "../../../rf-preview/tests/pdf/make.rs"]
mod make;

/// What files with these names can all become. Of a PDF file the second page is picked.
fn menu(names: &[&str]) -> Vec<What> {
    let kind = |name: &&str| Kind::of_name(OsStr::new(name)).expect("a kind");
    let kinds: Vec<Kind> = names.iter().map(kind).collect();
    let mut menu = Kind::becomes(&kinds, true);
    assert_ne!(menu, []);
    for what in &mut menu {
        if let What::Pick(pages) = what {
            "2".clone_into(pages);
        }
    }
    menu
}

type Files = Vec<(String, Vec<u8>)>;

fn results(what: &What, sources: &[(&str, &[u8])], key: Option<&str>) -> (Results, Files) {
    let folder = tempfile::tempdir().expect("a folder");
    let put = |(name, bytes): &(&str, &[u8])| {
        let path = folder.path().join(name);
        fs::write(&path, bytes).expect("a file");
        path
    };
    let sources: Vec<PathBuf> = sources.iter().map(put).collect();
    let into = folder.path().join("into");
    fs::create_dir(&into).expect("a folder");
    let key: Vec<Password> = key.map(Password::new).into_iter().collect();
    let cancel = CancelToken::new();
    let kinds: Vec<Kind> = sources
        .iter()
        .filter_map(|it| Kind::of_name(it.file_name()?))
        .collect();
    let order = Order {
        what,
        sources: &sources,
        together: makes_one(what, &kinds),
        passwords: &key,
    };
    let results = convert(&order, &into, &mut |_| {}, &cancel);
    assert_eq!(results.len(), sources.len());

    let mut files = Vec::new();
    for made in results.iter().flatten().flatten() {
        assert!(made.path.starts_with(&into));
        let name = made.name.to_str().expect("a text").to_owned();
        if made.path.is_dir() {
            files.extend(within(&name, &made.path));
        } else {
            files.push((name, fs::read(&made.path).expect("it is there")));
        }
    }
    (results, files)
}

/// The files in the folder at `path`, by their names behind that of the folder, which is `name`.
fn within(name: &str, path: &Path) -> Files {
    let items = fs::read_dir(path).expect("a folder");
    let mut files: Files = items
        .map(|item| {
            let item = item.expect("an item");
            let own = item.file_name();
            let bytes = fs::read(item.path()).expect("a file");
            (format!("{name}/{}", own.to_string_lossy()), bytes)
        })
        .collect();
    files.sort();
    files
}

/// The files that are made as `what` of `sources`, all of which become something. Those of a folder have
/// its name before their own.
fn made(what: &What, sources: &[(&str, &[u8])], key: Option<&str>) -> Files {
    let (results, files) = results(what, sources, key);
    assert!(results.iter().all(Result::is_ok), "{what:?}: {results:?}");
    files
}

fn names(files: &Files) -> Vec<&str> {
    files.iter().map(|(name, _)| name.as_str()).collect()
}

/// The size of the picture in `bytes`, which is of `format`.
fn size(bytes: &[u8], format: PictureFormat) -> (u32, u32) {
    let format = match format {
        PictureFormat::Jpeg => ImageFormat::Jpeg,
        PictureFormat::Png => ImageFormat::Png,
        PictureFormat::WebP => ImageFormat::WebP,
    };
    let picture = image::load_from_memory_with_format(bytes, format).expect("a picture");
    // Something is on it.
    let picture = picture.to_rgb8();
    let first = picture.get_pixel(0, 0);
    assert!(picture.pixels().any(|pixel| pixel != first), "it is empty");
    picture.dimensions()
}

fn end(format: PictureFormat) -> &'static str {
    match format {
        PictureFormat::Jpeg => "jpg",
        PictureFormat::Png => "png",
        PictureFormat::WebP => "webp",
    }
}

/// How many pages the PDF file in `bytes` has, on each of which something is.
fn pages(bytes: &[u8]) -> usize {
    let file = rf_preview::pdf::read(Arc::new(bytes.to_vec()), None).expect("a PDF file");
    let mut painter = file.painter();
    let count = file.pages().len();
    for page in 0..count {
        let pixels = painter.page(page, 1.0, None).expect("a page");
        let all = pixels.rgba.as_chunks::<4>().0;
        assert!(all.iter().any(|pixel| pixel[0] < 200), "page {page}");
    }
    count
}

/// What the pages of the PDF file in `bytes` say; `None` when it does not open with `key`.
fn said(bytes: &[u8], key: Option<&str>) -> Option<Vec<String>> {
    let key = key.map(|key| Password::new(key.to_owned()));
    let file = rf_preview::pdf::read(Arc::new(bytes.to_vec()), key.as_ref()).ok()?;
    let mut painter = file.painter();
    let words = |page| {
        let words = painter.words(page).expect("its words");
        words.text(0..words.len()).trim().to_owned()
    };
    Some((0..file.pages().len()).map(words).collect())
}

/// Looks at `files`, which are the pictures of the pages of `count` pages of a document called `a`.
fn are_pages(files: &Files, format: PictureFormat, count: usize) {
    let wanted = (1..=count).map(|page| format!("a/{page:02}.{}", end(format)));
    assert_eq!(names(files), wanted.collect::<Vec<_>>());
    for (_, bytes) in files {
        let (width, height) = size(bytes, format);
        assert!(width.min(height) > 1000 && width.max(height) < 3000);
    }
}

/// A photo with the grain that a camera gives it, which makes it long.
fn photo() -> Vec<u8> {
    let mut noise = 1_u32;
    let image = RgbImage::from_fn(320, 200, |x, y| {
        noise = noise.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let grain = noise >> 16 & 15;
        Rgb([x / 2, y, 100].map(|part| u8::try_from(part + grain).expect("a color")))
    });
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(Cursor::new(&mut bytes), 99);
    encoder.encode_image(&image).expect("a photo");
    bytes
}

pub fn pictures() {
    let photo = photo();
    let sources = [("a.jpg", &photo[..]), ("b.jpg", &photo)];
    for what in menu(&["a.jpg", "b.jpg"]) {
        let files = made(&what, &sources, None);
        match what {
            What::Pictures { format, .. } => {
                let end = end(format);
                assert_eq!(names(&files), [format!("a.{end}"), format!("b.{end}")]);
                assert!(
                    files
                        .iter()
                        .all(|(_, bytes)| size(bytes, format) == (320, 200))
                );
            }
            What::Pdf => {
                assert_eq!(names(&files), ["a.pdf"]);
                assert_eq!(pages(&files[0].1), 2);
            }
            What::Smaller { .. } => {
                assert_eq!(names(&files), ["a.jpg", "b.jpg"]);
                for (_, bytes) in &files {
                    assert!(bytes.len() < photo.len());
                    assert_eq!(size(bytes, PictureFormat::Jpeg), (320, 200));
                }
            }
            other => panic!("nobody looks at {other:?}"),
        }
    }
}

pub fn drawings() {
    let drawing = "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='50'>\
                   <rect x='20' width='60' height='50' fill='#102030'/></svg>";
    for what in menu(&["a.svg"]) {
        let files = made(&what, &[("a.svg", drawing.as_bytes())], None);
        match what {
            What::Pictures { format, .. } => {
                assert_eq!(names(&files), [format!("a.{}", end(format))]);
                assert_eq!(size(&files[0].1, format), (2000, 1000));
            }
            What::Pdf => {
                assert_eq!(names(&files), ["a.pdf"]);
                assert_eq!(pages(&files[0].1), 1);
            }
            other => panic!("nobody looks at {other:?}"),
        }
    }
}

/// A PDF file with a page for each of `texts`.
fn pdf(texts: &[&str]) -> Vec<u8> {
    let mut make = make::Make::new();
    let (font, write) = make.font(&texts.concat(), false);
    for text in texts {
        // A box, since the font has no shapes, and much that says nothing.
        let content = format!(
            "10 10 80 80 re f BT /F 10 Tf 50 700 Td {} Tj ET {}",
            write(text),
            "0 0 m ".repeat(500)
        );
        make.page(&content, &format!("/Font << /F {font} 0 R >>"), "");
    }
    make.done().to_vec()
}

pub fn pdf_files() {
    const KEY: Option<&str> = Some("열쇠 1");
    let (one, two) = (pdf(&["one", "two"]), pdf(&["three", "넷"]));
    let sources = [("a.pdf", &one[..]), ("b.pdf", &two)];
    let locked = made(&What::Locked, &sources, KEY);
    let says = |bytes: &[u8]| said(bytes, None).expect("it opens").concat();
    for what in menu(&["a.pdf", "b.pdf"]) {
        // A lock is taken off of what has one.
        let files = if what == What::Unlocked {
            let sources = [("a.pdf", &locked[0].1[..]), ("b.pdf", &locked[1].1)];
            made(&what, &sources, KEY)
        } else {
            made(&what, &sources, KEY)
        };
        match what {
            What::Pages(format) => {
                assert_eq!(files.len(), 4);
                are_pages(&files[..2].to_vec(), format, 2);
            }
            What::Smaller { .. } => {
                assert_eq!(names(&files), ["a_smaller.pdf", "b_smaller.pdf"]);
                assert!(files[0].1.len() < one.len() && files[1].1.len() < two.len());
                assert_eq!(says(&files[1].1), "three넷");
            }
            What::Pick(_) => {
                assert_eq!(names(&files), ["a_2.pdf", "b_2.pdf"]);
                assert_eq!([says(&files[0].1), says(&files[1].1)], ["two", "넷"]);
            }
            What::Merged => {
                assert_eq!(names(&files), ["a_merged.pdf"]);
                assert_eq!(says(&files[0].1), "onetwothree넷");
            }
            What::Locked => {
                assert_eq!(names(&files), ["a_locked.pdf", "b_locked.pdf"]);
                assert_eq!(said(&files[1].1, None), None);
                assert_eq!(said(&files[1].1, KEY).expect("it opens"), ["three", "넷"]);
            }
            What::Unlocked => {
                assert_eq!(names(&files), ["a_unlocked.pdf", "b_unlocked.pdf"]);
                assert_eq!(says(&files[1].1), "three넷");
            }
            What::Text => {
                assert_eq!(names(&files), ["a.txt", "b.txt"]);
                let text = String::from_utf8(files[1].1.clone()).expect("a text");
                assert_eq!(text.split_whitespace().collect::<Vec<_>>(), ["three", "넷"]);
            }
            other => panic!("nobody looks at {other:?}"),
        }
    }
}

/// Of files that do not become one, the one that is to blame tells why.
pub fn pdf_files_that_are_not_merged() {
    let good = pdf(&["one"]);
    let locked = made(&What::Locked, &[("a.pdf", &good)], Some("key"));
    for (bad, why) in [
        (&b"no pages"[..], NotMade::Broken),
        (&locked[0].1, NotMade::Password),
    ] {
        let sources = [("a.pdf", &good[..]), ("b.pdf", bad), ("c.pdf", &good)];
        let (results, _) = results(&What::Merged, &sources, None);
        assert_eq!(results, [Ok(Vec::new()), Err(why), Ok(Vec::new())]);
    }
}

/// What the document `name`, which is `bytes`, says.
fn text_of(name: &str, bytes: &[u8]) -> Vec<String> {
    let files = made(&What::Text, &[(name, bytes)], None);
    assert_eq!(names(&files), ["a.txt"]);
    let text = String::from_utf8(files[0].1.clone()).expect("a text");
    text.split_whitespace().map(str::to_owned).collect()
}

pub fn hangul_documents() {
    // In Latin letters, for which every computer has a font.
    let lines = ["One", "Two"];
    for (name, bytes) in [
        ("a.hwp", files::hwp(&lines, None)),
        ("a.hwpx", files::hwpx(&lines)),
    ] {
        for what in menu(&[name]) {
            let files = made(&what, &[(name, &bytes)], None);
            match what {
                What::Pdf => {
                    assert_eq!(names(&files), ["a.pdf"]);
                    assert_eq!(pages(&files[0].1), 2);
                }
                What::Pages(format) => are_pages(&files, format, 2),
                What::Hwp | What::Hwpx => {
                    let other = if name == "a.hwp" { "a.hwpx" } else { "a.hwp" };
                    assert_eq!(names(&files), [other]);
                    assert_eq!(text_of(other, &files[0].1), lines);
                }
                What::Text => assert_eq!(text_of(name, &bytes), lines),
                other => panic!("nobody looks at {other:?}"),
            }
        }
    }
}

pub fn office_documents() {
    for (name, bytes) in [
        ("a.docx", files::docx("Hello")),
        ("a.pptx", files::pptx("Hello")),
        ("a.xlsx", files::xlsx("12345")),
    ] {
        for what in menu(&[name]) {
            let files = made(&what, &[(name, &bytes)], None);
            match what {
                What::Pdf => {
                    assert_eq!(names(&files), ["a.pdf"]);
                    assert_eq!(pages(&files[0].1), 1);
                }
                What::Pages(format) => are_pages(&files, format, 1),
                What::Csv => {
                    assert_eq!(names(&files), ["a.csv"]);
                    assert_eq!(files[0].1, "\u{feff}12345\r\n".as_bytes());
                }
                other => panic!("nobody looks at {other:?}"),
            }
        }
    }
}

pub fn tables() {
    let wanted = "\u{feff}이름,값\r\n\"가,나\",1\r\n";
    for (name, text) in [
        ("a.csv", "이름,값\n\"가,나\",1\n"),
        ("a.tsv", "이름\t값\n가,나\t1\n"),
    ] {
        for what in menu(&[name]) {
            let files = made(&what, &[(name, text.as_bytes())], None);
            let table = match what {
                What::Csv => files,
                What::Xlsx => {
                    assert_eq!(names(&files), ["a.xlsx"]);
                    made(&What::Csv, &[("a.xlsx", &files[0].1)], None)
                }
                other => panic!("nobody looks at {other:?}"),
            };
            assert_eq!(names(&table), ["a.csv"]);
            assert_eq!(table[0].1, wanted.as_bytes(), "{what:?} of {name}");
        }
    }
}

/// Archives stand in the menu, but the jobs that pack and unpack do it.
pub fn archives() {
    for what in menu(&["a.zip"]) {
        let (results, _) = results(&what, &[("a.zip", &files::packed(&[("a", "b")]))], None);
        assert_eq!(results, [Err(NotMade::Nothing)], "{what:?}");
    }
}

/// Runs the test called `name`, which calls this, once more with an `FFmpeg` that is a script, and there
/// it looks at what becomes of songs and videos: which `FFmpeg` there is a program only looks at once.
#[cfg(unix)]
pub fn songs_and_videos(name: &str) {
    const AGAIN: &str = "RF_TEST_SONGS_AND_VIDEOS";
    if std::env::var_os(AGAIN).is_some() {
        songs();
        videos();
        return;
    }
    let folder = tempfile::tempdir().expect("a folder");
    script(folder.path());
    let old = std::env::var_os("PATH").unwrap_or_default();
    let mut path = vec![folder.path().to_owned()];
    path.extend(std::env::split_paths(&old));
    let ran = std::process::Command::new(std::env::current_exe().expect("this program"))
        .args(["--exact", name])
        .env("PATH", std::env::join_paths(path).expect("a list"))
        .env(AGAIN, "1")
        .output()
        .expect("it runs");
    let said = String::from_utf8_lossy(&ran.stdout);
    assert!(ran.status.success() && said.contains("1 passed"), "{said}");
}

/// Puts a program into `folder` that says it is an `FFmpeg`: of a file whose name begins with `s` it says
/// that a song is in it, of others a video, and it writes what it was asked with into what it makes.
#[cfg(unix)]
fn script(folder: &Path) {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    const SCRIPT: &str = r#"#!/bin/sh
for to; do :; done
case " $* " in
*' -encoders '*)
    for it in aac libmp3lame flac pcm_s16le libx264 gif; do echo " V....D $it x"; done
    exit 0;;
*' -progress '*)
    echo "$*" > "${to#file:}"
    exit 0;;
esac
exec >&2
case "$to" in
*/s.*)
    echo "Input #0, wav, from 'x':"
    echo "  Duration: 00:01:40.00, bitrate: 1411 kb/s"
    echo "  Stream #0:0: Audio: pcm_s16le, 44100 Hz, stereo, s16, 1411 kb/s";;
*)
    echo "Input #0, avi, from 'x':"
    echo "  Duration: 00:01:40.00, bitrate: 1411 kb/s"
    echo "  Stream #0:0: Video: mjpeg, yuvj420p, 640x480, 30 fps"
    echo "  Stream #0:1: Audio: pcm_s16le, 44100 Hz, stereo, s16, 1411 kb/s";;
esac
exit 1
"#;
    // Another program writes it: one that this has open to write cannot be started, and the programs that
    // other tests start would have it open for a moment.
    let mut writes = Command::new("/bin/sh")
        .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
        .arg(folder.join("ffmpeg"))
        .stdin(Stdio::piped())
        .spawn()
        .expect("a shell");
    let mut to = writes.stdin.take().expect("a pipe");
    to.write_all(SCRIPT.as_bytes()).expect("written");
    drop(to);
    assert!(writes.wait().expect("it ends").success());
}

/// Looks at the one file that was made of a song or a video: its name, and that it was asked for as
/// `format`.
#[cfg(unix)]
fn is_media(files: &Files, name: &str, format: &str) {
    assert_eq!(names(files), [name]);
    let asked = String::from_utf8_lossy(&files[0].1);
    assert!(asked.contains(&format!(" -f {format} ")), "{asked}");
}

#[cfg(unix)]
fn songs() {
    for what in menu(&["s.wav"]) {
        let files = made(&what, &[("s.wav", &[7; 4000])], None);
        match what {
            What::Media(MediaFormat::Mp3) => is_media(&files, "s.mp3", "mp3"),
            What::Media(MediaFormat::M4a) => is_media(&files, "s.m4a", "ipod"),
            What::Media(MediaFormat::Wav) => is_media(&files, "s.wav", "wav"),
            What::Media(MediaFormat::Flac) => is_media(&files, "s.flac", "flac"),
            other => panic!("nobody looks at {other:?}"),
        }
    }
}

#[cfg(unix)]
fn videos() {
    let video = vec![7; 20_000_000];
    for what in menu(&["v.avi"]) {
        let files = made(&what, &[("v.avi", &video)], None);
        match what {
            What::Media(MediaFormat::Mp4) | What::Smaller { .. } => {
                is_media(&files, "v.mp4", "mp4");
            }
            What::Media(MediaFormat::Mp3) => is_media(&files, "v.mp3", "mp3"),
            What::Media(MediaFormat::Gif) => is_media(&files, "v.gif", "gif"),
            other => panic!("nobody looks at {other:?}"),
        }
    }
}
