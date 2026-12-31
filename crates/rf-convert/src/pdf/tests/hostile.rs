//! Files that are damaged, or made to do harm.

use std::time::{Duration, Instant};

use flate2::Compression;
use flate2::write::ZlibEncoder;
use rf_vfs::CancelToken;

use super::*;
use crate::PictureFormat;

/// All that is made of a PDF file.
fn all() -> [What; 8] {
    [
        What::Pick("1, 1".to_owned()),
        What::Merged,
        What::Locked,
        What::Unlocked,
        What::Smaller { at_most: Some(900) },
        What::Smaller { at_most: None },
        What::Text,
        What::Pages(PictureFormat::Jpeg),
    ]
}

/// Asks for everything of `file`, which may make something or not, but soon.
fn tried(file: &[u8]) -> Vec<Option<NotMade>> {
    tried_as(&all(), file)
}

fn tried_as(orders: &[What], file: &[u8]) -> Vec<Option<NotMade>> {
    let begin = Instant::now();
    let sources: [(&str, &[u8]); 2] = [("a.pdf", file), ("b.pdf", file)];
    let ask = |what: &What| {
        let count = if *what == What::Merged { 2 } else { 1 };
        ask(what, &sources[..count], Some("key1")).err()
    };
    let tried = orders.iter().map(ask).collect();
    let took = begin.elapsed();
    assert!(took < Duration::from_secs(60), "{took:?}");
    tried
}

/// A file with bookmarks, a form and links, which has all that is read of one.
fn rich() -> Vec<u8> {
    file_with(&["one", "two"], |make, pages| {
        let first = make.next();
        let [a, b] = [first + 1, first + 2];
        make.object(format!("<< /First {a} 0 R /Last {b} 0 R /Count 2 >>"));
        make.object(format!(
            "<< /Title (A) /Parent {first} 0 R /Next {b} 0 R /Dest (d) >>"
        ));
        make.object(format!(
            "<< /Title (B) /Parent {first} 0 R /Dest [{} 0 R /Fit] >>",
            pages[1]
        ));
        let field = make.object(format!(
            "<< /Subtype /Widget /Rect [9 9 99 29] /P {} 0 R /T (f) /FT /Tx /V (v) >>",
            pages[0]
        ));
        let link = make.object("<< /Subtype /Link /Rect [0 0 9 9] /Dest (d) >>");
        add(make, pages[0], &format!("/Annots [{field} 0 R {link} 0 R]"));
        let pixels = [9; 27 * 27 * 3];
        make.stream(
            "/Subtype /Image /Width 27 /Height 27 /BitsPerComponent 8 /ColorSpace /DeviceRGB",
            &pixels,
        );
        let _ = write!(
            make.root,
            "/Outlines {first} 0 R /AcroForm << /Fields [{field} 0 R] >> \
             /Names << /Dests << /Names [(d) [{} 0 R /Fit]] >> >>",
            pages[0]
        );
    })
}

#[test]
fn damaged_files_make_something_or_nothing() {
    let rich = rich();
    assert_eq!(tried(&rich)[..3], [None, None, None]);
    for file in [&b""[..], b"%PDF-1.7", b"just a text", &[0; 999]] {
        assert_eq!(tried(file), vec![Some(NotMade::Broken); 8]);
    }
    for part in 1..12 {
        tried(&rich[..rich.len() * part / 12]);
    }
    let mut noise = 7_usize;
    for _ in 0..60 {
        let mut file = rich.clone();
        for _ in 0..6 {
            noise = noise
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963);
            let at = (noise >> 20) % file.len();
            file[at] = b"0123456789 <>[]/R()\0\xff"[(noise >> 40) % 21];
        }
        // Drawing takes long, and is seen to where it is done.
        tried_as(&all()[..7], &file);
    }
}

