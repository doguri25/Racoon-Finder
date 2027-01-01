//! Names made alike: those of files that were handed in, and those of the folders of a class.
//!
//! A name made here says again whose the file is when it is read by [`matching`](crate::matching), but for two
//! pupils of one name when the work stands in front: `과제 03 김하늘` may be the third work of the other one.
//! What a system does not take in a name (`:`, a name that is too long) is for the caller to look at.

use std::collections::{HashMap, HashSet};

use unicode_normalization::UnicodeNormalization as _;

use crate::class::{Class, Pupil, PupilId, Roster, Who};
use crate::key::{key, tidy};
use crate::tally::Tally;
use crate::words::WORDS;

/// What comes first in the name of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// `03 이바다 독서록`
    NumberNameTask,
    /// `독서록 03 이바다`
    TaskNumberName,
}

/// What stands between the parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    Space,
    Underscore,
}

impl Gap {
    fn sign(self) -> &'static str {
        match self {
            Gap::Space => " ",
            Gap::Underscore => "_",
        }
    }
}

/// How the files are called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Form {
    pub order: Order,
    pub gap: Gap,
}

/// How the folders are called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderForm {
    /// `03 이바다`, `03_이바다`
    Number(Gap),
    /// `이바다`
    Name,
}

/// The endings that come behind another one.
const SECOND_ENDINGS: [&str; 5] = ["gz", "bz2", "xz", "zst", "lz"];

/// The new name of each of `files`, which are the names that `tally` was made of. `None`: the file keeps its
/// name, as it is to ask, of nobody or of a group, or has that name already.
///
/// Several files of one pupil have a number behind them. Those that have one from an earlier time keep it.
/// The parts of a divided archive have one number together: a program looks for the next part by its name.
pub fn new_names(
    files: &[&str],
    tally: &Tally,
    roster: &Roster,
    form: Form,
    task: &str,
) -> Vec<Option<String>> {
    let groups: HashSet<&usize> = tally.groups.iter().collect();
    let mut owners: HashMap<usize, Who> = HashMap::new();
    for line in &tally.lines {
        let own = line.files.iter().filter(|file| !groups.contains(file));
        owners.extend(own.map(|file| (*file, line.who)));
    }
    let task = task.trim();
    let stems: Vec<Option<String>> = (0..files.len())
        .map(|file| {
            let who = owners.get(&file)?;
            let class = roster.classes.iter().find(|class| class.id == who.class)?;
            let pupil = class.pupils.iter().find(|pupil| pupil.id == who.pupil)?;
            let number = number(pupil, width(class));
            let parts = match form.order {
                Order::NumberNameTask => [number.as_str(), &pupil.name, task],
                Order::TaskNumberName => [task, number.as_str(), &pupil.name],
            };
            Some(joined(&parts, form.gap))
        })
        .collect();
    let mut alike: HashMap<String, Vec<usize>> = HashMap::new();
    let mut kept: HashSet<String> = HashSet::new();
    for (file, stem) in stems.iter().enumerate() {
        match stem {
            Some(stem) => alike.entry(on_disk(stem)).or_default().push(file),
            None => {
                kept.insert(stem_on_disk(files[file]));
            }
        }
    }
    let mut names: Vec<Option<String>> = vec![None; files.len()];
    for (same, those) in alike {
        let works = works(&those, files);
        let is_one = works.len() == 1 && !kept.contains(&same);
        let numbers = if is_one {
            vec![None]
        } else {
            // The parts of a work had one name before, so that the first stands for all of them.
            let firsts: Vec<usize> = works
                .iter()
                .filter_map(|work| work.first().copied())
                .collect();
            numbered(&firsts, files, &format!("{same}{}", form.gap.sign()), &kept)
        };
        let numbers = works.into_iter().zip(numbers);
        for (file, number) in
            numbers.flat_map(|(work, number)| work.into_iter().map(move |file| (file, number)))
        {
            let old = files[file];
            let stem = stems[file].as_deref().unwrap_or_default();
            let ending = ending(old);
            let new = match number {
                Some(number) => format!("{stem}{}{number}{ending}", form.gap.sign()),
                None => format!("{stem}{ending}"),
            };
            names[file] = (!is_same(&new, old)).then_some(new);
        }
    }
    names
}

