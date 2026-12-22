//! The names in an archive: which encoding they are in (ARC-06), and what of a name is a path
//! inside the archive (ARC-07).

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{BIG5, EUC_KR, Encoding, GBK, SHIFT_JIS};
use rf_core::Os;
use unicode_normalization::UnicodeNormalization;

/// How deep an item can lie: a list that nests deeper keeps its last folders in one name.
const MAX_DEPTH: usize = 200;

/// The encoding of the names that an archive keeps as bytes, without saying in which.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NameEncoding {
    /// The one they are most likely in ([`NameEncoding::guess`]).
    #[default]
    Auto,
    Utf8,
    /// CP949 (Windows' EUC-KR, with every syllable).
    Korean,
    /// `Shift_JIS`.
    Japanese,
    /// GBK.
    ChineseSimplified,
    /// Big5.
    ChineseTraditional,
    /// CP437, the encoding the format of a zip names.
    Western,
}

/// The characters of CP437 from 0x80 on.
const CP437: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";

/// How many bytes of names a guess looks at.
const GUESS_BYTES: usize = 1 << 20;

impl NameEncoding {
    /// The encoding of `names`, the names of one archive that it keeps as bytes. All of them
    /// tell more than one does, and a program that packs writes them all in one encoding.
    ///
    /// UTF-8 when each of them is that; else Korean when what CP949 makes of them is nearly all
    /// everyday Korean (this app's users get their old zips from Korean Windows, and a guess by
    /// frequency alone needs more text than a few names have); else what `chardetng` finds.
    pub(crate) fn guess<'a>(names: impl Iterator<Item = &'a [u8]>) -> NameEncoding {
        let mut text = Vec::new();
        let mut utf8 = true;
        for name in names.filter(|name| !name.is_ascii()) {
            utf8 &= std::str::from_utf8(name).is_ok();
            text.extend_from_slice(name);
            text.push(b'\n');
            if text.len() > GUESS_BYTES {
                break;
            }
        }
        if utf8 {
            return NameEncoding::Utf8;
        }
        if reads_korean(&text) {
            return NameEncoding::Korean;
        }
        let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
        detector.feed(&text, true);
        let found = detector.guess(None, Utf8Detection::Deny);
        [
            NameEncoding::Korean,
            NameEncoding::Japanese,
            NameEncoding::ChineseSimplified,
            NameEncoding::ChineseTraditional,
        ]
        .into_iter()
        .find(|each| each.table() == Some(found))
        .unwrap_or(NameEncoding::Western)
    }

    fn table(self) -> Option<&'static Encoding> {
        match self {
            NameEncoding::Korean => Some(EUC_KR),
            NameEncoding::Japanese => Some(SHIFT_JIS),
            NameEncoding::ChineseSimplified => Some(GBK),
            NameEncoding::ChineseTraditional => Some(BIG5),
            NameEncoding::Auto | NameEncoding::Utf8 | NameEncoding::Western => None,
        }
    }

    /// `name` as text. A byte that means nothing in the encoding is `U+FFFD`.
    pub(crate) fn read(self, name: &[u8]) -> String {
        if name.is_ascii() {
            return String::from_utf8_lossy(name).into_owned();
        }
        if let Some(table) = self.table() {
            return table.decode_without_bom_handling(name).0.into_owned();
        }
        match self {
            NameEncoding::Western => {
                let high: Vec<char> = CP437.chars().collect();
                name.iter()
                    .map(|&byte| match byte.checked_sub(0x80) {
                        Some(at) => high[usize::from(at)],
                        None => char::from(byte),
                    })
                    .collect()
            }
            _ => String::from_utf8_lossy(name).into_owned(),
        }
    }
}

