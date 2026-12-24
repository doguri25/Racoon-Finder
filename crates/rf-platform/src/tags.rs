//! The tags that Finder gives files and folders (MACX-04). They lie in an extended attribute of the
//! item (`com.apple.metadata:_kMDItemUserTags`): a binary property list, an array of strings, each
//! the name of a tag with the number of its color after a line feed. They are read, never written.

use std::path::Path;

use rf_core::{Tag, TagColor};

/// Whether this system has tags. Where it has none, nothing needs to be read for them.
pub const SUPPORTED: bool = cfg!(target_os = "macos");

/// The largest attribute that is read, in bytes. Finder's own are some tens of bytes long.
#[cfg(target_os = "macos")]
const MOST_BYTES: usize = 64 * 1024;
/// The most tags that are read of an item.
const MOST_TAGS: usize = 100;
/// The most letters that are taken of a tag's name.
const MOST_LETTERS: usize = 255;

/// The tags of the item at `path`, in their order; a final link's own. None for an item without
/// any, or when they could not be read. The content of an item that only a cloud drive has is not
/// fetched for it. It waits for the drive: not for the UI thread.
pub fn tags_of(path: &Path) -> Vec<Tag> {
    imp::attribute(path)
        .and_then(|bytes| strings(&bytes))
        .map(|strings| strings.iter().filter_map(|text| tag(text)).collect())
        .unwrap_or_default()
}

/// The tag that `text` of the list says.
fn tag(text: &str) -> Option<Tag> {
    let (name, color) = match text.rsplit_once('\n') {
        Some((name, number)) => (name, number.parse().map_or(TagColor::None, TagColor::of)),
        None => (text, TagColor::None),
    };
    let name: String = name.trim().chars().take(MOST_LETTERS).collect();
    (!name.is_empty()).then(|| Tag {
        name: name.into(),
        color,
    })
}

/// The strings of the array that the binary property list `bytes` is, without what is no string
/// or does not lie where the list says. `None` for anything but such an array.
fn strings(bytes: &[u8]) -> Option<Vec<String>> {
    /// What the last bytes of the file say.
    const TRAILER: usize = 32;
    if !bytes.starts_with(b"bplist00") {
        return None;
    }
    let trailer = bytes.len().checked_sub(TRAILER)?;
    let offset_size = usize::from(*bytes.get(trailer + 6)?);
    let ref_size = usize::from(*bytes.get(trailer + 7)?);
    let count = number(bytes, trailer + 8, 8)?;
    let top = number(bytes, trailer + 16, 8)?;
    let table = number(bytes, trailer + 24, 8)?;
    // Where the object numbered `index` starts.
    let object = |index: usize| {
        let at = index.checked_mul(offset_size)?.checked_add(table)?;
        (index < count).then(|| number(bytes, at, offset_size))?
    };
    let (kind, length, first) = head(bytes, object(top)?)?;
    if kind != 0xA {
        return None;
    }
    let string_of = |element: usize| {
        let index = number(bytes, first.checked_add(element * ref_size)?, ref_size)?;
        string(bytes, object(index)?)
    };
    Some((0..length.min(MOST_TAGS)).filter_map(string_of).collect())
}

/// The string that starts at `at`.
fn string(bytes: &[u8], at: usize) -> Option<String> {
    let (kind, length, first) = head(bytes, at)?;
    let part = |length: usize| bytes.get(first..first.checked_add(length)?);
    match kind {
        0x5 => Some(String::from_utf8_lossy(part(length)?).into_owned()),
        0x6 => {
            let (units, _) = part(length.checked_mul(2)?)?.as_chunks::<2>();
            let units: Vec<u16> = units.iter().map(|unit| u16::from_be_bytes(*unit)).collect();
            Some(String::from_utf16_lossy(&units))
        }
        _ => None,
    }
}

/// The kind of the object at `at`, how many parts it has, and where they start.
fn head(bytes: &[u8], at: usize) -> Option<(u8, usize, usize)> {
    let marker = *bytes.get(at)?;
    let (kind, length) = (marker >> 4, usize::from(marker & 0xF));
    let next = at.checked_add(1)?;
    if length < 0xF || !matches!(kind, 0x4..=0xD) {
        return Some((kind, length, next));
    }
    // A length that does not fit there is a whole number after it.
    let marker = *bytes.get(next)?;
    let size = 1_usize << (marker & 0xF).min(4);
    let first = next.checked_add(1)?;
    (marker >> 4 == 0x1)
        .then(|| Some((kind, number(bytes, first, size)?, first.checked_add(size)?)))?
}

