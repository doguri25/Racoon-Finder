//! Comparing names the way a file system does (I18N-04): one that ignores case, and one that
//! also ignores the Unicode form of a name (NFC or NFD).
//!
//! This is the one place where names are folded. The jobs' pre-flight check and their path
//! comparisons, the local provider's case-only rename guard and its watch check for one file
//! reported under two names, and the UI's navigation sync, path field completion, remembered
//! folder views and pattern selection all go through it, each with the rule of its own system.

use std::borrow::Cow;
use std::ffi::{OsStr, OsString};
use std::path::Component;

use rf_core::{Os, VPath};
use unicode_normalization::char::{canonical_combining_class, compose};
use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};

/// How a file system tells two names of one folder apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NameFolding {
    /// Every spelling is a name of its own: case and Unicode form count (Linux file systems).
    Exact,
    /// Names that differ only in case are one name (NTFS, `ReFS`, FAT, exFAT, a share).
    Case,
    /// Names that differ only in case or in their Unicode form are one name (APFS, HFS+): the
    /// syllable `한` composed (NFC) and decomposed into its jamo (NFD) is one name there.
    CaseAndForm,
}

impl NameFolding {
    /// The rule of the usual local volumes of `os`: [`NameFolding::Case`] on Windows (NTFS),
    /// [`NameFolding::CaseAndForm`] on macOS (APFS), and [`NameFolding::Exact`] elsewhere.
    pub const fn of(os: Os) -> NameFolding {
        match os {
            Os::Windows => NameFolding::Case,
            Os::MacOs => NameFolding::CaseAndForm,
            Os::Other => NameFolding::Exact,
        }
    }

    /// Whether names that differ only in case are one name.
    pub const fn ignores_case(self) -> bool {
        !matches!(self, NameFolding::Exact)
    }

    /// Whether names that differ only in their Unicode form (NFC or NFD) are one name.
    pub const fn ignores_form(self) -> bool {
        matches!(self, NameFolding::CaseAndForm)
    }

    /// This rule with case not counting either: [`NameFolding::Case`] in place of
    /// [`NameFolding::Exact`], the others as they are. For a comparison that ignores case on
    /// every system, such as a search the user types, and the Unicode form where this rule does.
    #[must_use]
    pub const fn ignoring_case(self) -> NameFolding {
        match self {
            NameFolding::Exact => NameFolding::Case,
            other => other,
        }
    }
}

/// The text of `name` in the one Unicode form `folding` compares it in: composed to NFC where
/// the form does not count ([`NameFolding::ignores_form`]), else as it is. A name that is not
/// Unicode is its lossy text. Case is kept: this is for a comparison whose case rule is its
/// own, as a pattern's is.
pub fn name_text(name: &OsStr, folding: NameFolding) -> Cow<'_, str> {
    let text = name.to_string_lossy();
    // The quick check needs no composition; a text it cannot settle is composed once.
    if folding.ignores_form() && is_nfc_quick(text.chars()) != IsNormalized::Yes {
        Cow::Owned(text.nfc().collect())
    } else {
        text
    }
}

/// `name` folded by `folding`: a key that two names share when a file system of that rule takes
/// them for one. It is [`name_text`] (NFC where the form does not count), lower-cased where
/// case does not count ([`NameFolding::ignores_case`]). A simple lower-casing, not a full case
/// folding: `ß` and `SS` stay different names.
pub fn fold_name(name: &OsStr, folding: NameFolding) -> String {
    let text = name_text(name, folding);
    if folding.ignores_case() {
        text.to_lowercase()
    } else {
        text.into_owned()
    }
}

/// A key that two names share when any file system may take them for one: case does not count, neither
/// that of one letter for two (`ß` and `SS`) nor of a final sigma, nor any form of a letter. Two names of
/// one key may well be two items: it only finds what is to be looked at.
pub fn loosest_name(name: &OsStr) -> String {
    let text = name.to_string_lossy();
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let text: String = text.nfkc().collect();
    text.to_uppercase().to_lowercase().nfkc().collect()
}

