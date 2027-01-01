//! Names of files as bytes and as text. An old server writes them as the system it runs on did, which in
//! Korea is CP949, and does not say so.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;

use encoding_rs::EUC_KR;
use rf_vfs::composed;

use crate::profile::Names;

/// The longest name a server may have, in bytes. The longest any disk takes is a quarter of it.
pub(crate) const LONGEST: usize = 1_024;

/// Stands in a name for what cannot be read. What has it in it is shown, and cannot be written back.
const UNREADABLE: char = char::REPLACEMENT_CHARACTER;

/// How a server writes its names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Coding {
    Utf8,
    Cp949,
}

impl Coding {
    /// The name that `bytes` are. `None` when they are none, or would not be the same when they are written
    /// back: that would be another file.
    fn read(self, bytes: &[u8]) -> Option<String> {
        let text = match self {
            Self::Utf8 => std::str::from_utf8(bytes).ok()?.to_owned(),
            Self::Cp949 => {
                let (text, was_bad) = EUC_KR.decode_without_bom_handling(bytes);
                if was_bad {
                    return None;
                }
                text.into_owned()
            }
        };
        (self.write(&text)? == bytes).then_some(text)
    }

    /// Something to show for `bytes`, which are no name that could be written back.
    fn show(self, bytes: &[u8]) -> String {
        let text = match self {
            Self::Utf8 => String::from_utf8_lossy(bytes),
            Self::Cp949 => EUC_KR.decode_without_bom_handling(bytes).0,
        };
        let mut text = text.into_owned();
        if !text.contains(UNREADABLE) {
            text.push(UNREADABLE);
        }
        text
    }

    /// The bytes of the name `text`, where it has any.
    fn write(self, text: &str) -> Option<Vec<u8>> {
        if text.contains(UNREADABLE) {
            return None;
        }
        match self {
            Self::Utf8 => Some(text.as_bytes().to_vec()),
            Self::Cp949 => {
                // It has the syllables of Hangul, and not the letters they are split into.
                let joined = composed(OsStr::new(text));
                let joined = joined.as_deref().and_then(OsStr::to_str).unwrap_or(text);
                let (bytes, _, was_bad) = EUC_KR.encode(joined);
                (!was_bad).then(|| bytes.into_owned())
            }
        }
    }

    /// How the folder is written that `names` are in. `None` when they say nothing of it. All of them are
    /// written alike; where that makes no sense either way, it is the way that leaves fewer of them without.
    fn of<'a>(names: impl Iterator<Item = &'a [u8]> + Clone) -> Option<Coding> {
        let telling = names.filter(|name| !name.is_ascii());
        telling.clone().next()?;
        let bad = |coding: Coding| {
            let unread = telling.clone().filter(|name| coding.read(name).is_none());
            unread.count()
        };
        let as_utf8 = bad(Self::Utf8);
        if as_utf8 == 0 || as_utf8 < bad(Self::Cp949) {
            Some(Self::Utf8)
        } else {
            Some(Self::Cp949)
        }
    }
}

/// How one server writes its names, as far as that is known.
#[derive(Debug)]
pub(crate) struct Spelling {
    /// As the person or the server has said.
    told: Option<Coding>,
    /// As the first folder was that told.
    usual: Option<Coding>,
    /// The folders that are otherwise.
    others: HashMap<Vec<String>, Coding>,
    /// The folders that were looked at for nothing but this.
    looked_in: HashSet<Vec<String>>,
}

/// More folders that are written in another way than the others are not in earnest. Nor are more of those
/// that tell nothing kept.
const MOST_OTHERS: usize = 4_096;

impl Spelling {
    pub(crate) fn new(names: Names, says_utf8: bool) -> Spelling {
        Spelling {
            told: match names {
                Names::Utf8 => Some(Coding::Utf8),
                Names::Cp949 => Some(Coding::Cp949),
                Names::Auto => says_utf8.then_some(Coding::Utf8),
            },
            usual: None,
            others: HashMap::new(),
            looked_in: HashSet::new(),
        }
    }

    /// The server has said that its names are UTF-8. What a person said before goes for more.
    pub(crate) fn is_said_to_be_utf8(&mut self) {
        self.told.get_or_insert(Coding::Utf8);
    }