/// The number of `size` bytes, the largest first, at `at`.
fn number(bytes: &[u8], at: usize, size: usize) -> Option<usize> {
    if !(1..=8).contains(&size) {
        return None;
    }
    let part = bytes.get(at..at.checked_add(size)?)?;
    let value = part
        .iter()
        .fold(0_u64, |value, byte| value << 8 | u64::from(*byte));
    usize::try_from(value).ok()
}

#[cfg(target_os = "macos")]
mod imp {
    #![allow(unsafe_code, reason = "the policies of a thread have no safe binding")]

    use std::ffi::c_int;
    use std::path::Path;

    const NAME: &str = "com.apple.metadata:_kMDItemUserTags";

    // `sys/resource.h`: whether a thread that needs the content of a file that a cloud drive keeps
    // waits for it to be fetched.
    const FETCHING: c_int = 3;
    const OF_THREAD: c_int = 1;
    const OFF: c_int = 1;

    unsafe extern "C" {
        fn getiopolicy_np(kind: c_int, scope: c_int) -> c_int;
        fn setiopolicy_np(kind: c_int, scope: c_int, policy: c_int) -> c_int;
    }

    /// While it lives, this thread has nothing fetched by a cloud drive.
    struct NothingFetched(c_int);

    impl NothingFetched {
        fn new() -> NothingFetched {
            // SAFETY: both take and give plain numbers, and are of the calling thread alone.
            let before = unsafe { getiopolicy_np(FETCHING, OF_THREAD) };
            // SAFETY: as above.
            unsafe { setiopolicy_np(FETCHING, OF_THREAD, OFF) };
            NothingFetched(before)
        }
    }

    impl Drop for NothingFetched {
        fn drop(&mut self) {
            // SAFETY: as above. The default stands in for a policy that could not be asked for.
            unsafe { setiopolicy_np(FETCHING, OF_THREAD, self.0.max(0)) };
        }
    }

    pub(super) fn attribute(path: &Path) -> Option<Vec<u8>> {
        let _nothing = NothingFetched::new();
        let size = rustix::fs::lgetxattr_query(path, NAME).ok()?;
        if size == 0 || size > super::MOST_BYTES {
            return None;
        }
        let mut value = vec![0; size];
        let length = rustix::fs::lgetxattr(path, NAME, &mut value[..]).ok()?;
        value.truncate(length);
        Some(value)
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::path::Path;

    pub(super) fn attribute(_path: &Path) -> Option<Vec<u8>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A property list of the objects `objects`, whose first one is the top.
    fn list(objects: &[Vec<u8>]) -> Vec<u8> {
        let mut bytes = b"bplist00".to_vec();
        let mut starts = Vec::new();
        for object in objects {
            starts.push(u16::try_from(bytes.len()).unwrap());
            bytes.extend(object);
        }
        let table = bytes.len();
        for start in &starts {
            bytes.extend(start.to_be_bytes());
        }
        bytes.extend([0, 0, 0, 0, 0, 0, 2, 1]);
        for number in [starts.len(), 0, table] {
            bytes.extend(u64::try_from(number).unwrap().to_be_bytes());
        }
        bytes
    }

    fn ascii(text: &str) -> Vec<u8> {
        let length = u8::try_from(text.len()).unwrap();
        let mut bytes = if length < 15 {
            vec![0x50 | length]
        } else {
            vec![0x5F, 0x10, length]
        };
        bytes.extend(text.bytes());
        bytes
    }

    fn wide(text: &str) -> Vec<u8> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut bytes = vec![0x60 | u8::try_from(units.len()).unwrap()];
        bytes.extend(units.iter().flat_map(|unit| unit.to_be_bytes()));
        bytes
    }

