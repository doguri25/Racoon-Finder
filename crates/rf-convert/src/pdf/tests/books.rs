//! Pages taken from files, and files put together.

use super::*;

/// Three pages that say one, two and three.
fn three() -> Vec<u8> {
    file_of(&["one", "two", "three"])
}

#[test]
fn pages_are_picked_in_the_order_they_are_asked_for() {
    let three = three();
    let trial = made(
        &What::Pick(" 3, 1 -2,1".to_owned()),
        &[("a.b.pdf", &three)],
        None,
    );
    assert_eq!(trial.names(), ["a.b_3,1-2,1.pdf"]);
    assert_eq!(trial.made[0].source, 0);
    let file = trial.only();
    assert_eq!(said(&file, None), ["three", "one", "two", "one"]);
    // What other readers take the number of pages from.
    let document = loaded(&file);
    let root = document.catalog().expect("a root");
    let count = at(&document, root, &["Pages", "Count"]).as_i64();
    assert_eq!(count.expect("a number"), 4);
    assert_eq!(leaves(&document).len(), 4);
}

#[test]
fn what_is_no_page_is_not_picked() {
    let three = three();
    for pages in ["4", "", "2-9", "x"] {
        let what = What::Pick(pages.to_owned());
        let why = ask(&what, &[("a.pdf", &three)], None).err();
        assert_eq!(why, Some(NotMade::Nothing), "{pages:?}");
    }
}

#[test]
fn only_what_the_picked_pages_need_is_in_the_file() {
    let noise: Vec<u8> = (0..200_000_u32)
        .map(|at| (at.wrapping_mul(at) >> 7).to_le_bytes()[0])
        .collect();
    let file = file_with(&["one", "two"], |make, pages| {
        let large = make.stream("/Type /XObject /Subtype /Form /BBox [0 0 9 9]", &noise);
        let dict =
            format!("/Annots [<< /Subtype /Stamp /Rect [0 0 9 9] /AP << /N {large} 0 R >> >>]");
        add(make, pages[1], &dict);
    });
    let first = picked(&file, "1");
    assert!(first.len() < 20_000, "{}", first.len());
    assert_eq!(notes(&loaded(&picked(&file, "2")), 0).len(), 1);
}

#[test]
fn a_page_keeps_what_those_above_it_say() {
    let mut make = Make::new();
    let (font, write) = make.font("word", false);
    let content = format!("BT /F 10 Tf 50 100 Td {} Tj ET", write("word"));
    let content = make.stream("", content.as_bytes());
    let page = make.next() + 1;
    let above = make.object(format!(
        "<< /Type /Pages /Parent 2 0 R /Kids [{page} 0 R] /Count 1 /Rotate 90 \
         /MediaBox [0 0 300 200] /Resources << /Font << /F {font} 0 R >> >> >>"
    ));
    make.object(format!(
        "<< /Type /Page /Parent {above} 0 R /Contents {content} 0 R >>"
    ));
    make.page("", "", "");
    let list = String::from_utf8(make.done().to_vec()).expect("a text");
    let list = list.replace("/Kids [", &format!("/Kids [{above} 0 R "));
    // The first of these lists is the one of the root's.
    let list = list.replacen(
        &format!("[{above} 0 R {page} 0 R]"),
        &format!("[{page} 0 R]"),
        1,
    );
    let file = picked(list.as_bytes(), "1,1");
    assert_eq!(said(&file, None), ["word", "word"]);
    let document = rf_preview::pdf::read(Arc::new(file), None).expect("it opens");
    let size = document.pages()[1];
    assert_eq!((size.width, size.height), (200.0, 300.0));
}

/// A link to `to`.
fn link(to: &str) -> String {
    format!("<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] {to} >>")
}

#[test]
fn links_lead_where_they_did() {
    let file = file_with(&["one", "two", "three"], |make, pages| {
        let [one, two, three] = pages.try_into().expect("three");
        let links = [
            link(&format!("/Dest [{two} 0 R /Fit]")),
            link(&format!("/A << /S /GoTo /D [{three} 0 R /XYZ 1 2 0] >>")),
            link("/Dest (there)"),
            link("/A << /S /GoTo /D /here >>"),
            link("/A << /S /URI /URI (https://example.com/) >>"),
            link("/Dest (nowhere)"),
        ];
        add(make, one, &format!("/Annots [{}]", links.join(" ")));
        make.root = format!(
            "/Names << /Dests << /Kids [<< /Limits [(there) (there)] \
             /Names [(there) << /D [{three} 0 R /Fit] >>] >>] >> >> \
             /Dests << /here [{two} 0 R /FitH 9] >>"
        );
    });

    // Without the third page there is nowhere for two of them to lead, nor for the last.
    let two = loaded(&picked(&file, "2,1"));
    let pages = leaves(&two);
    let links = notes(&two, 1);
    assert_eq!(links.len(), 3);
    let first = at(&two, links[0], &["Dest"]).as_array().expect("a place");
    assert_eq!(first[0].as_reference().expect("a page"), pages[0]);
    let named = at(&two, links[1], &["A", "D"]).as_array().expect("a place");
    assert_eq!(named[0].as_reference().expect("a page"), pages[0]);
    assert_eq!(named[1..], ["FitH".into(), 9.into()]);
    assert!(at(&two, links[2], &["A", "URI"]).as_str().is_ok());

    // Two files that call other places by the same name do not mix them.
    let both = made(&What::Merged, &[("a.pdf", &file), ("b.pdf", &file)], None);
    let both = loaded(&both.only());
    let pages = leaves(&both);
    assert_eq!(notes(&both, 3).len(), 5);
    let named = at(&both, notes(&both, 3)[2], &["Dest"]);
    let named = named.as_array().expect("a place");
    assert_eq!(named[0].as_reference().expect("a page"), pages[5]);
}

