//! The fonts of this computer that stand in for those a document names and does not bring.
//!
//! Without one, what draws the document leaves out all that is written in it and says that all went well.
//! So which fonts there are is looked at before.

use std::sync::LazyLock;

use fontdb::{Database, FaceInfo, Style};
use rhwp::renderer::render_font_family_chain;
use skrifa::{FontRef, MetadataProvider as _};

/// The first syllable of Hangul: a font that has it has the others.
pub(crate) const HANGUL: char = '가';

/// Whether `letter` is a syllable of Hangul.
pub(crate) fn is_hangul(letter: char) -> bool {
    ('\u{ac00}'..='\u{d7a3}').contains(&letter)
}

/// Those of the systems, and those that people put there, the best first.
const SERIF: [&str; 6] = [
    "Batang",
    "AppleMyungjo",
    "Noto Serif CJK KR",
    "Noto Serif KR",
    "NanumMyeongjo",
    "UnBatang",
];
const PLAIN: [&str; 6] = [
    "Malgun Gothic",
    "Apple SD Gothic Neo",
    "Noto Sans CJK KR",
    "Noto Sans KR",
    "NanumGothic",
    "UnDotum",
];
const FIXED: [&str; 4] = [
    "D2Coding",
    "NanumGothicCoding",
    "GulimChe",
    "Noto Sans Mono CJK KR",
];

static FONTS: LazyLock<Database> = LazyLock::new(|| {
    let mut fonts = Database::new();
    fonts.load_system_fonts();
    fonts
});

/// The names of three fonts, which may be one and the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fonts {
    pub serif: String,
    pub plain: String,
    pub fixed: String,
}

/// Fonts of this computer that have `letter`; `None` when no font has it.
pub(crate) fn that_have(letter: char) -> Option<Fonts> {
    chosen(&FONTS, letter)
}

/// Whether this computer has a font of that name.
pub(crate) fn is_here(name: &str) -> bool {
    named(&FONTS, name).next().is_some()
}

/// Which of `found`, which have `letter`, stands in for the font `name` of a 한글 document. `None` when
/// that one is here, or another that `rhwp` knows for it.
///
/// Before what it is given for the rest, `rhwp` takes a font of small pictures, which most computers have.
/// Those have digits too, and one of them is made of dots: no text can be drawn with it in a PDF.
pub(crate) fn in_place_of<'a>(name: &str, found: &'a Fonts, letter: char) -> Option<&'a str> {
    stand_in(&FONTS, name, found, letter)
}

fn stand_in<'a>(fonts: &Database, name: &str, found: &'a Fonts, letter: char) -> Option<&'a str> {
    let known = render_font_family_chain(name);
    let mut known = known.split(',').map(|it| it.trim_matches('\''));
    let kind = known.clone().next_back();
    let is_known = named(fonts, name).next().is_some()
        || known
            .by_ref()
            .take_while(|it| !it.ends_with("Emoji"))
            .find_map(|it| named(fonts, it).next())
            .is_some_and(|face| has(fonts, face, letter));
    (!is_known).then_some(match kind {
        Some("serif") => &found.serif,
        Some("monospace") => &found.fixed,
        _ => &found.plain,
    })
}

fn named<'a>(fonts: &'a Database, name: &str) -> impl Iterator<Item = &'a FaceInfo> {
    let is_it = move |face: &&FaceInfo| face.families.iter().any(|(it, _)| it == name);
    fonts.faces().filter(is_it)
}

fn has(fonts: &Database, face: &FaceInfo, letter: char) -> bool {
    let look = |bytes: &[u8], index| {
        let font = FontRef::from_index(bytes, index).ok()?;
        font.charmap().map(letter)
    };
    fonts.with_face_data(face.id, look).flatten().is_some()
}

fn chosen(fonts: &Database, letter: char) -> Option<Fonts> {
    let has = |face: &&FaceInfo| has(fonts, face, letter);
    let known = |names: &[&str]| names.iter().find_map(|name| named(fonts, name).find(has));
    let (serif, plain) = (known(&SERIF), known(&PLAIN));
    // An upright one before a slanted one, and neither thin nor bold.
    let any = || {
        // One of macOS says of itself that it has every letter, and draws a box for each.
        let is_one = |face: &&FaceInfo| !face.post_script_name.contains("LastResort");
        let mut faces: Vec<_> = fonts.faces().filter(is_one).collect();
        faces.sort_by_key(|it| (it.style != Style::Normal, it.weight.0.abs_diff(400)));
        faces.into_iter().find(has)
    };
    let one = plain.or(serif).or_else(any)?;
    let name = |face: &FaceInfo| Some(face.families.first()?.0.clone());
    Some(Fonts {
        serif: name(serif.unwrap_or(one))?,
        plain: name(plain.unwrap_or(one))?,
        fixed: name(known(&FIXED).unwrap_or(one))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_font_is_chosen_for_what_it_has() {
        assert_eq!(chosen(&Database::new(), 'A'), None);
        // The machines that run this have one for Latin letters at least.
        let latin = that_have('A').expect("a font");
        let is_there = |name: &String| {
            let mut faces = FONTS.faces();
            faces.any(|face| face.families.iter().any(|(it, _)| it == name))
        };
        assert!(
            [&latin.serif, &latin.plain, &latin.fixed]
                .into_iter()
                .all(is_there)
        );
    }

    /// A font for Latin letters: each of the systems has one of these.
    fn latin() -> &'static FaceInfo {
        ["DejaVu Sans", "Liberation Sans", "Helvetica", "Arial"]
            .iter()
            .find_map(|name| named(&FONTS, name).next())
            .expect("a font")
    }

    #[test]
    fn a_font_without_the_letter_is_not_chosen() {
        let mut fonts = Database::new();
        fonts.load_font_source(latin().source.clone());
        assert!(chosen(&fonts, 'A').is_some());
        assert_eq!(chosen(&fonts, HANGUL), None);
    }

    /// A computer with fonts of these names, which have Latin letters and no Hangul.
    fn with(names: &[&str]) -> Database {
        let mut fonts = Database::new();
        for name in names {
            let mut face = latin().clone();
            for family in &mut face.families {
                family.0 = (*name).to_owned();
            }
            fonts.push_face_info(face);
        }
        fonts
    }

    #[test]
    fn a_font_that_is_not_here_is_not_drawn_with_pictures() {
        let found = Fonts {
            serif: "S".to_owned(),
            plain: "P".to_owned(),
            fixed: "F".to_owned(),
        };
        let pictures = with(&["Noto Color Emoji", "Segoe UI Emoji"]);
        for (name, one) in [("함초롬바탕", "S"), ("휴먼고딕", "P"), ("굴림체", "F")] {
            assert_eq!(stand_in(&pictures, name, &found, 'A'), Some(one), "{name}");
        }
    }

    #[test]
    fn a_font_that_is_here_stays_and_so_does_one_that_is_known_for_it() {
        let found = that_have('A').expect("a font");
        let in_place = |here: &[&str], letter| {
            let fonts = with(here);
            stand_in(&fonts, "함초롬바탕", &found, letter).map(str::to_owned)
        };
        assert_eq!(in_place(&["함초롬바탕", "Noto Color Emoji"], HANGUL), None);
        assert_eq!(in_place(&["Batang", "Noto Color Emoji"], 'A'), None);
        // The one that is known has not what is written.
        let serif = Some(found.serif.clone());
        assert_eq!(in_place(&["Batang", "Noto Color Emoji"], HANGUL), serif);
    }
}