/// `those` files as works: each is one, but the parts of a divided archive are one together.
fn works(those: &[usize], files: &[&str]) -> Vec<Vec<usize>> {
    let mut works: Vec<Vec<usize>> = Vec::new();
    let mut places: HashMap<(String, String, usize), usize> = HashMap::new();
    let mut count: HashMap<String, usize> = HashMap::new();
    for file in those {
        let old = on_disk(files[*file]);
        // The same part from another folder is one of another archive.
        let count = count.entry(old.clone()).or_default();
        *count += 1;
        let whole = (stem_on_disk(&old), undivided(ending(&old)), *count);
        let place = *places.entry(whole).or_insert(works.len());
        match works.get_mut(place) {
            Some(work) => work.push(*file),
            None => works.push(vec![*file]),
        }
    }
    works
}

/// A number for each of `those`, to stand behind `start`: the one that the file has already, or the next
/// that is free. `kept` are the names that stay.
fn numbered(
    those: &[usize],
    files: &[&str],
    start: &str,
    kept: &HashSet<String>,
) -> Vec<Option<usize>> {
    let is_free = |number: &usize| !kept.contains(&format!("{start}{number}"));
    // So many are needed. A higher number would leave a gap.
    let most = (1..).filter(is_free).nth(those.len() - 1).unwrap_or(0);
    let mut taken: HashSet<usize> = HashSet::new();
    let had = those.iter().map(|file| {
        let old = stem_on_disk(files[*file]);
        let digits = old.strip_prefix(start)?;
        let number: usize = digits.parse().ok()?;
        let is_it = number.to_string() == digits && number > 0 && number <= most;
        (is_it && is_free(&number) && taken.insert(number)).then_some(number)
    });
    let had: Vec<Option<usize>> = had.collect();
    let mut next = (1..).filter(|number| is_free(number) && !taken.contains(number));
    had.into_iter()
        .map(|number| number.or_else(|| next.next()))
        .collect()
}

/// The folder of each pupil of `class` who has none among the folders `there`. `None`: there is one, maybe
/// called in another way (`3 이바다` and `03_이바다` are the same pupil's). Who has left gets none and is not
/// in it.
pub fn folder_names(
    class: &Class,
    form: FolderForm,
    there: &[&str],
) -> Vec<(PupilId, Option<String>)> {
    let pupils: Vec<&Pupil> = class.pupils.iter().filter(|pupil| !pupil.left).collect();
    let names: Vec<String> = made(class, &pupils, form);
    let known = known_folders(class, &pupils);
    let taken: HashSet<String> = there.iter().map(|folder| folded(folder)).collect();
    let has: HashSet<PupilId> = taken
        .iter()
        .filter_map(|folder| *known.get(folder)?)
        .collect();
    let there: HashSet<String> = there.iter().map(|folder| on_disk(folder)).collect();
    let folders = pupils.iter().zip(names);
    folders
        .map(|(pupil, name)| {
            let has_one = has.contains(&pupil.id) || there.contains(&on_disk(&name));
            (pupil.id, (!has_one).then_some(name))
        })
        .collect()
}

/// The names of the folders, each another one.
fn made(class: &Class, pupils: &[&Pupil], form: FolderForm) -> Vec<String> {
    let width = width(class);
    let numbered = |pupil: &Pupil, gap| joined(&[&number(pupil, width), &pupil.name], gap);
    let count = |names: &[String]| {
        let mut count: HashMap<String, usize> = HashMap::new();
        for name in names {
            *count.entry(key(name)).or_default() += 1;
        }
        count
    };
    let gap = match form {
        FolderForm::Number(gap) => gap,
        FolderForm::Name => Gap::Space,
    };
    let mut names: Vec<String> = match form {
        FolderForm::Number(gap) => pupils.iter().map(|pupil| numbered(pupil, gap)).collect(),
        FolderForm::Name => pupils.iter().map(|pupil| pupil.name.clone()).collect(),
    };
    // Two of one name are told apart by their numbers in every form.
    let alike = count(&names);
    for (name, pupil) in names.iter_mut().zip(pupils) {
        if alike[&key(name)] > 1 {
            *name = numbered(pupil, gap);
        }
    }
    let alike = count(&names);
    let mut next: HashMap<String, usize> = HashMap::new();
    for name in &mut names {
        let key = key(name);
        if alike[&key] > 1 {
            let next = next.entry(key).or_default();
            *next += 1;
            *name = format!("{name}{}{next}", gap.sign());
        }
    }
    names
}