/// Bookmarks to the pages one and three, and one below that to page two.
fn marked(make: &mut Make, pages: &[usize]) {
    let first = make.next();
    let [a, b, c] = [first + 1, first + 2, first + 3];
    make.object(format!(
        "<< /Type /Outlines /First {a} 0 R /Last {b} 0 R /Count 2 >>"
    ));
    make.object(format!(
        "<< /Title (First) /Parent {first} 0 R /Next {b} 0 R /Dest [{} 0 R /Fit] >>",
        pages[0]
    ));
    make.object(format!(
        "<< /Title <FEFFB9C8C9C0B9C9> /Parent {first} 0 R /Prev {a} 0 R /First {c} 0 R \
         /Last {c} 0 R /Count -1 /A << /S /GoTo /D [{} 0 R /Fit] >> >>",
        pages[2]
    ));
    make.object(format!(
        "<< /Title (Below) /Parent {b} 0 R /Dest [{} 0 R /Fit] >>",
        pages[1]
    ));
    let _ = write!(make.root, "/Outlines {first} 0 R");
}

#[test]
fn bookmarks_lead_to_the_pages_that_are_there() {
    let file = file_with(&["one", "two", "three"], marked);
    let both = made(&What::Merged, &[("a.pdf", &file), ("b.pdf", &file)], None);
    let once = |more: usize| format!("First {more}\n마지막 {}\n  Below {}\n", more + 2, more + 1);
    assert_eq!(marks(&both.only()), once(0) + &once(3));
    // One without its page stays for what is below it.
    assert_eq!(marks(&picked(&file, "2")), "마지막\n  Below 0\n");
    assert_eq!(marks(&picked(&file, "3,1")), "First 1\n마지막 0\n");
    assert_eq!(marks(&picked(&three(), "1")), "");
}

/// A field `name` on each page, whose value is that of the page's place, all below a field `all`.
fn fields(make: &mut Make, pages: &[usize]) {
    let above = make.next() + pages.len();
    let mut kids = String::new();
    for (index, page) in pages.iter().enumerate() {
        let look = "/Type /Annot /Subtype /Widget /Rect [9 9 99 29]";
        let field = make.object(format!(
            "<< {look} /P {page} 0 R /Parent {above} 0 R /T (f{index}) /V (v{index}) >>"
        ));
        add(make, *page, &format!("/Annots [{field} 0 R]"));
        let _ = write!(kids, "{field} 0 R ");
    }
    make.object(format!("<< /FT /Tx /T (all) /Kids [{kids}] >>"));
    let _ = write!(
        make.root,
        "/AcroForm << /Fields [{above} 0 R] /DA (/Helv 9 Tf) /SigFlags 3 \
         /DR << /Font << /Helv << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>"
    );
}

/// The fields of `document`: their names, those below others after a dot, and their values.
fn filled(document: &Document) -> Vec<String> {
    let root = document.catalog().expect("a root");
    let roots = at(document, root, &["AcroForm", "Fields"]);
    let mut all = Vec::new();
    for root in roots.as_array().expect("a list") {
        let root = dict_of(document, root);
        let text = |dict: &Dictionary, key: &str| {
            let text = at(document, dict, &[key]).as_str().expect("a text");
            String::from_utf8_lossy(text).into_owned()
        };
        let name = text(root, "T");
        if !root.has(b"Kids") {
            all.push(format!("{name}={}", text(root, "V")));
            continue;
        }
        for kid in at(document, root, &["Kids"]).as_array().expect("a list") {
            let kid = dict_of(document, kid);
            assert!(at(document, kid, &["Parent", "Kids"]).as_array().is_ok());
            all.push(format!("{name}.{}={}", text(kid, "T"), text(kid, "V")));
        }
    }
    all
}