/// Whether `path` is `folder` or something in it on a file system that tells names apart by `folding`:
/// a folder that the user typed in small letters is the same one there. A link that leads there is not
/// followed. Of addresses that are not local every letter counts.
pub fn is_within(path: &VPath, folder: &VPath, folding: NameFolding) -> bool {
    if path.starts_with(folder) {
        return true;
    }
    let (Some(path), Some(folder)) = (path.as_local(), folder.as_local()) else {
        return false;
    };
    let mut parts = path.components();
    let same = |one: Component<'_>, other: Component<'_>| {
        fold_name(one.as_os_str(), folding) == fold_name(other.as_os_str(), folding)
    };
    folding.ignores_case()
        && folder
            .components()
            .all(|part| parts.next().is_some_and(|other| same(part, other)))
}

/// `name` with its split letters joined: the jamo of a Hangul syllable (`ㅎㅏㄴ` as macOS writes `한`)
/// and the marks after a letter. `None` when nothing in it is split, or when it is not Unicode.
///
/// It only joins. NFC takes some whole characters for others too, a compatibility ideograph (U+F914)
/// for the usual one, say, which is another name to whoever gave it: those stay as they are. For
/// Hangul the two are the same.
pub fn composed(name: &OsStr) -> Option<OsString> {
    let text = name.to_str()?;
    if text.is_ascii() || is_nfc_quick(text.chars()) == IsNormalized::Yes {
        return None;
    }
    let mut out: Vec<char> = Vec::with_capacity(text.len() / 3);
    // Where in `out` the letter is that a mark joins, and the class of the last mark after it that
    // stayed: one of the same class or a lower one is in the way.
    let mut letter: Option<usize> = None;
    let mut in_the_way: Option<u8> = None;
    let mut joined = false;
    for c in text.chars() {
        let class = canonical_combining_class(c);
        if let Some(at) = letter
            && in_the_way.is_none_or(|last| last < class)
            && let Some(whole) = compose(out[at], c)
        {
            out[at] = whole;
            joined = true;
            continue;
        }
        if class == 0 {
            letter = Some(out.len());
            in_the_way = None;
        } else {
            in_the_way = Some(class);
        }
        out.push(c);
    }
    joined.then(|| out.into_iter().collect::<String>().into())
}

/// The ways to write `name` that macOS takes for one: as it is, with its split letters joined
/// ([`composed`]), and with all of them split. A program may name a file in one form that its folder
/// holds in another.
pub fn spellings(name: &OsStr) -> Vec<OsString> {
    let mut all = vec![name.to_os_string()];
    let joined = composed(name);
    let split = name
        .to_str()
        .filter(|text| !text.is_ascii())
        .map(|text| text.nfd().collect::<String>().into());
    for other in joined.into_iter().chain(split) {
        if !all.contains(&other) {
            all.push(other);
        }
    }
    all
}

/// The rule the local provider's own guards compare two spellings by: case everywhere, as a
/// volume that ignores case may be mounted on any system (a file identity decides then), and
/// the Unicode form too on macOS, whose volumes ignore it.
pub(crate) const LOCAL_GUARD: NameFolding = NameFolding::of(Os::CURRENT).ignoring_case();

#[cfg(test)]
mod tests {
    use rf_core::Scheme;

    use super::*;