/// The ways to call the folder of a pupil, as [`folded`] writes them, and whose it is then; `None` where two
/// could have it. What says more than who it is (`김하늘 과제`) is no folder of a pupil here: another one is
/// made beside it.
fn known_folders(class: &Class, pupils: &[&Pupil]) -> HashMap<String, Option<PupilId>> {
    let mut known: HashMap<String, Option<PupilId>> = HashMap::new();
    let [grade_word, room_word, number_word] = [WORDS.grade, WORDS.room, WORDS.number];
    for pupil in pupils {
        for name in std::iter::once(&pupil.name).chain(&pupil.also) {
            let mut before = vec![String::new()];
            let mut behind = Vec::new();
            if let Some(number) = pupil.number {
                before.extend([format!("{number} "), format!("{number}{number_word}")]);
                behind.extend([format!(" {number}"), format!(" {number}{number_word}")]);
            }
            if let Some((grade, room)) = class.grade.zip(class.room) {
                let words = format!("{grade}{grade_word}{room}{room_word}");
                before.extend([words.clone(), format!("{grade} {room} ")]);
                if let Some(number) = pupil.number {
                    before.extend([
                        format!("{grade} {room} {number} "),
                        format!("{grade}{room:02}{number:02} "),
                        format!("{grade}{room}{number:02} "),
                        format!("{words}{number} "),
                        format!("{words}{number}{number_word}"),
                    ]);
                }
            }
            let ways = before.iter().map(|before| format!("{before}{name}"));
            for way in ways.chain(behind.iter().map(|behind| format!("{name}{behind}"))) {
                let whose = known.entry(folded(&way)).or_insert(Some(pupil.id));
                if *whose != Some(pupil.id) {
                    *whose = None;
                }
            }
        }
    }
    known
}

/// A name of a folder by what it says: letters and numbers alone, with one sign between two numbers and no
/// zeros in front of one.
fn folded(name: &str) -> String {
    let mut folded = String::new();
    let mut is_apart = false;
    let tidy = key(&tidy(name).replace(|c: char| !c.is_alphanumeric(), "-"));
    for c in tidy.chars() {
        if c == '-' {
            is_apart = true;
            continue;
        }
        let is_digit = c.is_ascii_digit();
        let is_behind_digit = folded.ends_with(|last: char| last.is_ascii_digit());
        if is_digit && is_behind_digit && is_apart {
            folded.push('-');
        }
        // A zero in front goes as soon as another digit follows it.
        let starts = |text: &str| !text.ends_with(|last: char| last.is_ascii_digit());
        if is_digit && !is_apart && folded.strip_suffix('0').is_some_and(starts) {
            folded.pop();
        }
        folded.push(c);
        is_apart = false;
    }
    folded
}

/// How many digits the numbers of `class` have. Two at least, as 10 would come before 2.
fn width(class: &Class) -> usize {
    let largest = class.pupils.iter().filter_map(|pupil| pupil.number).max();
    largest.map_or(2, |largest| largest.to_string().len().max(2))
}

fn number(pupil: &Pupil, width: usize) -> String {
    let number = pupil.number.map(|number| format!("{number:0width$}"));
    number.unwrap_or_default()
}

/// The parts that are there with `gap` between them.
fn joined(parts: &[&str], gap: Gap) -> String {
    let parts = parts.iter().copied().filter(|part| !part.is_empty());
    parts.collect::<Vec<_>>().join(gap.sign())
}

/// Whether two names are one to every system: with their letters joined or split.
fn is_same(one: &str, other: &str) -> bool {
    one == other || one.nfc().eq(other.nfc())
}

/// A name as most disks compare it: large and small letters are one.
fn on_disk(name: &str) -> String {
    name.nfc().flat_map(char::to_lowercase).collect()
}

