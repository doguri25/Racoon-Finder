//! The pages of a TIFF: a scan or a fax has one picture behind the other in it.
//!
//! What is said of each stands in a list of its own, which also says where the next list is, and the file
//! begins with the place of the first. What reads a TIFF reads the first picture alone. So it is given
//! another one by writing the place of that one's list there: nothing else in the file names the first.

use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;

use rf_preview::PictureKind;

/// The most lists that are looked at. A small file can have millions.
const MOST: usize = 10_000;
/// How much of a list is looked at. What is looked for has the lowest numbers, and those come first.
const NEAR: usize = 256;

/// How a TIFF writes its numbers.
#[derive(Clone, Copy)]
struct Form {
    /// Whether the lowest byte of one comes first.
    little: bool,
    /// Whether they are the longer ones of a file that may have more than four gigabytes.
    large: bool,
}

/// The pictures of a file that are pages, and not a smaller size of one or what shows through it.
pub(crate) struct Pages {
    /// `None` for a file that has one picture as far as this knows.
    form: Option<Form>,
    /// Where their lists are.
    places: Vec<u64>,
    /// Whether these are all: the lists lead to an end.
    pub are_all: bool,
}

impl Form {
    fn of(bytes: &[u8]) -> Option<Form> {
        let (little, large) = match bytes.first_chunk()? {
            b"II*\0" => (true, false),
            b"MM\0*" => (false, false),
            b"II+\0" => (true, true),
            b"MM\0+" => (false, true),
            _ => return None,
        };
        Some(Form { little, large })
    }

    /// Where the place of the first list stands.
    fn first(self) -> Range<usize> {
        if self.large { 8..16 } else { 4..8 }
    }

    /// The number that the bytes at `place` are.
    fn number(self, bytes: &[u8], place: Range<usize>) -> Option<u64> {
        let bytes = bytes.get(place)?.iter();
        let with = |number: u64, byte: &u8| number << 8 | u64::from(*byte);
        Some(if self.little {
            bytes.rfold(0, with)
        } else {
            bytes.fold(0, with)
        })
    }

    /// Whether the list at `at` is that of a page, and where the next one is: 0 when there is none.
    fn list(self, bytes: &[u8], at: u64) -> Option<(bool, u64)> {
        // How long the number of its entries is, an entry, and the place of the next one.
        let (count, entry, next) = if self.large { (8, 20, 8) } else { (2, 12, 4) };
        let begin = usize::try_from(at).ok()?;
        let entries = begin.checked_add(count)?;
        let count = usize::try_from(self.number(bytes, begin..entries)?).ok()?;
        let end = entries.checked_add(count.checked_mul(entry)?)?;
        let next = self.number(bytes, end..end.checked_add(next)?)?;
        let mut said = bytes.get(entries..end)?.chunks_exact(entry).take(NEAR);
        let has = |tag| {
            said.clone()
                .any(|entry| self.number(entry, 0..2) == Some(tag))
        };
        // The small picture of a photo is a JPEG that says nothing else, not even how wide it is.
        let is_small = has(513) && !has(256);
        let is_page = !is_small && !said.any(|entry| self.is_beside(entry));
        Some((is_page, next))
    }

    /// Whether `entry` says that the picture is a smaller size of another one, or what shows through it.
    fn is_beside(self, entry: &[u8]) -> bool {
        let value = entry.len() - if self.large { 8 } else { 4 };
        let is_short = self.number(entry, 2..4) == Some(3);
        let size = if is_short { 2 } else { 4 };
        let value = self.number(entry, value..value + size).unwrap_or(0);
        match self.number(entry, 0..2) {
            Some(254) => value & 0b101 != 0,
            // The older way to say it.
            Some(255) => value == 2,
            _ => false,
        }
    }
}

