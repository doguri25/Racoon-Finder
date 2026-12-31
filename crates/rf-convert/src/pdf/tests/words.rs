//! The text of files, and pictures of their pages.

use super::*;
use crate::PictureFormat;

const END: &str = if cfg!(windows) { "\r\n" } else { "\n" };

#[test]
fn a_text_has_the_words_of_all_pages() {
    let mut make = Make::new();
    let (font, write) = make.font("one two 셋", false);
    let fonts = format!("/Font << /F {font} 0 R >>");
    let lines = format!(
        "BT /F 10 Tf 50 700 Td {} Tj 0 -20 Td {} Tj ET",
        write("one"),
        write("two")
    );
    make.page(&lines, &fonts, "");
    make.page("", "", "");
    make.page(
        &format!("BT /F 10 Tf 50 700 Td {} Tj ET", write("셋")),
        &fonts,
        "",
    );
    let trial = made(&What::Text, &[("a.pdf", &make.done())], None);
    assert_eq!(trial.names(), ["a.txt"]);
    let text = String::from_utf8(trial.only()).expect("UTF-8");
    assert_eq!(text, format!("one{END}two{END}{END}셋{END}"));

    let locked = made(&What::Text, &[("a.pdf", RC4)], Some("key1")).only();
    assert_eq!(locked, format!("Locked page{END}").as_bytes());
    let why = ask(&What::Text, &[("a.pdf", RC4)], Some("other")).err();
    assert_eq!(why, Some(NotMade::Password));
}

#[test]
fn a_scan_has_no_text() {
    let mut make = Make::new();
    make.page("1 0 0 rg 50 100 100 100 re f", "", "");
    let why = ask(&What::Text, &[("a.pdf", &make.done())], None).err();
    assert_eq!(why, Some(NotMade::Nothing));
}

/// How large the picture in `bytes` is, and the colour of its middle.
fn seen(bytes: &[u8]) -> (u32, u32, [u8; 4]) {
    let picture = image::load_from_memory(bytes)
        .expect("a picture")
        .to_rgba8();
    let (width, height) = picture.dimensions();
    (width, height, picture.get_pixel(width / 2, height / 2).0)
}

#[test]
fn each_page_becomes_a_picture() {
    let mut make = Make::new();
    make.page("1 0 0 rg 0 0 600 800 re f", "", "");
    make.page("", "", "/MediaBox [0 0 72 36]");
    let file = make.done();
    for (format, end) in [
        (PictureFormat::Jpeg, "jpg"),
        (PictureFormat::Png, "png"),
        (PictureFormat::WebP, "webp"),
    ] {
        let trial = made(&What::Pages(format), &[("a.b.pdf", &file)], None);
        assert_eq!(trial.names(), ["a.b"]);
        let names = trial.listed("a.b");
        assert_eq!(names, [format!("01.{end}"), format!("02.{end}")]);
        let picture =
            |name: &str| seen(&std::fs::read(trial.made[0].path.join(name)).expect("it is there"));
        let (width, height, middle) = picture(&names[0]);
        assert_eq!((width, height), (1667, 2222));
        assert!(middle[0] > 250 && middle[1] < 5, "{middle:?}");
        assert_eq!(picture(&names[1]), (200, 100, [255; 4]));
    }
}

#[test]
fn the_pictures_sort_as_the_pages_do() {
    let mut make = Make::new();
    for _ in 0..100 {
        make.page("", "", "/MediaBox [0 0 2 2]");
    }
    let what = What::Pages(PictureFormat::Png);
    let trial = made(&what, &[("a.pdf", &make.done())], None);
    let names = trial.listed("a");
    assert_eq!(names.len(), 100);
    assert_eq!((&*names[0], &*names[99]), ("001.png", "100.png"));
}

#[test]
fn a_huge_page_becomes_a_picture_that_can_be_opened() {
    let mut make = Make::new();
    make.page("", "", "/MediaBox [0 0 14400 14400]");
    make.page("", "", "/MediaBox [0 0 14400 20]");
    let what = What::Pages(PictureFormat::Jpeg);
    let trial = made(&what, &[("a.pdf", &make.done())], None);
    let size =
        |name: &str| image::image_dimensions(trial.made[0].path.join(name)).expect("a picture");
    let (width, height) = size("01.jpg");
    assert_eq!(width, height);
    assert!((4000..=5000).contains(&width), "{width}");
    let (width, height) = size("02.jpg");
    assert!(
        (9000..=10_000).contains(&width) && height > 10,
        "{width} {height}"
    );
}

#[test]
fn the_folder_of_the_pictures_has_a_name_that_every_system_takes() {
    let mut make = Make::new();
    make.page("", "", "/MediaBox [0 0 2 2]");
    let file = make.done();
    for (name, folder) in [
        ("a .pdf", "a"),
        ("사진. . .pdf", "사진"),
        (" a.b.pdf", " a.b"),
        ("...pdf", "_"),
        (" .pdf", "_"),
        ("con.pdf", "_con"),
        ("LPT1.b.pdf", "_LPT1.b"),
        ("console.pdf", "console"),
        ("com10.pdf", "com10"),
    ] {
        let what = What::Pages(PictureFormat::Png);
        let trial = made(&what, &[(name, &file)], None);
        assert_eq!(trial.names(), [folder], "{name}");
        assert_eq!(trial.listed(folder), ["01.png"], "{name}");
    }
}

#[test]
fn the_pictures_of_many_pages_do_not_fill_the_disk() {
    let mut make = Make::new();
    for _ in 0..3 {
        make.page("", "", "/MediaBox [0 0 20 20]");
    }
    let file = make.done();
    let document = rf_preview::pdf::read(Arc::new(file.to_vec()), None).expect("it opens");
    let what = What::Pages(PictureFormat::Png);
    let within = |room: u64| {
        let task = |work: &mut Work<'_>| {
            crate::pdf::read::pages_of(work, &document, PictureFormat::Png, room)
        };
        trial::ask(task, &what, Kind::Pdf, &[("a.pdf", &file)], None)
    };
    let trial = within(u64::MAX).expect("they are made");
    let sizes = trial.listed("a").into_iter().map(|name| {
        let picture = std::fs::metadata(trial.made[0].path.join(name));
        picture.expect("it is there").len()
    });
    let all: u64 = sizes.sum();
    assert_eq!(within(all).expect("they are made").listed("a").len(), 3);
    assert_eq!(within(all - 1).err(), Some(NotMade::TooLarge));
}