    fn array(indexes: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0xA0 | u8::try_from(indexes.len()).unwrap()];
        bytes.extend(indexes);
        bytes
    }

    fn read(bytes: &[u8]) -> Option<Vec<Tag>> {
        let strings = strings(bytes)?;
        Some(strings.iter().filter_map(|text| tag(text)).collect())
    }

    fn tagged(name: &str, color: TagColor) -> Tag {
        Tag {
            name: name.into(),
            color,
        }
    }

    #[test]
    fn the_names_and_the_colors_are_read() {
        let bytes = list(&[
            array(&[1, 2, 3, 4]),
            wide("빨강\n6"),
            wide("여행"),
            ascii("Work\n4"),
            ascii("A tag of more than fifteen letters\n2"),
        ]);
        let expected = [
            tagged("빨강", TagColor::Red),
            tagged("여행", TagColor::None),
            tagged("Work", TagColor::Blue),
            tagged("A tag of more than fifteen letters", TagColor::Green),
        ];
        assert_eq!(read(&bytes).unwrap(), expected);
        assert_eq!(read(&list(&[array(&[])])), Some(Vec::new()));
    }

    #[test]
    fn what_is_no_tag_is_left_out() {
        // A number, a name of nothing, a color that is none, and the list itself.
        let bytes = list(&[
            array(&[1, 2, 3, 0, 4]),
            vec![0x10, 7],
            ascii("\n6"),
            ascii("Home\n9"),
            ascii("Two\nlines\n1"),
        ]);
        let expected = [
            tagged("Home", TagColor::None),
            tagged("Two\nlines", TagColor::Gray),
        ];
        assert_eq!(read(&bytes).unwrap(), expected);
    }

    #[test]
    fn a_name_without_end_is_cut() {
        let name = "가".repeat(1000);
        let short = tag(&format!("{name}\n6")).unwrap();
        assert_eq!(short.name.chars().count(), MOST_LETTERS);
        assert_eq!(short.color, TagColor::Red);
    }

    #[test]
    fn what_is_no_list_gives_nothing() {
        assert_eq!(read(b""), None);
        assert_eq!(read(b"bplist00"), None);
        assert_eq!(read(&list(&[ascii("Red\n6")])), None, "no array");
        let nothing = Some(Vec::new());
        assert_eq!(read(&list(&[array(&[9])])), nothing, "no such object");
        let whole = list(&[array(&[1]), wide("빨강\n6")]);
        assert_eq!(read(&whole).unwrap().len(), 1);
        for length in 0..whole.len() {
            assert_eq!(read(&whole[..length]).unwrap_or_default(), [], "{length}");
        }
    }

    /// Any change of its bytes is read to the end or given up.
    #[test]
    fn damaged_lists_end() {
        let whole = list(&[array(&[1, 2]), wide("빨강\n6"), ascii("Work\n4")]);
        for at in 0..whole.len() {
            for byte in 0..=u8::MAX {
                let mut bytes = whole.clone();
                bytes[at] = byte;
                let _ = read(&bytes);
                let next = (at + 7) % bytes.len();
                bytes[next] = u8::MAX;
                let _ = read(&bytes);
            }
        }
    }

    #[test]
    fn an_item_without_tags_has_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(tags_of(dir.path()), []);
        assert_eq!(tags_of(&dir.path().join("not there")), []);
    }

    /// As Finder writes them, on a file, on a folder and on a link itself.
    #[cfg(target_os = "macos")]
    #[test]
    fn finder_s_tags_are_read() {
        use rustix::fs::{XattrFlags, lsetxattr};

        let dir = tempfile::tempdir().unwrap();
        let bytes = list(&[array(&[1, 2]), wide("빨강\n6"), ascii("Work\n4")]);
        let expected = [
            tagged("빨강", TagColor::Red),
            tagged("Work", TagColor::Blue),
        ];
        let (file, folder, link) = (
            dir.path().join("a.txt"),
            dir.path().join("폴더"),
            dir.path().join("link"),
        );
        std::fs::write(&file, b"a").unwrap();
        std::fs::create_dir(&folder).unwrap();
        for path in [&file, &folder] {
            assert_eq!(tags_of(path), []);
            let name = "com.apple.metadata:_kMDItemUserTags";
            lsetxattr(path, name, &bytes, XattrFlags::empty()).unwrap();
            assert_eq!(tags_of(path), expected);
        }
        // A link is not what it leads to.
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(tags_of(&link), []);
        // For docs/superpowers/plans: what the rows on a screen cost.
        let since = std::time::Instant::now();
        for _ in 0..1000 {
            assert_eq!(tags_of(&file).len(), 2);
        }
        let took = since.elapsed();
        let _ = std::io::Write::write_fmt(
            &mut std::io::stderr(),
            format_args!("1,000 items with tags: {took:?}\n"),
        );
    }
}