#[test]
fn fields_keep_their_values() {
    let file = file_with(&["one", "two", "three"], fields);
    let document = loaded(&picked(&file, "3,1"));
    assert_eq!(filled(&document), ["all.f0=v0", "all.f2=v2"]);
    // The box on the page is the field itself.
    let on_page = at(&document, notes(&document, 0)[0], &["V"]);
    assert_eq!(on_page.as_str().expect("a text"), b"v2");
    let root = document.catalog().expect("a root");
    let form = dict_of(&document, root.get(b"AcroForm").expect("a form"));
    assert!(form.has(b"DR") && !form.has(b"SigFlags"));

    // The same name twice would be one field with one value.
    let both = made(&What::Merged, &[("a.pdf", &file), ("b.pdf", &file)], None);
    let both = filled(&loaded(&both.only()));
    assert_eq!(both.len(), 6);
    assert_eq!((&*both[0], &*both[3]), ("all.f0=v0", "all_2.f0=v0"));

    // Nor is a page that is there twice one that changes with the other.
    let twice = loaded(&picked(&file, "1,1"));
    assert_eq!(filled(&twice), ["all.f0=v0", "all_f0=v0"]);
    let page = |index: usize| at(&twice, notes(&twice, index)[0], &["P"]);
    assert_eq!(
        page(1),
        twice.get_object(leaves(&twice)[1]).expect("a page")
    );
}

#[test]
fn files_are_put_together_in_their_order() {
    let (one, two) = (three(), file_of(&["four", "five"]));
    let sources: [(&str, &[u8]); 3] = [("b.pdf", &two), ("a.pdf", &one), ("b.pdf", &two)];
    let trial = made(&What::Merged, &sources, None);
    assert_eq!(trial.names(), ["b_merged.pdf"]);
    assert_eq!((trial.made.len(), trial.made[0].source), (1, 0));
    let said = said(&trial.only(), None);
    assert_eq!(
        said,
        ["four", "five", "one", "two", "three", "four", "five"]
    );
}

#[test]
fn one_that_does_not_open_ends_the_putting_together() {
    let one = three();
    let sources: [(&str, &[u8]); 2] = [("a.pdf", &one), ("b.pdf", b"%PDF-1.4 nothing")];
    let why = ask(&What::Merged, &sources, None).err();
    assert_eq!(why, Some(NotMade::Broken));
}

#[test]
fn layers_stay_as_they_were() {
    let layer = |make: &mut Make, pages: &[usize], base: &str| {
        let shown = make.object("<< /Type /OCG /Name (shown) >>");
        let hidden = make.object("<< /Type /OCG /Name (hidden) >>");
        let note = format!("<< /Subtype /Stamp /Rect [0 0 9 9] /OC {hidden} 0 R >>");
        add(make, pages[0], &format!("/Annots [{note}]"));
        let _ = write!(
            make.root,
            "/OCProperties << /OCGs [{shown} 0 R {hidden} 0 R] /D << {} >> >>",
            base.replace("SHOWN", &format!("{shown} 0 R"))
                .replace("HIDDEN", &format!("{hidden} 0 R"))
        );
    };
    let one = file_with(&["one"], |make, pages| {
        layer(make, pages, "/OFF [HIDDEN] /Order [SHOWN]");
    });
    let two = file_with(&["two"], |make, pages| {
        layer(make, pages, "/BaseState /OFF /ON [SHOWN]");
    });
    let both = made(&What::Merged, &[("a.pdf", &one), ("b.pdf", &two)], None);
    let both = loaded(&both.only());
    let root = both.catalog().expect("a root");
    let list = |keys: &[&str]| at(&both, root, keys).as_array().expect("a list").clone();
    assert_eq!(list(&["OCProperties", "OCGs"]).len(), 4);
    let hidden = [0, 1].map(|page| notes(&both, page)[0].get(b"OC").expect("a layer").clone());
    assert_eq!(list(&["OCProperties", "D", "OFF"]), hidden);
}

#[test]
fn what_is_about_the_file_goes_with_its_pages_only() {
    let file = file_with(&["one", "two"], |make, _| {
        let attached = make.stream("/Type /EmbeddedFile", b"attached");
        let _ = write!(
            make.root,
            "/Lang (ko) /OpenAction [3 0 R /Fit] /StructTreeRoot << /Type /StructTreeRoot >> \
             /Names << /EmbeddedFiles << /Names [(n) << /Type /Filespec /F (n) /EF << /F \
             {attached} 0 R >> >>] >> >>"
        );
    });
    let document = loaded(&picked(&file, "1"));
    let root = document.catalog().expect("a root");
    assert!(root.has(b"Lang"));
    for gone in ["OpenAction", "StructTreeRoot", "Names"] {
        assert!(!root.has(gone.as_bytes()), "{gone}");
    }
    // Of files as a whole, what is attached to them is a part.
    let both = made(&What::Merged, &[("a.pdf", &file), ("b.pdf", &file)], None);
    let both = loaded(&both.only());
    let root = both.catalog().expect("a root");
    let files = at(&both, root, &["Names", "EmbeddedFiles", "Names"]);
    let files = files.as_array().expect("a list");
    let names: Vec<&[u8]> = files
        .iter()
        .step_by(2)
        .map(|name| name.as_str().expect("a text"))
        .collect();
    assert_eq!(names, [&b"n"[..], b"n_2"]);
}