/// `file` with the place that its table gives for the object `number` off by some bytes.
fn misplaced(file: &[u8], number: usize) -> Vec<u8> {
    let mut file = file.to_vec();
    let table = file.windows(6).rposition(|six| six == b"\nxref\n");
    let begin = table.expect("a table") + 6;
    let lines = file[begin..].split_inclusive(|byte| *byte == b'\n');
    let before: usize = lines.take(number + 1).map(<[u8]>::len).sum();
    let place = &mut file[begin + before..][..10];
    let number: usize = std::str::from_utf8(place)
        .expect("digits")
        .parse()
        .expect("a number");
    place.copy_from_slice(format!("{:010}", number + 7).as_bytes());
    file
}

/// `file` without the object `number`: its first line says nothing any more.
fn without(file: &[u8], number: usize) -> Vec<u8> {
    let mut file = file.to_vec();
    let line = format!("\n{number} 0 obj\n");
    let at = file
        .windows(line.len())
        .position(|it| it == line.as_bytes());
    file[at.expect("an object") + 1..][..line.len() - 2].fill(b'x');
    file
}

#[test]
fn a_page_is_never_lost_in_silence() {
    let mut objects = Vec::new();
    let file = file_with(&["one", "two", "three"], |_, pages| {
        objects = pages.to_vec();
    });
    let page = objects[1];
    // Its content stands before it.
    let content = page - 1;
    let sources: [(&str, &[u8]); 2] = [("a.pdf", &file), ("b.pdf", &file)];
    for number in [page, content] {
        // What the table has at a wrong place is looked for.
        let found = misplaced(&file, number);
        let all = ["one", "two", "three"];
        assert_eq!(said(&picked(&found, "1-3"), None), all, "{number}");
        let trial = made(&What::Locked, &[("a.pdf", &found)], Some("a"));
        assert!(!trial.made[0].is_partial);
        assert_eq!(said(&trial.only(), Some("a")), all);
        let two = [("a.pdf", found.as_slice()), sources[1]];
        let merged = made(&What::Merged, &two, None).only();
        assert_eq!(said(&merged, None), [all, all].concat());

        // What is not there at all is told of.
        for lost in [without(&file, number), without(&found, number)] {
            for what in &all_of_it() {
                let count = if *what == What::Merged { 2 } else { 1 };
                let sources = [("a.pdf", lost.as_slice()), sources[1]];
                let why = ask(what, &sources[..count], Some("a")).err();
                assert_eq!(why, Some(NotMade::Broken), "{number}, {what:?}");
            }
        }
    }
    // A page may have no content.
    let empty = file_with(&["one"], |make, _| {
        let page = make.page("", "", "");
        let body = String::from_utf8(make.objects[page - 1].clone()).expect("a text");
        let without = body.replace(&format!("/Contents {} 0 R", page - 1), "");
        assert_ne!(without, body);
        make.objects[page - 1] = without.into_bytes();
        make.page("", "", "");
    });
    assert_eq!(said(&picked(&empty, "1-3"), None), ["one", "", ""]);
}

/// What takes the pages of a file as they are.
fn all_of_it() -> [What; 4] {
    [
        What::Pick("1-2".to_owned()),
        What::Merged,
        What::Locked,
        What::Smaller { at_most: Some(900) },
    ]
}

#[test]
fn what_a_page_lacks_is_told() {
    let mut note = 0;
    let file = file_with(&["one"], |make, pages| {
        note = make.object("<< /Subtype /Text /Rect [0 0 9 9] /Contents (note) >>");
        add(make, pages[0], &format!("/Annots [{note} 0 R]"));
    });
    for (file, is_partial) in [
        (file.clone(), false),
        (misplaced(&file, note), false),
        (without(&file, note), true),
    ] {
        for what in &all_of_it()[1..3] {
            let trial = made(what, &[("a.pdf", &file)], Some("a"));
            assert_eq!(trial.made[0].is_partial, is_partial, "{what:?}");
        }
    }
}