/// Whether `text` is Korean in CP949: every pair of bytes means something, and nine of ten are
/// among the 2,350 everyday syllables (rows 0xB0 to 0xC8 of KS X 1001). Japanese and Chinese
/// bytes read as CP949 give hanja, rare syllables and pairs that mean nothing.
fn reads_korean(text: &[u8]) -> bool {
    let (mut everyday, mut others) = (0_usize, 0_usize);
    let mut at = 0;
    while at < text.len() {
        if text[at].is_ascii() {
            at += 1;
            continue;
        }
        let Some(pair) = text.get(at..at + 2) else {
            return false;
        };
        if EUC_KR
            .decode_without_bom_handling_and_without_replacement(pair)
            .is_none()
        {
            return false;
        }
        if (0xB0..=0xC8).contains(&pair[0]) && pair[1] >= 0xA1 {
            everyday += 1;
        } else {
            others += 1;
        }
        at += 2;
    }
    everyday > 0 && everyday >= others * 9
}

/// How the names of an archive become paths in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rules {
    pub(crate) os: Os,
    /// Whether `\` parts two names, as `/` does: in the formats that come from Windows.
    pub(crate) backslash: bool,
    /// Whether a name is composed (NFC).
    pub(crate) compose: bool,
}

/// The names on the way to the item that an archive calls `name`, from its root: each is one
/// plain name, whatever `name` says (ARC-07).
///
/// The root a path starts at is left out (`/etc/x` is `etc/x`, `C:\x` is `x`), and so is `.`; a
/// `..` becomes `_`, so that no item gets out of the archive and none goes missing. A character
/// no name can have here becomes `_` as well, as does what Windows takes for a device or drops
/// from the end of a name. Empty for a name with nothing in it.
pub(crate) fn path_in(name: &str, rules: Rules) -> Vec<String> {
    let parts = name.split(|c| c == '/' || (c == '\\' && rules.backslash));
    let mut path: Vec<String> = Vec::new();
    for (at, part) in parts.enumerate() {
        let drive = matches!(part.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic());
        if part.is_empty() || part == "." || (at == 0 && drive) {
            continue;
        }
        let part = plain(part, rules);
        if path.len() < MAX_DEPTH {
            path.push(part);
        } else if let Some(last) = path.last_mut() {
            last.push('_');
            last.push_str(&part);
        }
    }
    path
}

/// `part` as a name that can be: see [`path_in`].
fn plain(part: &str, rules: Rules) -> String {
    if part == ".." {
        return "_".to_owned();
    }
    let windows = rules.os == Os::Windows;
    let safe = |c: char| match c {
        '\0'..='\u{1f}' | '/' => '_',
        '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*' if windows => '_',
        c => c,
    };
    let mut name: String = if rules.compose {
        part.nfc().map(safe).collect()
    } else {
        part.chars().map(safe).collect()
    };
    if windows {
        if name.ends_with(['.', ' ']) {
            name.pop();
            name.push('_');
        }
        if is_device(&name) {
            name.insert(0, '_');
        }
    }
    name
}

