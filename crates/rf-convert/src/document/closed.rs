//! Pictures of a document that show other files.
//!
//! An SVG may show a picture by its place on a disk. `rhwp` has the pages drawn by `usvg` as that comes,
//! which opens any place it is told: a document could bring the pictures of its reader into the PDF file
//! that goes back to its writer, or have Windows ask a server for one. So the places are taken out of the
//! pictures before anything is drawn ([`close`]), and no page is drawn that still names one
//! ([`is_closed`]): pictures of other kinds become SVGs too.

use std::ops::Range;

use data_url::DataUrl;
use rhwp::model::bin_data::BinDataBytes;
use rhwp::model::document::Document;
// The version that `usvg` reads the same texts with: what this cannot read, that shows nothing of.
use roxmltree::ParsingOptions;

/// The largest picture that is looked at, which is the largest that `rhwp` reads.
const LARGEST: usize = 256 * 1024 * 1024;
/// How deep SVGs may lie in each other.
const DEEPEST: usize = 8;
/// What stands in the place of what is taken out: something with nothing in it.
const NOTHING: &str = "data:,";
const EMPTY: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>";

/// Takes the places of other files out of the pictures of `document`.
pub(super) fn close(document: &mut Document) {
    for picture in &mut document.bin_data_content {
        let bytes = picture.data.load_limited_shared(LARGEST);
        if let Some(closed) = bytes.and_then(|bytes| closed(&bytes)) {
            picture.data = BinDataBytes::Loaded(closed.into_bytes());
        }
    }
}

/// `picture` without the places of other files; `None` when it has none.
fn closed(picture: &[u8]) -> Option<String> {
    let begin = picture.strip_prefix(b"\xef\xbb\xbf").unwrap_or(picture);
    if !begin.trim_ascii_start().starts_with(b"<") {
        return None;
    }
    let mut text = std::str::from_utf8(picture).ok()?.to_owned();
    let places = places(&text, 0);
    if places.is_empty() {
        return None;
    }
    for place in places.into_iter().rev() {
        text.replace_range(place, NOTHING);
    }
    if !is_closed(&text) {
        EMPTY.clone_into(&mut text);
    }
    Some(text)
}

/// Whether `svg` shows no other file.
pub(super) fn is_closed(svg: &str) -> bool {
    places(svg, 0).is_empty()
}

/// Where in `svg`, which lies `deep` in others, the places of other files stand, in their order.
fn places(svg: &str, deep: usize) -> Vec<Range<usize>> {
    let options = ParsingOptions {
        allow_dtd: true,
        ..ParsingOptions::default()
    };
    let Ok(document) = roxmltree::Document::parse_with_options(svg, options) else {
        return Vec::new();
    };
    let mut places = Vec::new();
    for node in document.descendants() {
        let name = node.tag_name().name();
        if name != "image" && name != "feImage" {
            continue;
        }
        for link in node.attributes().filter(|link| link.name() == "href") {
            // A filter may take something of the same drawing.
            let is_own = name == "feImage" && link.value().starts_with('#');
            if !is_own && !is_inside(link.value(), deep) {
                places.push(link.range_value());
            }
        }
    }
    // What a text of its own stands for is there as often as that is used.
    places.sort_unstable_by_key(|place| place.start);
    places.dedup();
    places
}

/// Whether `link` holds the picture itself, and that shows no other file.
fn is_inside(link: &str, deep: usize) -> bool {
    let Ok(link) = DataUrl::process(link) else {
        return false;
    };
    let kind = link.mime_type();
    if kind.type_ != "image" || kind.subtype != "svg+xml" {
        return true;
    }
    let Ok((bytes, _)) = link.decode_to_vec() else {
        return true;
    };
    // One that is packed is not looked into: no program writes one there.
    let is_packed = bytes.starts_with(b"\x1f\x8b");
    let text = std::str::from_utf8(&bytes);
    !is_packed && deep < DEEPEST && text.is_ok_and(|text| places(text, deep + 1).is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(href: &str) -> String {
        let spaces =
            "xmlns=\"http://www.w3.org/2000/svg\" xmlns:l=\"http://www.w3.org/1999/xlink\"";
        format!("<svg {spaces}><rect width=\"9\"/><image width=\"9\" {href}/></svg>")
    }

    /// `text` as a link that holds it.
    fn held(text: &str) -> String {
        let bytes = text.bytes().map(|byte| format!("%{byte:02x}"));
        format!("data:image/svg+xml,{}", bytes.collect::<String>())
    }

    #[test]
    fn a_place_of_a_file_is_taken_out() {
        for place in [
            "/home/secret/a.png",
            "secret.png",
            "../secret/a.svg",
            r"\\server\secret\a.png",
            r"C:\secret\a.png",
            "//server/secret/a.png",
            "file:///secret/a.png",
            "http://server/secret.png",
            " \n/secret/a.png",
            "#secret",
            &held(&picture("href=\"/secret/a.png\"")),
            &held(&held(&picture("href=\"/secret/a.png\"")).replace("data", "secret")),
        ] {
            for name in ["href", "l:href"] {
                let picture = picture(&format!("{name}=\"{place}\""));
                assert!(!is_closed(&picture) || place.starts_with("data"), "{place}");
                let Some(closed) = closed(picture.as_bytes()) else {
                    assert!(is_closed(&picture), "{place}");
                    continue;
                };
                assert!(is_closed(&closed), "{place}");
                assert!(!closed.contains("secret"), "{closed}");
                assert!(closed.contains("<rect"), "the rest of it is gone");
            }
        }
    }

    #[test]
    fn a_place_that_a_name_stands_for_is_taken_out() {
        let link = picture("href=\"&place;\"");
        let value = format!("<!DOCTYPE svg [<!ENTITY place \"/secret\">]>{link}");
        let whole = format!(
            "<!DOCTYPE svg [<!ENTITY all \"<image href='/secret'/>\">]>{}",
            picture("").replace("</svg>", "&all;&all;</svg>")
        );
        for picture in [value, whole] {
            assert!(!is_closed(&picture));
            let closed = closed(picture.as_bytes()).expect("it is another");
            assert!(is_closed(&closed), "{closed}");
        }
    }

    #[test]
    fn what_is_in_a_picture_itself_stays() {
        let inner = held(&picture("href=\"data:image/png,a\""));
        for link in [
            "href=\"data:image/png;base64,aGVsbG8=\"",
            "",
            &format!("href=\"{inner}\""),
        ] {
            assert_eq!(closed(picture(link).as_bytes()), None, "{link}");
        }
        let filter = "<svg><filter><feImage href=\"#a\"/></filter></svg>";
        assert_eq!(closed(filter.as_bytes()), None);
        for other in [&b""[..], b"\x89PNG", b"<", b"<svg", b"<svg>\xff</svg>"] {
            assert_eq!(closed(other), None);
        }
    }

    #[test]
    fn pictures_in_pictures_come_to_an_end() {
        let mut picture = picture("href=\"data:image/png,a\"");
        for _ in 0..4 {
            picture = self::picture(&format!("href=\"{}\"", held(&picture)));
        }
        assert!(is_closed(&picture));
        let packed = self::picture("href=\"data:image/svg+xml;base64,H4sIAAAA\"");
        assert!(!is_closed(&packed));
    }
}