#[test]
fn pages_that_hold_each_other_are_refused() {
    // The list of the pages is in itself.
    let mut make = Make::new();
    let list = make.next();
    make.object(format!(
        "<< /Type /Pages /Parent 2 0 R /Kids [{list} 0 R 2 0 R] /Count 9 >>"
    ));
    make.page("", "", "");
    let file = String::from_utf8(make.done().to_vec()).expect("a text");
    let file = file.replacen(
        "/Type /Catalog /Pages 2 0 R",
        "/Type /Catalog /Pages 3 0 R",
        1,
    );
    let tried = tried(file.as_bytes());
    assert_eq!(tried[..2], [Some(NotMade::Broken), Some(NotMade::Broken)]);
    assert_eq!(tried[4..6], [Some(NotMade::Broken), Some(NotMade::Broken)]);
}

/// A list of pages in a list of pages, `levels` deep, and a page at its end.
fn nested(levels: usize) -> Vec<u8> {
    let mut make = Make::new();
    for _ in 0..levels {
        let next = make.next() + 1;
        make.object(format!(
            "<< /Type /Pages /Parent 2 0 R /Kids [{next} 0 R] /Count 1 >>"
        ));
    }
    make.object("<< /Type /Page /Parent 2 0 R >>");
    let file = String::from_utf8(make.done().to_vec()).expect("a text");
    file.replacen(
        "/Type /Catalog /Pages 2 0 R",
        "/Type /Catalog /Pages 3 0 R",
        1,
    )
    .into_bytes()
}

#[test]
fn lists_a_thousand_deep_are_refused() {
    assert_eq!(leaves(&loaded(&picked(&nested(20), "1"))).len(), 1);
    for levels in [1_000, 20_000] {
        let tried = tried(&nested(levels));
        assert_eq!(tried[..2], [Some(NotMade::Broken), Some(NotMade::Broken)]);
    }
}

#[test]
fn bookmarks_and_fields_that_hold_each_other_come_to_an_end() {
    let file = file_with(&["one"], |make, pages| {
        let first = make.next();
        let next = first + 1;
        make.object(format!("<< /First {next} 0 R /Last {next} 0 R >>"));
        make.object(format!(
            "<< /Title (A) /Next {next} 0 R /First {first} 0 R /Dest [{} 0 R /Fit] >>",
            pages[0]
        ));
        let field = make.next();
        make.object(format!(
            "<< /Subtype /Widget /T (f) /Parent {field} 0 R /Kids [{field} 0 R] /Rect [0 0 9 9] >>"
        ));
        add(
            make,
            pages[0],
            &format!("/Annots [{field} 0 R {field} 0 R]"),
        );
        let names = make.next();
        make.object(format!("<< /Kids [{names} 0 R {names} 0 R] >>"));
        let _ = write!(
            make.root,
            "/Outlines {first} 0 R /AcroForm << /Fields [{field} 0 R {field} 0 R] >> \
             /Names << /Dests {names} 0 R /EmbeddedFiles {names} 0 R >>"
        );
    });
    assert_eq!(tried(&file)[..3], [None, None, None]);
}

#[test]
fn what_many_share_is_there_once() {
    // Boxes that the form does not know, in a field with a long list, and fields of the same name.
    let file = file_with(&["one"], |make, pages| {
        let choices = "(a long choice) ".repeat(20_000);
        let above = make.object(format!("<< /T (f) /FT /Ch /Opt [{choices}] >>"));
        let (mut boxes, mut fields) = (String::new(), String::new());
        for _ in 0..5_000 {
            let of = format!("<< /Subtype /Widget /Rect [0 0 9 9] /Parent {above} 0 R >>");
            let _ = write!(boxes, "{} 0 R ", make.object(of));
            let field = make.object("<< /Subtype /Widget /Rect [0 0 9 9] /FT /Tx /T (g) >>");
            let _ = write!(fields, "{field} 0 R ");
        }
        add(make, pages[0], &format!("/Annots [{boxes} {fields}]"));
        let _ = write!(make.root, "/AcroForm << /Fields [{fields}] >>");
    });
    let begin = Instant::now();
    for list in ["1", "1, 1"] {
        let made = picked(&file, list);
        assert!(
            made.len() < file.len() * 2,
            "{} of {}",
            made.len(),
            file.len()
        );
    }
    assert!(begin.elapsed() < Duration::from_secs(60));
}