/// Whether Windows takes `name` for a device, whatever its extension.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let numbered = |prefix: &str| {
        stem.get(..3)
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
            && matches!(
                &stem[3..],
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
    };
    ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
        || numbered("COM")
        || numbered("LPT")
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINUX: Rules = Rules {
        os: Os::Other,
        backslash: true,
        compose: false,
    };
    const WINDOWS: Rules = Rules {
        os: Os::Windows,
        ..LINUX
    };

    fn bytes(table: &'static Encoding, names: &[&str]) -> Vec<Vec<u8>> {
        names
            .iter()
            .map(|name| {
                let (bytes, _, lost) = table.encode(name);
                assert!(!lost, "{name}");
                bytes.into_owned()
            })
            .collect()
    }

    fn guess(names: &[Vec<u8>]) -> NameEncoding {
        NameEncoding::guess(names.iter().map(Vec::as_slice))
    }

    #[test]
    fn the_encoding_of_the_names_is_told_by_all_of_them() {
        for (table, names, expected) in [
            (
                EUC_KR,
                &["보고서.txt", "2024년 회의록/3월.hwp"][..],
                NameEncoding::Korean,
            ),
            (EUC_KR, &["새 폴더/"], NameEncoding::Korean),
            (
                SHIFT_JIS,
                &["資料/テスト.txt", "はじめに.txt", "写真/夏休み.jpg"],
                NameEncoding::Japanese,
            ),
            (
                GBK,
                &[
                    "新建文件夹/说明.txt",
                    "照片/我们的旅行.jpg",
                    "使用说明书.doc",
                ],
                NameEncoding::ChineseSimplified,
            ),
            (
                BIG5,
                &[
                    "新增資料夾/說明.txt",
                    "照片/我們的旅行.jpg",
                    "使用說明書.doc",
                ],
                NameEncoding::ChineseTraditional,
            ),
        ] {
            let packed = bytes(table, names);
            assert_eq!(guess(&packed), expected, "{names:?}");
            for (name, bytes) in names.iter().zip(&packed) {
                assert_eq!(expected.read(bytes), **name);
            }
        }
        let utf8 = [
            "보고서.txt".as_bytes().to_vec(),
            "ascii.txt".as_bytes().to_vec(),
        ];
        assert_eq!(guess(&utf8), NameEncoding::Utf8);
        assert_eq!(guess(&[]), NameEncoding::Utf8);
        // A Western name is what the format says it is.
        assert_eq!(NameEncoding::Western.read(b"caf\x82.txt"), "café.txt");
        assert_eq!(CP437.chars().count(), 128);
        // Rare syllables (CP949 alone has them) among everyday ones.
        assert_eq!(
            guess(&bytes(EUC_KR, &["똠방각하의 하루 이야기 모음.txt"])),
            NameEncoding::Korean
        );
    }

    #[test]
    fn a_name_never_leads_out() {
        let path = |name: &str| path_in(name, LINUX).join("/");
        assert_eq!(path("docs/a.txt"), "docs/a.txt");
        assert_eq!(path("./docs//a.txt"), "docs/a.txt");
        assert_eq!(path("../../a"), "_/_/a");
        assert_eq!(path("/etc/passwd"), "etc/passwd");
        assert_eq!(path(r"C:\Windows\x.dll"), "Windows/x.dll");
        assert_eq!(path("C:/x"), "x");
        assert_eq!(path(r"a\..\..\b"), "a/_/_/b");
        assert_eq!(path("a\0b/c\nd"), "a_b/c_d");
        assert_eq!(path("..."), "...", "a name like any other here");
        assert_eq!(path("/"), "");
        assert_eq!(path(""), "");
        assert_eq!(
            path_in(
                r"a\b",
                Rules {
                    backslash: false,
                    ..LINUX
                }
            ),
            [r"a\b"]
        );
    }

    #[test]
    fn a_name_windows_cannot_have_is_changed_there() {
        let path = |name: &str| path_in(name, WINDOWS).join("/");
        assert_eq!(path("a:b?.txt"), "a_b_.txt");
        assert_eq!(path("CON"), "_CON");
        assert_eq!(path("docs/aux.txt"), "docs/_aux.txt");
        assert_eq!(path("com1 .log/COM10"), "_com1 .log/COM10");
        assert_eq!(path("end."), "end_");
        assert_eq!(path("end "), "end_");
        assert_eq!(path("..."), ".._");
    }

    #[test]
    fn a_decomposed_name_is_composed_when_asked() {
        let decomposed: String = "한글".nfd().collect();
        assert_eq!(
            path_in(&decomposed, LINUX),
            std::slice::from_ref(&decomposed)
        );
        let compose = Rules {
            compose: true,
            ..LINUX
        };
        assert_eq!(path_in(&decomposed, compose), ["한글"]);
    }

    #[test]
    fn a_bottomless_path_ends() {
        let deep = "a/".repeat(5_000);
        assert_eq!(path_in(&deep, LINUX).len(), MAX_DEPTH);
    }
}