impl Pages {
    /// Those of the file at `source`, which has these `bytes`.
    pub fn of(bytes: &[u8], source: &Path) -> Pages {
        let mut pages = Pages {
            form: None,
            places: Vec::new(),
            are_all: true,
        };
        // The raw file of a camera begins as a TIFF does, and has small pictures of the photo in it.
        let kind = source.file_name().and_then(PictureKind::of_name);
        if kind == Some(PictureKind::System) {
            return pages;
        }
        let Some(form) = Form::of(bytes) else {
            return pages;
        };
        pages.form = Some(form);
        let mut seen = HashSet::new();
        let mut next = form.number(bytes, form.first());
        while next != Some(0) {
            // One that was there before leads round and round.
            let at = next.filter(|at| seen.len() < MOST && seen.insert(*at));
            let Some((at, (is_page, after))) = at.and_then(|at| Some((at, form.list(bytes, at)?)))
            else {
                pages.are_all = false;
                break;
            };
            if is_page {
                pages.places.push(at);
            }
            next = Some(after);
        }
        pages
    }

    /// How many there are: one at least, since a file in which none is found is read as it is.
    pub fn count(&self) -> usize {
        self.places.len().max(1)
    }

    /// Whether the first is not all there is.
    pub fn are_more(&self) -> bool {
        self.count() > 1 || !self.are_all
    }