#[test]
fn streams_that_unpack_to_gigabytes_are_not_unpacked() {
    let pack = ZlibEncoder::new(Vec::new(), Compression::best());
    let bomb = trial::repeated(pack, 0, ZlibEncoder::get_ref);
    // The objects of the file are in it.
    let mut file = b"%PDF-1.5\n1 0 obj\n<< /Type /Catalog /Pages 9 0 R >>\nendobj\n".to_vec();
    let start = file.len();
    file.extend(
        format!(
            "2 0 obj\n<< /Type /ObjStm /N 9 /First 60 /Filter /FlateDecode /Length {} >>\nstream\n",
            bomb.len()
        )
        .bytes(),
    );
    file.extend(&bomb);
    file.extend(b"\nendstream\nendobj\n");
    let table = file.len();
    file.extend(b"3 0 obj\n<< /Type /XRef /Size 10 /W [1 4 1] /Root 1 0 R /Index [0 4 9 1] ");
    file.extend(b"/Length 30 >>\nstream\n");
    for (kind, at, index) in [
        (0, 0, 0),
        (1, 9, 0),
        (1, start, 0),
        (1, table, 0),
        (2, 2, 0),
    ] {
        file.push(kind);
        file.extend(u32::try_from(at).expect("small").to_be_bytes());
        file.push(index);
    }
    file.extend(format!("\nendstream\nendobj\nstartxref\n{table}\n%%EOF").bytes());
    // What draws pages is `rf_preview`, whose tests see to it.
    let orders = &all()[..6];
    for (what, why) in orders.iter().zip(tried_as(orders, &file)) {
        let refused = matches!(why, Some(NotMade::Broken | NotMade::TooLarge));
        assert!(refused, "{what:?}: {why:?}");
    }

    // A picture is one, that says it is small, and one that says how large it is.
    for (width, height) in [(9, 9), (30_000, 30_000), (2_000_000_000, 2_000_000_000)] {
        let mut make = Make::new();
        let picture = make.stream(
            &format!(
                "/Subtype /Image /Width {width} /Height {height} /BitsPerComponent 8 \
                 /ColorSpace /DeviceRGB /Filter /FlateDecode"
            ),
            &bomb,
        );
        let of = format!("/XObject << /P {picture} 0 R >>");
        make.page("9 0 0 9 0 0 cm /P Do", &of, "");
        assert_eq!(tried_as(orders, &make.done())[..3], [None, None, None]);
    }
}

#[test]
fn a_task_ends_when_it_is_cancelled() {
    let file = file_of(&["one", "two", "three"]);
    let ask = |what: &What, stop: &dyn Fn(f32) -> bool| {
        let cancel = CancelToken::new();
        let hear = |share: f32| {
            if stop(share) {
                cancel.cancel();
            }
        };
        let sources: [(&str, &[u8]); 2] = [("a.pdf", &file), ("b.pdf", &file)];
        let count = if *what == What::Merged { 2 } else { 1 };
        if stop(-1.0) {
            cancel.cancel();
        }
        let key = Some("a");
        trial::ask_until(task, what, Kind::Pdf, &sources[..count], key, &cancel, hear).err()
    };
    for what in all() {
        assert_eq!(ask(&what, &|_| true), Some(NotMade::Cancelled), "{what:?}");
    }
    // In the midst of it, when some pictures are there already.
    let what = What::Pages(PictureFormat::Png);
    assert_eq!(ask(&what, &|share| share > 0.3), Some(NotMade::Cancelled));
}