fn stem_on_disk(name: &str) -> String {
    on_disk(name.strip_suffix(ending(name)).unwrap_or(name))
}

/// The ending of the name of a file with its dot, as it is written: `.hwp`, `.tar.gz`, `.zip.001`,
/// `.part1.rar`. Empty for `15. 김하늘`.
fn ending(name: &str) -> &str {
    let is_word = |ending: &str| ending.contains(|c: char| c.is_ascii_alphabetic());
    let Some((stem, last)) = parted(name) else {
        return "";
    };
    let is_second = SECOND_ENDINGS
        .iter()
        .any(|second| last.eq_ignore_ascii_case(second));
    let whole = match parted(stem) {
        Some((stem, first)) if is_second && first.eq_ignore_ascii_case("tar") => Some(stem),
        // A part of an archive that was divided.
        Some((_, first)) if !is_word(last) && last.len() == 3 && is_word(first) => {
            stem.strip_suffix(ending(stem))
        }
        Some((stem, first)) if last.eq_ignore_ascii_case("rar") && is_part(first) => Some(stem),
        _ => is_word(last).then_some(stem),
    };
    whole
        .and_then(|stem| name.strip_prefix(stem))
        .unwrap_or_default()
}

/// `part1`, before the ending of an archive.
fn is_part(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    word.strip_prefix("part").is_some_and(is_number)
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// What the parts of one archive have in common of `ending`, which is in small letters: `.zip` for `.z01` as
/// for the last one, which is called `.zip`.
fn undivided(ending: &str) -> String {
    if let Some((of, part)) = ending.rsplit_once('.')
        && is_number(part)
    {
        return format!("{of}.*");
    }
    let is_part_of = |kind: &str| {
        let part = ending.strip_prefix(kind);
        part.is_some_and(|part| part.len() == 2 && is_number(part))
    };
    match ending
        .strip_suffix(".rar")
        .and_then(|first| first.strip_prefix('.'))
    {
        Some(first) if is_part(first) => ".part*.rar".to_owned(),
        _ if is_part_of(".z") => ".zip".to_owned(),
        _ if is_part_of(".r") => ".rar".to_owned(),
        _ => ending.to_owned(),
    }
}

/// `name` before and behind its last dot, when that may be an ending.
fn parted(name: &str) -> Option<(&str, &str)> {
    let is_of_one = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '~');
    let (stem, last) = name.rsplit_once('.')?;
    let is_ending = (1..=10).contains(&last.len()) && last.chars().all(is_of_one);
    (is_ending && !stem.is_empty()).then_some((stem, last))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ending_is_taken_whole_and_never_a_name() {
        for (name, expected) in [
            ("김하늘.hwp", ".hwp"),
            ("김하늘.HWP", ".HWP"),
            ("김하늘.hwp.pdf", ".pdf"),
            ("김하늘.tar.gz", ".tar.gz"),
            ("김하늘.gz", ".gz"),
            ("김하늘.zip.001", ".zip.001"),
            ("김하늘.tar.gz.001", ".tar.gz.001"),
            ("김하늘.part1.rar", ".part1.rar"),
            ("김하늘.Part01.RAR", ".Part01.RAR"),
            ("김하늘.part.rar", ".rar"),
            ("김하늘.part1.hwp", ".hwp"),
            ("김하늘.z01", ".z01"),
            ("김하늘.001", ""),
            ("15. 김하늘", ""),
            ("15.김하늘", ""),
            ("2027.3.2", ""),
            (".hwp", ""),
            ("김하늘.", ""),
            ("", ""),
        ] {
            assert_eq!(ending(name), expected, "{name}");
        }
    }

    #[test]
    fn a_folder_is_compared_by_its_letters_and_numbers() {
        for (name, expected) in [
            ("03_이바다", "3이바다"),
            ("(03) 이 바다", "3이바다"),
            ("3-2-03 이바다", "3-2-3이바다"),
            ("300 이바다 10", "300이바다10"),
            ("이바다 (0)", "이바다0"),
            ("000", "0"),
        ] {
            assert_eq!(folded(name), expected, "{name}");
        }
    }
}