    /// The folder to list before the place `segments` can be written: one of its names is not of ASCII, and
    /// nothing told yet how such a name is written there. Everybody is sent there until somebody
    /// [`has_looked`](Self::has_looked).
    pub(crate) fn has_to_see<'a>(&self, segments: &'a [String]) -> Option<&'a [String]> {
        if self.told.or(self.usual).is_some() {
            return None;
        }
        let first = segments.iter().position(|name| !name.is_ascii())?;
        let dir = &segments[..first];
        (!self.looked_in.contains(dir)).then_some(dir)
    }

    /// The folder `dir` was listed for that. Where there is nothing but ASCII, the next list tells no more:
    /// what nothing tells of there is UTF-8. It says nothing of another folder.
    pub(crate) fn has_looked(&mut self, dir: &[String]) {
        if self.looked_in.len() >= MOST_OTHERS {
            self.looked_in.clear();
        }
        self.looked_in.insert(dir.to_vec());
    }

    /// Whether a list can be read name by name. Else all of it has to be there first.
    pub(crate) fn is_told(&self) -> bool {
        self.told.is_some()
    }

    /// Reads the names in the folder `dir`, and keeps in mind how they are written.
    pub(crate) fn read<'a>(
        &mut self,
        dir: &[String],
        names: impl Iterator<Item = &'a [u8]> + Clone,
    ) -> Vec<String> {
        let coding = self.told.unwrap_or_else(|| {
            let found = Coding::of(names.clone());
            if let Some(found) = found {
                self.learn(dir, found);
            }
            found.unwrap_or(Coding::Utf8)
        });
        let read = |name: &[u8]| coding.read(name).unwrap_or_else(|| coding.show(name));
        names.map(read).collect()
    }

    /// Reads `bytes`, which are in the folder `dir` and no name of an item in it: what a link leads to.
    pub(crate) fn show(&self, dir: &[String], bytes: &[u8]) -> String {
        let coding = self.coding_in(dir);
        coding.read(bytes).unwrap_or_else(|| coding.show(bytes))
    }

    fn learn(&mut self, dir: &[String], coding: Coding) {
        let usual = *self.usual.get_or_insert(coding);
        if usual == coding {
            self.others.remove(dir);
            return;
        }
        if self.others.len() >= MOST_OTHERS {
            self.others.clear();
        }
        self.others.insert(dir.to_vec(), coding);
    }

    /// The place `segments` as the server writes it. `None` when it cannot.
    pub(crate) fn write(&self, segments: &[String]) -> Option<Vec<Vec<u8>>> {
        let names = segments.iter().enumerate();
        names
            .map(|(at, name)| self.coding_in(&segments[..at]).write(name))
            .collect()
    }

    fn coding_in(&self, dir: &[String]) -> Coding {
        let other = || self.others.get(dir).copied();
        self.told
            .or_else(other)
            .or(self.usual)
            .unwrap_or(Coding::Utf8)
    }
}