    /// 한글 composed (NFC) and decomposed (NFD).
    const NFC: &str = "한글.txt";
    const NFD: &str = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}.txt";

    fn fold(name: &str, folding: NameFolding) -> String {
        fold_name(OsStr::new(name), folding)
    }

    #[test]
    fn a_folder_holds_what_is_below_it_however_it_is_spelled() {
        let folder = VPath::local(std::env::temp_dir().join("Usb")).unwrap();
        let inside = |name: &str| {
            let above = std::env::temp_dir().join(name);
            VPath::local(above.join("a.txt")).unwrap()
        };
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            let folding = NameFolding::of(os);
            let same = folding.ignores_case();
            assert!(is_within(&folder, &folder, folding));
            assert!(is_within(&inside("Usb"), &folder, folding));
            assert_eq!(is_within(&inside("USB"), &folder, folding), same);
            assert!(!is_within(&inside("Usb 2"), &folder, folding));
            assert!(!is_within(&folder, &inside("Usb"), folding));
        }
        // An address has one spelling.
        let place = |folder: &str| VPath::new(Scheme::Remote, "nas", &[folder]).unwrap();
        let folding = NameFolding::of(Os::Windows);
        let inside = place("films").join("a.mp4").unwrap();
        assert!(is_within(&inside, &place("films"), folding));
        assert!(!is_within(&inside, &place("Films"), folding));
    }

    #[test]
    fn names_that_any_disk_may_take_for_one_have_one_loosest_name() {
        let loosest = |name: &str| loosest_name(OsStr::new(name));
        for (one, other) in [
            ("Report.txt", "REPORT.TXT"),
            ("Straße", "STRASSE"),
            (NFC, NFD),
            // ﬁ of one letter, and the wide A of East Asian text.
            ("\u{fb01}le", "file"),
            ("\u{ff21}", "a"),
            // Σ has two small letters.
            ("ΟΔΟΣ", "οδος"),
        ] {
            assert_eq!(loosest(one), loosest(other), "{one}");
        }
        assert_ne!(loosest("a.txt"), loosest("b.txt"));
        assert_ne!(loosest("resume"), loosest("résumé"));
    }

    #[test]
    fn a_name_is_spelled_in_the_forms_that_macos_takes_for_one() {
        let spelled = |name: &str| spellings(OsStr::new(name));
        assert_eq!(spelled("a.txt"), ["a.txt"]);
        assert_eq!(spelled(NFC), [NFC, NFD]);
        assert_eq!(spelled(NFD), [NFD, NFC]);
        // Half of it split, as a name typed after a split one is.
        let mixed = format!("{NFD}{NFC}");
        let (joined, split) = (format!("{NFC}{NFC}"), format!("{NFD}{NFD}"));
        assert_eq!(
            spelled(&mixed),
            [mixed.as_str(), joined.as_str(), split.as_str()]
        );
    }

    #[test]
    fn names_that_differ_only_in_case_fold_alike_where_case_does_not_count() {
        for folding in [NameFolding::Case, NameFolding::CaseAndForm] {
            assert_eq!(fold("B.TXT", folding), fold("b.txt", folding));
            assert_eq!(fold("ÜBER", folding), fold("über", folding));
            assert_ne!(fold("a.txt", folding), fold("b.txt", folding));
            // Lower-casing is not full case folding.
            assert_ne!(fold("straße", folding), fold("STRASSE", folding));
        }
        assert_ne!(
            fold("B.TXT", NameFolding::Exact),
            fold("b.txt", NameFolding::Exact)
        );
        assert_eq!(fold("B.TXT", NameFolding::Exact), "B.TXT");
    }

    #[test]
    fn the_two_unicode_forms_of_a_name_fold_alike_only_where_the_form_does_not_count() {
        assert_ne!(NFC, NFD);
        assert_eq!(
            fold(NFC, NameFolding::CaseAndForm),
            fold(NFD, NameFolding::CaseAndForm)
        );
        assert_eq!(fold(NFD, NameFolding::CaseAndForm), NFC);
        for folding in [NameFolding::Exact, NameFolding::Case] {
            assert_ne!(fold(NFC, folding), fold(NFD, folding), "{folding:?}");
        }
        // The text in the one form keeps its case.
        let upper = format!("{NFD}-A");
        assert_eq!(
            name_text(OsStr::new(&upper), NameFolding::CaseAndForm),
            format!("{NFC}-A")
        );
        assert_eq!(
            name_text(OsStr::new(&upper), NameFolding::Case),
            upper.as_str()
        );
    }

    fn joined(name: &str) -> Option<String> {
        composed(OsStr::new(name)).map(|name| name.into_string().unwrap())
    }

    #[test]
    fn jamo_are_joined() {
        assert_eq!(joined(NFD).as_deref(), Some(NFC));
        // With no last consonant, among what is whole already, and before a dot and a number.
        assert_eq!(
            joined("2026 \u{1102}\u{1161}\u{1105}\u{1161} 지도 (2).png").as_deref(),
            Some("2026 나라 지도 (2).png")
        );
        // A whole syllable without a last consonant, and that consonant.
        assert_eq!(joined("가\u{11a8}").as_deref(), Some("각"));
        // Old Hangul has no syllables of its own: it stays as it is, next to what is joined.
        let old = "\u{1112}\u{119e}\u{11ab}";
        assert_eq!(joined(old), None);
        assert_eq!(
            joined(&format!("{old}\u{1100}\u{1173}\u{11af}")),
            Some(format!("{old}글"))
        );
        // Letters that belong to no syllable: a vowel alone, two consonants.
        assert_eq!(joined("\u{1161}\u{11ab}"), None);
        assert_eq!(joined("\u{1112}\u{1112}"), None);
        assert_eq!(joined("ㅎㅏㄴ"), None);
    }

    #[test]
    fn marks_are_joined() {
        assert_eq!(joined("cafe\u{301}.txt").as_deref(), Some("café.txt"));
        assert_eq!(joined("\u{304b}\u{3099}").as_deref(), Some("\u{304c}"));
        // Two marks on one letter, as macOS orders them.
        assert_eq!(joined("Vie\u{323}\u{302}t").as_deref(), Some("Vi\u{1ec7}t"));
        // The second of two marks of one place does not go past the first.
        assert_eq!(joined("x\u{301}\u{301}"), None);
        assert_eq!(joined("e\u{301}\u{301}").as_deref(), Some("\u{e9}\u{301}"));
        // A mark with no letter before it.
        assert_eq!(joined("\u{301}a"), None);
    }

    #[test]
    fn what_is_whole_stays() {
        for name in [
            "",
            "a.txt",
            NFC,
            "é",
            "👨\u{200d}👩\u{200d}👧.png",
            // Characters that NFC takes for others: a compatibility ideograph, the Kelvin sign, a
            // letter that is never written whole.
            "\u{f914}",
            "\u{212a}",
            "\u{958}",
        ] {
            assert_eq!(joined(name), None, "{name:?}");
        }
        // Nor do they change where something else is joined.
        assert_eq!(
            joined(&format!("\u{f914}{NFD}")),
            Some(format!("\u{f914}{NFC}"))
        );
    }

    /// What the system writes split, this joins: the same as NFC but for what NFC changes besides.
    #[test]
    fn joining_what_was_split_gives_it_back() {
        let syllables: Vec<char> = ('가'..='힣').collect();
        for part in syllables.chunks(97) {
            let whole: String = part.iter().collect();
            let split: String = whole.nfd().collect();
            assert_eq!(joined(&split), Some(whole));
        }
        for whole in ["ÀÉÎÕÜ ñ ç", "Ångström", "ệ ở ữ", "がぎぐ パピプ", "й ё"]
        {
            let split: String = whole.nfd().collect();
            assert_eq!(joined(&split).as_deref(), Some(whole));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_is_no_text_is_left() {
        use std::os::unix::ffi::OsStrExt;
        let mut bytes = NFD.as_bytes().to_vec();
        bytes.push(0xff);
        assert_eq!(composed(OsStr::from_bytes(&bytes)), None);
    }

    #[test]
    fn each_system_has_the_rule_of_its_usual_volumes() {
        assert_eq!(NameFolding::of(Os::Windows), NameFolding::Case);
        assert_eq!(NameFolding::of(Os::MacOs), NameFolding::CaseAndForm);
        assert_eq!(NameFolding::of(Os::Other), NameFolding::Exact);
        assert_eq!(NameFolding::Exact.ignoring_case(), NameFolding::Case);
        assert_eq!(NameFolding::Case.ignoring_case(), NameFolding::Case);
        assert_eq!(
            NameFolding::CaseAndForm.ignoring_case(),
            NameFolding::CaseAndForm
        );
        // The local guards fold case everywhere, and the form on macOS.
        assert!(LOCAL_GUARD.ignores_case());
        assert_eq!(LOCAL_GUARD.ignores_form(), cfg!(target_os = "macos"));
    }
}