    /// Has `bytes`, which are those of the file, begin with the page at `page`.
    pub fn turn_to(&self, bytes: &mut [u8], page: usize) {
        let (Some(form), Some(place)) = (self.form, self.places.get(page)) else {
            return;
        };
        let Some(first) = bytes.get_mut(form.first()) else {
            return;
        };
        let length = first.len();
        if form.little {
            first.copy_from_slice(&place.to_le_bytes()[..length]);
        } else {
            first.copy_from_slice(&place.to_be_bytes()[8 - length..]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file with these lists one behind the other, each with the entries it is given: a tag, a kind and a
    /// value. The last one leads to `last`.
    fn file(form: Form, lists: &[&[(u16, u16, u32)]], last: u64) -> (Vec<u8>, Vec<u64>) {
        let number = |number: u64, length: usize| {
            if form.little {
                number.to_le_bytes()[..length].to_vec()
            } else {
                number.to_be_bytes()[8 - length..].to_vec()
            }
        };
        let (begin, count, long) = if form.large { (16, 8, 8) } else { (8, 2, 4) };
        let mut bytes = if form.little { b"II" } else { b"MM" }.to_vec();
        bytes.extend(number(if form.large { 43 } else { 42 }, 2));
        if form.large {
            bytes.extend([number(8, 2), number(0, 2)].concat());
        }
        bytes.extend(number(begin, long));
        let mut places = Vec::new();
        for (index, list) in lists.iter().enumerate() {
            let place = bytes.len();
            places.push(place as u64);
            bytes.extend(number(list.len() as u64, count));
            for (tag, kind, value) in *list {
                bytes.extend([number((*tag).into(), 2), number((*kind).into(), 2)].concat());
                bytes.extend(number(1, long));
                // It stands at the front of its place.
                let mut value = number((*value).into(), if *kind == 3 { 2 } else { 4 });
                value.resize(long, 0);
                bytes.extend(value);
            }
            let next = if index + 1 < lists.len() {
                (bytes.len() + long) as u64
            } else {
                last
            };
            bytes.extend(number(next, long));
        }
        (bytes, places)
    }

    const FORMS: [Form; 4] = [
        Form {
            little: true,
            large: false,
        },
        Form {
            little: false,
            large: false,
        },
        Form {
            little: true,
            large: true,
        },
        Form {
            little: false,
            large: true,
        },
    ];

    fn of(bytes: &[u8]) -> Pages {
        Pages::of(bytes, Path::new("a.tif"))
    }

    #[test]
    fn only_pages_are_counted() {
        let width = (256, 3, 40);
        for form in FORMS {
            let lists: [&[(u16, u16, u32)]; 8] = [
                &[width],
                &[(254, 4, 1), width],
                &[(254, 4, 2), width],
                &[(254, 4, 4), width],
                &[(254, 3, 5), width],
                &[(255, 3, 2), width],
                &[(255, 3, 3), width],
                &[],
            ];
            let (mut bytes, places) = file(form, &lists, 0);
            let pages = of(&bytes);
            assert!(pages.are_all && pages.are_more());
            assert_eq!(pages.places, [0, 2, 6, 7].map(|index: usize| places[index]));
            // The file begins with the one that is asked for, and is the same for the rest.
            let old = bytes.clone();
            for (page, place) in pages.places.iter().enumerate() {
                pages.turn_to(&mut bytes, page);
                assert_eq!(form.number(&bytes, form.first()), Some(*place));
                assert_eq!(bytes[form.first().end..], old[form.first().end..]);
                assert_eq!(bytes[..form.first().start], old[..form.first().start]);
            }
            pages.turn_to(&mut bytes, 0);
            assert_eq!(bytes, old);
        }
    }

    /// A photo as cameras save it has a small one in the second list, and tells only that it is a JPEG.
    #[test]
    fn the_small_picture_of_a_photo_is_no_page() {
        for form in FORMS {
            let small = [(259, 3, 6), (513, 4, 8), (514, 4, 9)];
            let (photo, _) = file(form, &[&[(256, 3, 40)], &small], 0);
            assert!(!of(&photo).are_more());
            // A page of an old scan is one too, and says how large it is.
            let page = [&[(256, 3, 40)], &small[..]].concat();
            let (scan, _) = file(form, &[&page, &page], 0);
            assert_eq!(of(&scan).count(), 2);
        }
    }

    #[test]
    fn a_file_with_one_picture_has_one_page() {
        let (one, _) = file(FORMS[0], &[&[(256, 3, 40)]], 0);
        let (small, _) = file(FORMS[0], &[&[(254, 4, 1)]], 0);
        for bytes in [&one[..], &small, b"no such file", b""] {
            let pages = of(bytes);
            assert_eq!((pages.count(), pages.are_more()), (1, false));
            let mut turned = bytes.to_vec();
            pages.turn_to(&mut turned, 0);
            assert_eq!(turned, bytes);
        }
        // The raw file of a camera has small pictures of the photo in it.
        let (raw, _) = file(FORMS[0], &[&[], &[], &[]], 0);
        assert!(!Pages::of(&raw, Path::new("a.NEF")).are_more());
        assert!(Pages::of(&raw, Path::new("a.jpg")).are_more());
    }

    #[test]
    fn lists_without_an_end_are_not_followed_for_ever() {
        for form in FORMS {
            let (_, places) = file(form, &[&[], &[], &[]], 0);
            // Back to each of them, and to where there is none.
            for last in [places[0], places[1], places[2], 1 << 20, u32::MAX.into()] {
                let (bytes, _) = file(form, &[&[], &[], &[]], last);
                let pages = of(&bytes);
                assert_eq!((pages.count(), pages.are_all), (3, false), "{last}");
            }
            let many = vec![&[][..]; MOST + 1];
            let pages = of(&file(form, &many[1..], 0).0);
            assert_eq!((pages.count(), pages.are_all), (MOST, true));
            let pages = of(&file(form, &many, 0).0);
            assert_eq!((pages.count(), pages.are_all), (MOST, false));
        }
    }

    #[test]
    fn a_damaged_file_does_no_harm() {
        for form in FORMS {
            let lists: [&[(u16, u16, u32)]; 2] = [&[(254, 4, 2), (256, 3, 40)], &[(255, 3, 3)]];
            let (whole, _) = file(form, &lists, 0);
            for length in 0..whole.len() {
                let pages = of(&whole[..length]);
                // Nothing is missed that is not there.
                assert!(length < 4 || pages.are_more(), "{length}");
                pages.turn_to(&mut whole[..length].to_vec(), 0);
            }
            for at in 4..whole.len() {
                for value in [0, 1, 0x7f, 0xff] {
                    let mut bytes = whole.clone();
                    bytes[at] = value;
                    let pages = of(&bytes);
                    pages.turn_to(&mut bytes, pages.count() - 1);
                }
            }
        }
    }
}