/// Whether `name` is one of an item in a folder. A server that lies gives others, which would lead out of
/// the folder they are in. Neither coding has a `/` or a NUL as a part of another letter.
pub(crate) fn is_a_name(name: &[u8]) -> bool {
    !matches!(name, b"" | b"." | b"..") && !name.iter().any(|byte| matches!(byte, b'/' | b'\0'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cp949(text: &str) -> Vec<u8> {
        EUC_KR.encode(text).0.into_owned()
    }

    fn auto() -> Spelling {
        Spelling::new(Names::Auto, false)
    }

    fn read(spelling: &mut Spelling, dir: &str, names: &[Vec<u8>]) -> Vec<String> {
        spelling.read(&way(dir), names.iter().map(Vec::as_slice))
    }

    fn way(path: &str) -> Vec<String> {
        let names = path.split('/').filter(|name| !name.is_empty());
        names.map(str::to_owned).collect()
    }

    #[test]
    fn korean_names_in_cp949_are_read() {
        let names = [
            cp949("가정통신문.hwp"),
            cp949("똠방각하"),
            b"a.txt".to_vec(),
        ];
        let mut spelling = auto();
        let shown = read(&mut spelling, "", &names);
        assert_eq!(shown, ["가정통신문.hwp", "똠방각하", "a.txt"]);
        // They are written back as they came, in that folder and in others nobody has seen.
        for (name, bytes) in shown.iter().zip(&names) {
            assert_eq!(
                spelling.write(&way(name)).unwrap(),
                std::slice::from_ref(bytes)
            );
        }
        assert_eq!(
            spelling.write(&way("새 폴더/한글")).unwrap(),
            [cp949("새 폴더"), cp949("한글")]
        );
        // Said once and for all.
        let mut said = Spelling::new(Names::Cp949, true);
        assert!(said.is_told());
        assert_eq!(read(&mut said, "", &names), shown);
    }

    #[test]
    fn utf8_that_was_not_announced_is_found() {
        let names = ["수업.hwp".as_bytes().to_vec(), b"b".to_vec()];
        let mut spelling = auto();
        assert!(!spelling.is_told());
        assert_eq!(read(&mut spelling, "", &names), ["수업.hwp", "b"]);
        assert_eq!(spelling.write(&way("수업.hwp")).unwrap(), names[..1]);
        // And nothing is known of a server that has only names of ASCII.
        let mut spelling = auto();
        read(&mut spelling, "", &[b"a".to_vec()]);
        assert_eq!(spelling.write(&way("가")).unwrap(), ["가".as_bytes()]);
    }

    #[test]
    fn one_bad_name_makes_the_listing_cp949() {
        let names = [b"a".to_vec(), cp949("국어"), b"b".to_vec()];
        let mut spelling = auto();
        assert_eq!(read(&mut spelling, "", &names), ["a", "국어", "b"]);

        // One that somebody broke does not make all the others unreadable.
        let mut names = vec![b"caf\xE9".to_vec()];
        names.extend(["국어", "수학", "사회"].map(|name| name.as_bytes().to_vec()));
        let shown = read(&mut auto(), "", &names);
        assert_eq!(shown[1..], ["국어", "수학", "사회"]);
        assert!(shown[0].contains(UNREADABLE));
    }

    #[test]
    fn each_folder_is_written_as_it_was_read() {
        let mut spelling = auto();
        read(&mut spelling, "", &[cp949("옛 자료"), cp949("국어")]);
        read(&mut spelling, "옛 자료", &["새 글".as_bytes().to_vec()]);
        assert_eq!(
            spelling.write(&way("옛 자료/새 글/표")).unwrap(),
            [cp949("옛 자료"), "새 글".as_bytes().to_vec(), cp949("표")]
        );
        // It was changed on the server since.
        read(&mut spelling, "옛 자료", &[cp949("새 글")]);
        let written = spelling.write(&way("옛 자료/새 글")).unwrap();
        assert_eq!(written[1], cp949("새 글"));
    }

    #[test]
    fn a_name_that_cannot_be_written_back_is_refused() {
        let mut spelling = Spelling::new(Names::Utf8, false);
        let shown = read(&mut spelling, "", &[cp949("국어"), b"a".to_vec()]);
        assert!(shown[0].contains(UNREADABLE), "it is shown");
        assert_eq!(spelling.write(&way(&shown[0])), None);
        assert!(spelling.write(&way(&shown[1])).is_some());

        // No emoji in CP949, and nothing is put in its place.
        let spelling = Spelling::new(Names::Cp949, false);
        assert_eq!(spelling.write(&way("소풍 🎈.jpg")), None);
        assert_eq!(spelling.write(&way("가/소풍 🎈/나")), None);
    }

    #[test]
    fn every_name_that_is_read_leads_back_to_itself() {
        // All there is of two bytes, among them what CP949 has twice.
        for coding in [Coding::Utf8, Coding::Cp949] {
            for pair in 0..=u16::MAX {
                let bytes = pair.to_be_bytes();
                match coding.read(&bytes) {
                    Some(text) => assert_eq!(coding.write(&text).unwrap(), bytes),
                    None => assert_eq!(coding.write(&coding.show(&bytes)), None),
                }
            }
        }
    }

    #[test]
    fn a_folder_is_looked_at_once_to_see_how_it_is_written() {
        let place = way("a/b/국어/c");
        let mut spelling = auto();
        assert_eq!(spelling.has_to_see(&way("a/b")), None);
        // Nobody writes anything there before somebody has come back.
        for _ in 0..2 {
            assert_eq!(spelling.has_to_see(&place), Some(&place[..2]));
        }
        spelling.has_looked(&place[..2]);
        assert_eq!(spelling.has_to_see(&place), None);
        let other = way("a/국어");
        assert_eq!(spelling.has_to_see(&other), Some(&other[..1]));
        // Nobody asks where it is known.
        let mut known = auto();
        read(&mut known, "", &[cp949("수업")]);
        assert_eq!(known.has_to_see(&place), None);
        let mut said = auto();
        said.is_said_to_be_utf8();
        assert!(said.is_told());
        assert_eq!(said.has_to_see(&place), None);
        // The person knows better.
        let mut told = Spelling::new(Names::Cp949, false);
        told.is_said_to_be_utf8();
        assert_eq!(told.write(&way("국어")).unwrap(), [cp949("국어")]);
    }

    #[test]
    fn an_nfd_name_stays_as_it_is() {
        // 한글, with its letters apart, as an old Mac writes it.
        let split = "\u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}";
        let names = [split.as_bytes().to_vec()];
        let mut spelling = auto();
        assert_eq!(read(&mut spelling, "", &names), [split]);
        assert_eq!(spelling.write(&way(split)).unwrap(), names);
        // CP949 has no such letters.
        let spelling = Spelling::new(Names::Cp949, false);
        assert_eq!(spelling.write(&way(split)).unwrap(), [cp949("한글")]);
    }

    #[test]
    fn what_leads_elsewhere_is_no_name() {
        for name in ["", ".", "..", "a/b", "/", "a\0"] {
            assert!(!is_a_name(name.as_bytes()), "{name:?}");
        }
        for name in ["...", ".a", "a\\b", "C:", "a\nb", " "] {
            assert!(is_a_name(name.as_bytes()), "{name:?}");
        }
    }
}
